//! Private bounded JSON/HTTP helpers. No shell, proxy discovery or redirects.
use crate::{ConfigError, Result, atomic_write};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 4 * 1024 * 1024;
pub(crate) fn read_json(path: &Path) -> Option<Value> {
    read_json_required(path).ok()
}
pub(crate) fn read_json_required(path: &Path) -> Result<Value> {
    let data = read_bytes(path)?
        .ok_or_else(|| ConfigError::new("FILE_MISSING", "file", "本机记录不存在。"))?;
    let text = std::str::from_utf8(&data)
        .map_err(|_| ConfigError::new("INPUT_JSON", "file", "本机记录不是有效 UTF-8。"))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| ConfigError::new("INPUT_JSON", "file", "本机 JSON 记录损坏。"))
}
pub(crate) fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ConfigError::new("FILE_READ", "file", "无法读取本机记录。")),
    };
    let mut bytes = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ConfigError::new("FILE_READ", "file", "无法读取本机记录。"))?;
    if bytes.len() as u64 > LIMIT {
        return Err(ConfigError::new(
            "FILE_SIZE",
            "file",
            "本机记录超过大小上限。",
        ));
    }
    Ok(Some(bytes))
}
pub(crate) fn write_json(path: &Path, value: &Value) -> Result<()> {
    atomic_write(
        path,
        &serde_json::to_vec(value)
            .map_err(|_| ConfigError::new("SERIALIZE", "file", "无法序列化本机记录。"))?,
    )
}
pub(crate) fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(ConfigError::new("FILE_WRITE", "file", "无法清理本机记录。")),
    }
}
pub(crate) struct FileBackup {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}
impl FileBackup {
    pub fn capture(path: &Path) -> Result<Self> {
        Ok(Self {
            path: path.to_path_buf(),
            bytes: read_bytes(path)?,
        })
    }
    pub fn restore(&self) -> Result<()> {
        if read_bytes(&self.path)? == self.bytes {
            return Ok(());
        }
        match &self.bytes {
            Some(bytes) => atomic_write(&self.path, bytes),
            None => remove_file(&self.path),
        }
    }
}
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}
/// Parses UTC ISO timestamps emitted by Node and Windows PowerShell, including fractional seconds.
pub(crate) fn timestamp_ms(text: &str) -> Option<u64> {
    let text = text
        .strip_suffix('Z')
        .or_else(|| text.strip_suffix("+00:00"))?;
    let (date, time) = text.split_once('T')?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    if d.next().is_some() || !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][month as usize - 1];
    if !(1..=days).contains(&day) {
        return None;
    }
    let (time, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut t = time.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let minute: i64 = t.next()?.parse().ok()?;
    let second: i64 = t.next()?.parse().ok()?;
    if t.next().is_some()
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
        || !(0..60).contains(&second)
        || frac.len() > 9
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let millis: i64 = format!("{frac:0<3}")[..3].parse().ok()?;
    let y = year - i64::from(month <= 2);
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let days =
        era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + day - 1 - 719468;
    u64::try_from(((days * 24 + hour) * 60 * 60 + minute * 60 + second) * 1000 + millis).ok()
}

pub(crate) fn http_json(
    address: IpAddr,
    port: u16,
    path: &str,
    token: Option<&str>,
    connect_ms: u64,
    timeout_ms: u64,
) -> Result<Value> {
    let err = || {
        ConfigError::new(
            "LOCAL_HTTP",
            "controller",
            "回环控制接口未返回有效响应。禁止代理和重定向，未输出私有请求。 ",
        )
    };
    if ![
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ]
    .contains(&address)
        || !["/proxies", "/json/version"].contains(&path)
        || port == 0
    {
        return Err(err());
    }
    if token.is_some_and(|t| {
        t.len() != 64
            || !t
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return Err(err());
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(1, 120000));
    let mut stream = TcpStream::connect_timeout(
        &SocketAddr::new(address, port),
        Duration::from_millis(connect_ms.min(timeout_ms).clamp(1, 120000)),
    )
    .map_err(|_| err())?;
    let host = SocketAddr::new(address, port);
    let mut request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: application/json\r\n"
    );
    if let Some(token) = token {
        request.push_str("Authorization: Bearer ");
        request.push_str(token);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream
        .set_write_timeout(Some(Duration::from_millis(timeout_ms.clamp(1, 120000))))
        .map_err(|_| err())?;
    stream.write_all(request.as_bytes()).map_err(|_| err())?;
    let mut data = Vec::new();
    let mut buffer = [0_u8; 8192];
    let mut response = None;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(err)?;
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|_| err())?;
        let n = stream.read(&mut buffer).map_err(|_| err())?;
        if data.len().saturating_add(n) as u64 > LIMIT {
            return Err(err());
        }
        data.extend_from_slice(&buffer[..n]);
        if response.is_none() {
            response = HttpResponse::header(&data).map_err(|()| err())?;
        }
        if let Some(response) = &mut response
            && let Some(value) = response.json(&data, n == 0).map_err(|()| err())?
        {
            return Ok(value);
        }
        if n == 0 {
            return Err(err());
        }
    }
}

enum HttpFraming {
    Length(usize),
    Chunked(ChunkedBody),
    UntilEof,
}
struct HttpResponse {
    body_start: usize,
    framing: HttpFraming,
}
impl HttpResponse {
    fn header(data: &[u8]) -> std::result::Result<Option<Self>, ()> {
        // Refuse redirects/auth failures as soon as the status line is available.
        let Some(line_end) = data.windows(2).position(|p| p == b"\r\n") else {
            return Ok(None);
        };
        let mut status = std::str::from_utf8(&data[..line_end])
            .map_err(|_| ())?
            .split_whitespace();
        if !matches!(status.next(), Some("HTTP/1.0" | "HTTP/1.1")) || status.next() != Some("200") {
            return Err(());
        }
        let Some(end) = data.windows(4).position(|p| p == b"\r\n\r\n") else {
            return Ok(None);
        };
        let header = std::str::from_utf8(&data[..end]).map_err(|_| ())?;
        let mut chunked = false;
        let mut length = None;
        for line in header.split("\r\n").skip(1) {
            let (key, value) = line.split_once(':').ok_or(())?;
            let value = value.trim();
            if key.eq_ignore_ascii_case("content-length") {
                if length.is_some()
                    || value.is_empty()
                    || !value.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(());
                }
                length = Some(value.parse::<usize>().map_err(|_| ())?);
            }
            if key.eq_ignore_ascii_case("transfer-encoding") {
                if chunked || !value.eq_ignore_ascii_case("chunked") {
                    return Err(());
                }
                chunked = true;
            }
        }
        let body_start = end + 4;
        let framing = match (length, chunked) {
            (Some(_), true) => return Err(()),
            (Some(n), false) => {
                if body_start
                    .checked_add(n)
                    .is_none_or(|total| total as u64 > LIMIT)
                {
                    return Err(());
                }
                HttpFraming::Length(n)
            }
            (None, true) => HttpFraming::Chunked(ChunkedBody::default()),
            (None, false) => HttpFraming::UntilEof,
        };
        Ok(Some(Self {
            body_start,
            framing,
        }))
    }

    fn json(&mut self, data: &[u8], eof: bool) -> std::result::Result<Option<Value>, ()> {
        let body = data.get(self.body_start..).ok_or(())?;
        let ready = match &mut self.framing {
            HttpFraming::Length(n) => body.get(..*n),
            HttpFraming::Chunked(chunks) => {
                if chunks.advance(body)? {
                    Some(chunks.decoded.as_slice())
                } else {
                    None
                }
            }
            HttpFraming::UntilEof => eof.then_some(body),
        };
        match ready {
            Some(body) => serde_json::from_slice(body).map(Some).map_err(|_| ()),
            None if eof => Err(()),
            None => Ok(None),
        }
    }
}

#[derive(Default)]
struct ChunkedBody {
    next: usize,
    decoded: Vec<u8>,
}
impl ChunkedBody {
    fn advance(&mut self, body: &[u8]) -> std::result::Result<bool, ()> {
        loop {
            let remaining = body.get(self.next..).ok_or(())?;
            let Some(end) = remaining.windows(2).position(|p| p == b"\r\n") else {
                return Ok(false);
            };
            let size = std::str::from_utf8(&remaining[..end])
                .map_err(|_| ())?
                .split(';')
                .next()
                .ok_or(())?;
            if size.is_empty() || !size.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(());
            }
            let n = usize::from_str_radix(size, 16).map_err(|_| ())?;
            if n > LIMIT as usize || self.decoded.len().saturating_add(n) as u64 > LIMIT {
                return Err(());
            }
            let content_start = end + 2;
            let content_end = content_start.checked_add(n).ok_or(())?;
            let chunk_end = content_end.checked_add(2).ok_or(())?;
            if remaining.len() < chunk_end {
                return Ok(false);
            }
            if &remaining[content_end..chunk_end] != b"\r\n" {
                return Err(());
            }
            if n == 0 {
                return Ok(true);
            }
            self.decoded
                .extend_from_slice(&remaining[content_start..content_end]);
            self.next = self.next.checked_add(chunk_end).ok_or(())?;
        }
    }
}

#[cfg(test)]
fn parse_http(data: &[u8]) -> Option<Value> {
    if data.len() as u64 > LIMIT {
        return None;
    }
    HttpResponse::header(data).ok()??.json(data, true).ok()?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utc_heartbeat_parses_both_runtime_formats() {
        assert_eq!(timestamp_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(
            timestamp_ms("2026-12-05T12:34:56.1234567+00:00"),
            timestamp_ms("2026-12-05T12:34:56.123Z")
        );
        assert!(timestamp_ms("2026-02-30T12:34:56Z").is_none());
        assert_eq!(timestamp_ms("2000-01-01T00:00:00Z"), Some(946684800000));
    }
    #[test]
    fn local_http_rejects_redirects_and_truncation_and_decodes_utf8_chunks() {
        let body = "{\"标签\":\"中文\"}";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(parse_http(response.as_bytes()).unwrap()["标签"], "中文");
        assert!(
            parse_http(b"HTTP/1.1 302 Found\r\nLocation: http://example.org\r\n\r\n{}").is_none()
        );
        assert!(parse_http(b"HTTP/1.1 200 OK\r\nContent-Length: 999\r\n\r\n{}").is_none());
        assert_eq!(
            parse_http(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n"
            ),
            Some(serde_json::json!({}))
        );
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    #[test]
    fn r03_ipv6_http_host_uses_bracketed_authority() {
        let _loopback = loopback_test_lock();
        let listener = std::net::TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .unwrap();
            String::from_utf8(request).unwrap()
        });
        assert_eq!(
            http_json(
                IpAddr::V6(Ipv6Addr::LOCALHOST),
                port,
                "/json/version",
                None,
                2000,
                2000
            )
            .unwrap(),
            serde_json::json!({})
        );
        assert!(
            server
                .join()
                .unwrap()
                .contains(&format!("\r\nHost: [::1]:{port}\r\n"))
        );
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::{
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread::{self, JoinHandle},
    };

    pub struct KeepAliveServer {
        pub port: u16,
        requested: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        worker: Option<JoinHandle<bool>>,
    }
    impl KeepAliveServer {
        pub fn new(listener: TcpListener, fragments: Vec<Vec<u8>>) -> Self {
            let port = listener.local_addr().unwrap().port();
            listener.set_nonblocking(true).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let requested = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let received = requested.clone();
            let worker = thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    if stopped.load(Ordering::Relaxed) || Instant::now() >= deadline {
                        return false;
                    }
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(1))
                        }
                        Err(_) => return false,
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_millis(25)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0_u8; 1024];
                loop {
                    if stopped.load(Ordering::Relaxed) || Instant::now() >= deadline {
                        return false;
                    }
                    match stream.read(&mut buffer) {
                        Ok(0) => return false,
                        Ok(n) => {
                            request.extend_from_slice(&buffer[..n]);
                            if request.windows(4).any(|p| p == b"\r\n\r\n") {
                                break;
                            }
                            if request.len() > 8192 {
                                return false;
                            }
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(_) => return false,
                    }
                }
                received.store(true, Ordering::Relaxed);
                for fragment in fragments {
                    if stream.write_all(&fragment).is_err() {
                        return false;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                // Do not close after the response: the client must delimit it and disconnect.
                loop {
                    if stopped.load(Ordering::Relaxed) || Instant::now() >= deadline {
                        return false;
                    }
                    match stream.read(&mut buffer) {
                        Ok(0) => return true,
                        Ok(_) => {}
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(error) => return error.kind() == std::io::ErrorKind::ConnectionReset,
                    }
                }
            });
            Self {
                port,
                requested,
                stop,
                worker: Some(worker),
            }
        }
        pub fn was_requested(&self) -> bool {
            self.requested.load(Ordering::Relaxed)
        }
        pub fn client_disconnected(&mut self) -> bool {
            self.worker.take().unwrap().join().unwrap()
        }
    }
    impl Drop for KeepAliveServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(test)]
mod keep_alive_tests {
    use super::{test_support::KeepAliveServer, *};
    use std::net::TcpListener;

    fn call(fragments: Vec<Vec<u8>>) -> (Result<Value>, Duration) {
        let _loopback = loopback_test_lock();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut server = KeepAliveServer::new(listener, fragments);
        let start = Instant::now();
        let result = http_json(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            server.port,
            "/json/version",
            None,
            500,
            3000,
        );
        let elapsed = start.elapsed();
        assert!(server.was_requested());
        assert!(
            server.client_disconnected(),
            "client must close, not wait for server EOF"
        );
        eprintln!("keep-alive completed in {elapsed:?} (timeout 3000 ms)");
        (result, elapsed)
    }

    #[test]
    fn keep_alive_content_length_completes_without_eof() {
        let body = "{\"标签\":\"中文\",\"Browser\":\"fixture\"}";
        let (result, elapsed) = call(vec![
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r",
                body.len()
            )
            .into_bytes(),
            [b"\n".as_slice(), body.as_bytes()].concat(),
        ]);
        assert_eq!(result.unwrap()["标签"], "中文");
        assert!(
            elapsed < Duration::from_millis(750),
            "waited for EOF: {elapsed:?}"
        );
    }

    #[test]
    fn keep_alive_chunked_completes_without_eof() {
        let body = "{\"标签\":\"中文\"}".as_bytes();
        let split = 4; // Intentionally split a UTF-8 character across HTTP chunks.
        let (result, elapsed) = call(vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n"
                .to_vec(),
            [format!("{split:x}\r\n").as_bytes(), &body[..split], b"\r\n"].concat(),
            [
                format!("{:x};fixture=yes\r\n", body.len() - split).as_bytes(),
                &body[split..],
                b"\r\n0\r\n",
            ]
            .concat(),
            b"\r\n".to_vec(),
        ]);
        assert_eq!(result.unwrap()["标签"], "中文");
        assert!(
            elapsed < Duration::from_millis(750),
            "waited for EOF: {elapsed:?}"
        );
    }

    #[test]
    fn keep_alive_unauthorized_fails_without_eof() {
        let (result, elapsed) = call(vec![
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 999\r\nConnection: keep-alive\r\n\r\n"
                .to_vec(),
        ]);
        assert_eq!(result.unwrap_err().code, "LOCAL_HTTP");
        assert!(
            elapsed < Duration::from_millis(750),
            "waited for unauthorized body: {elapsed:?}"
        );
    }
}

#[cfg(test)]
pub(crate) fn loopback_test_lock() -> std::sync::MutexGuard<'static, ()> {
    // App endpoint tests enumerate every listener owned by this test process.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod framing_tests {
    use super::{test_support::KeepAliveServer, *};
    use std::net::TcpListener;

    #[test]
    fn framed_json_waits_for_complete_length_or_terminal_chunk() {
        for wire in [
            b"HTTP/1.0 200 OK\r\nContent-Length: 3\r\n\r\n{} ".as_slice(),
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2;ext=x\r\n{}\r\n0\r\n\r\n"
                .as_slice(),
        ] {
            let mut response = None;
            for end in 1..=wire.len() {
                if response.is_none() {
                    response = HttpResponse::header(&wire[..end]).unwrap();
                }
                if let Some(response) = &mut response {
                    let value = response.json(&wire[..end], false).unwrap();
                    assert_eq!(
                        value,
                        (end == wire.len()).then(|| serde_json::json!({})),
                        "byte {end}"
                    );
                }
            }
        }
        let wire = b"HTTP/1.0 200 OK\r\n\r\n{}";
        let mut response = HttpResponse::header(wire).unwrap().unwrap();
        assert!(response.json(wire, false).unwrap().is_none());
        assert_eq!(
            response.json(wire, true).unwrap(),
            Some(serde_json::json!({}))
        );
    }

    #[test]
    fn malformed_truncated_and_oversized_frames_are_rejected() {
        for wire in [
            "HTTP/1.1 401 Unauthorized\r\n",
            "HTTP/1.1 302 Found\r\n",
            "HTTP/2 200 OK\r\n\r\n{}",
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n{}",
            "HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\n{}",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n{}",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n{}",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}xx0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\ng\r\n{}\r\n0\r\n\r\n",
        ] {
            assert!(parse_http(wire.as_bytes()).is_none(), "accepted {wire:?}");
        }
        assert!(parse_http(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n\xff").is_none());
        assert!(
            parse_http(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n\xff\r\n0\r\n\r\n"
            )
            .is_none()
        );
        assert!(
            parse_http(
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", LIMIT + 1).as_bytes()
            )
            .is_none()
        );
        assert!(
            parse_http(
                format!(
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                    LIMIT + 1
                )
                .as_bytes()
            )
            .is_none()
        );
    }

    #[test]
    fn eof_delimited_keep_alive_response_still_obeys_deadline() {
        let _loopback = loopback_test_lock();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut server =
            KeepAliveServer::new(listener, vec![b"HTTP/1.0 200 OK\r\n\r\n{}".to_vec()]);
        let start = Instant::now();
        let error = http_json(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            server.port,
            "/json/version",
            None,
            100,
            150,
        )
        .unwrap_err();
        assert_eq!(error.code, "LOCAL_HTTP");
        assert!(
            start.elapsed() >= Duration::from_millis(100),
            "unframed JSON returned before EOF or deadline"
        );
        assert!(
            start.elapsed() < Duration::from_millis(750),
            "deadline was not enforced"
        );
        assert!(server.client_disconnected());
    }

    #[test]
    fn response_limit_applies_to_every_framing() {
        let _loopback = loopback_test_lock();
        let mut unframed = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
        unframed.resize(LIMIT as usize + 1, b' ');
        for wire in [
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", LIMIT + 1).into_bytes(),
            format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                LIMIT + 1
            )
            .into_bytes(),
            unframed,
        ] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let server = KeepAliveServer::new(listener, vec![wire]);
            let start = Instant::now();
            let error = http_json(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                server.port,
                "/json/version",
                None,
                500,
                3000,
            )
            .unwrap_err();
            assert_eq!(error.code, "LOCAL_HTTP");
            assert!(server.was_requested());
            assert!(
                start.elapsed() < Duration::from_millis(1500),
                "over-limit response waited for timeout"
            );
        }
    }
}
