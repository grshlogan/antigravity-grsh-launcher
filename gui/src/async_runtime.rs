//! Event-driven async channel and bounded background I/O worker pool.
//! Keeps idle CPU at zero (no polling timer) and prevents blocking synchronous actions
//! from spawning dozens of threads on the uncapped OS thread pool.
use gpui_kit::{BackgroundExecutor, Task};
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock,
        mpsc::{self, SyncSender},
    },
    task::{Context, Poll, Waker},
    thread,
};

struct EventChannelState<T> {
    queue: VecDeque<T>,
    waker: Option<Waker>,
    sender_count: usize,
    closed: bool,
}

pub struct EventSender<T> {
    state: Arc<Mutex<EventChannelState<T>>>,
}

impl<T> Clone for EventSender<T> {
    fn clone(&self) -> Self {
        if let Ok(mut guard) = self.state.lock() {
            guard.sender_count += 1;
        }
        Self {
            state: Arc::clone(&self.state),
        }
    }
}

impl<T> Drop for EventSender<T> {
    fn drop(&mut self) {
        let waker = self.state.lock().ok().and_then(|mut guard| {
            guard.sender_count = guard.sender_count.saturating_sub(1);
            if guard.sender_count == 0 {
                guard.closed = true;
                guard.waker.take()
            } else {
                None
            }
        });
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl<T> EventSender<T> {
    pub fn send(&self, item: T) -> Result<(), T> {
        let waker = {
            let Ok(mut guard) = self.state.lock() else {
                return Err(item);
            };
            guard.queue.push_back(item);
            guard.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
        Ok(())
    }
}

pub struct EventReceiver<T> {
    state: Arc<Mutex<EventChannelState<T>>>,
}

impl<T> EventReceiver<T> {
    /// Resolves immediately when one or more events are queued, returns `None` once all senders
    /// have dropped and the queue is drained, and otherwise suspends cleanly via `Waker`.
    pub fn recv_batch(&self) -> EventBatchFuture<'_, T> {
        EventBatchFuture {
            state: &self.state,
            _phantom: std::marker::PhantomData,
        }
    }
}

pub struct EventBatchFuture<'a, T> {
    state: &'a Arc<Mutex<EventChannelState<T>>>,
    _phantom: std::marker::PhantomData<T>,
}

impl<T> Future for EventBatchFuture<'_, T> {
    type Output = Option<Vec<T>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Ok(mut guard) = self.state.lock() else {
            return Poll::Ready(None);
        };
        if !guard.queue.is_empty() {
            let batch: Vec<T> = guard.queue.drain(..).collect();
            return Poll::Ready(Some(batch));
        }
        if guard.closed {
            return Poll::Ready(None);
        }
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

pub fn event_channel<T>() -> (EventSender<T>, EventReceiver<T>) {
    let state = Arc::new(Mutex::new(EventChannelState {
        queue: VecDeque::new(),
        waker: None,
        sender_count: 1,
        closed: false,
    }));
    (
        EventSender {
            state: Arc::clone(&state),
        },
        EventReceiver { state },
    )
}

type WorkerJob = Box<dyn FnOnce() + Send + 'static>;

const BLOCKING_WORKER_THREADS: usize = 2;
const BLOCKING_WORKER_QUEUE_CAP: usize = 128;

fn blocking_worker_sender() -> &'static SyncSender<WorkerJob> {
    static WORKER_TX: OnceLock<SyncSender<WorkerJob>> = OnceLock::new();
    WORKER_TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<WorkerJob>(BLOCKING_WORKER_QUEUE_CAP);
        let shared_rx = Arc::new(Mutex::new(rx));
        for idx in 0..BLOCKING_WORKER_THREADS {
            let rx_clone = Arc::clone(&shared_rx);
            let _ = thread::Builder::new()
                .name(format!("ag-panel-io-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let Ok(guard) = rx_clone.lock() else {
                                break;
                            };
                            match guard.recv() {
                                Ok(job) => job,
                                Err(_) => break,
                            }
                        };
                        job();
                    }
                });
        }
        tx
    })
}

struct OneshotState<R> {
    value: Option<R>,
    waker: Option<Waker>,
    done: bool,
}

pub struct OneshotReceiver<R> {
    state: Arc<Mutex<OneshotState<R>>>,
}

impl<R> Future for OneshotReceiver<R> {
    type Output = R;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(value) = guard.value.take() {
            return Poll::Ready(value);
        }
        if guard.done {
            panic!("blocking worker job terminated without sending a result");
        }
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

pub enum BlockingFuture<R> {
    Test(Pin<Box<Task<R>>>),
    Worker(OneshotReceiver<R>),
}

impl<R: 'static> Future for BlockingFuture<R> {
    type Output = R;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.get_mut() {
            Self::Test(task) => task.as_mut().poll(cx),
            Self::Worker(rx) => Pin::new(rx).poll(cx),
        }
    }
}

/// Runs a synchronous blocking closure on the fixed 2-thread `ag-panel-io` worker pool in
/// production (avoiding uncapped OS threadpool growth), and delegates to GPUI's deterministic
/// test executor under `TestAppContext` so `run_until_parked()` remains synchronous and reliable.
pub fn spawn_blocking<R, F>(executor: &BackgroundExecutor, job: F) -> BlockingFuture<R>
where
    R: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
{
    if executor.is_test() {
        return BlockingFuture::Test(Box::pin(executor.spawn(async move { job() })));
    }
    let state = Arc::new(Mutex::new(OneshotState {
        value: None,
        waker: None,
        done: false,
    }));
    let state_tx = Arc::clone(&state);
    let tx = blocking_worker_sender();
    let wrapped: WorkerJob = Box::new(move || {
        let result = job();
        let waker = {
            let mut guard = state_tx
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.value = Some(result);
            guard.done = true;
            guard.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    });
    if let Err(mpsc::SendError(unexecuted)) = tx.send(wrapped) {
        unexecuted();
    }
    BlockingFuture::Worker(OneshotReceiver { state })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::Wake;

    struct CountingWaker(AtomicUsize);
    impl Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn event_channel_wakes_and_batches_events_until_sender_drops() {
        let (tx, rx) = event_channel::<i32>();
        let counter = Arc::new(CountingWaker(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&counter));
        let mut cx = Context::from_waker(&waker);

        let mut fut = rx.recv_batch();
        assert_eq!(Pin::new(&mut fut).poll(&mut cx), Poll::Pending);

        tx.send(1).unwrap();
        tx.send(2).unwrap();
        assert!(counter.0.load(Ordering::SeqCst) >= 1);
        assert_eq!(
            Pin::new(&mut fut).poll(&mut cx),
            Poll::Ready(Some(vec![1, 2]))
        );

        let mut fut_close = rx.recv_batch();
        assert_eq!(Pin::new(&mut fut_close).poll(&mut cx), Poll::Pending);
        drop(tx);
        assert_eq!(Pin::new(&mut fut_close).poll(&mut cx), Poll::Ready(None));
    }

    #[test]
    fn blocking_worker_pool_executes_jobs_and_delivers_result() {
        let state = Arc::new(Mutex::new(OneshotState {
            value: None::<usize>,
            waker: None,
            done: false,
        }));
        let state_tx = Arc::clone(&state);
        let counter = Arc::new(CountingWaker(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&counter));
        let tx = blocking_worker_sender();
        let (done_tx, done_rx) = mpsc::channel();
        tx.send(Box::new(move || {
            let w = {
                let mut guard = state_tx.lock().unwrap();
                guard.value = Some(42);
                guard.done = true;
                guard.waker.take()
            };
            if let Some(w) = w {
                w.wake();
            }
            let _ = done_tx.send(());
        }))
        .expect("enqueue job");
        done_rx.recv().expect("wait for worker");

        let mut rx = OneshotReceiver { state };
        let mut cx = Context::from_waker(&waker);
        assert_eq!(Pin::new(&mut rx).poll(&mut cx), Poll::Ready(42));
    }
}
