//! Small audited boundary for Windows handles, process identity and TCP ownership.
#![warn(clippy::undocumented_unsafe_blocks)]
use crate::{ConfigError, Result};
use std::{
    ffi::{OsStr, c_void},
    mem::{offset_of, size_of},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_WINDOW_HANDLE, FILETIME,
        GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LocalFree, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW,
            PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPMODULE,
            TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetExitCodeProcess,
            GetProcessTimes, OpenProcess, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, STARTUPINFOW,
            TerminateProcess, WaitForSingleObject,
        },
    },
    UI::{
        Shell::CommandLineToArgvW,
        WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindow, PostMessageW, WM_CLOSE,
        },
    },
};

const DOTNET_EPOCH: u64 = 504_911_232_000_000_000;
const MAX_BUFFER: usize = 16 * 1024 * 1024;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process: HANDLE,
        class: u32,
        buffer: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

#[derive(Debug)]
struct Handle(HANDLE);
impl Handle {
    fn new(raw: HANDLE) -> Option<Self> {
        (!raw.is_null() && raw != INVALID_HANDLE_VALUE).then_some(Self(raw))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Handle owns a non-null, non-pseudo handle exactly once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}
fn error(field: &str) -> ConfigError {
    ConfigError::new(
        "WINDOWS_API",
        field,
        "无法核对 Windows 系统状态；未接管未知进程。",
    )
}
fn wide(value: &OsStr) -> Result<Vec<u16>> {
    let value: Vec<u16> = value.encode_wide().collect();
    if value.contains(&0) {
        return Err(error("path"));
    }
    Ok(value.into_iter().chain([0]).collect())
}
fn decode(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..value.iter().position(|c| *c == 0).unwrap_or(value.len())])
}

/// FILETIME (1601) and .NET UTC ticks (0001) both count 100 ns intervals.
fn dotnet_ticks(value: FILETIME) -> Option<u64> {
    ((u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime))
        .checked_add(DOTNET_EPOCH)
}

#[derive(Clone, Debug)]
pub(crate) struct Process {
    pub pid: u32,
    #[allow(dead_code)]
    pub parent: u32,
    pub exe: PathBuf,
    pub creation_ticks: u64,
    pub args: Vec<String>,
}
impl Process {
    pub fn same_identity(&self, other: &Self) -> bool {
        self.pid == other.pid
            && self.creation_ticks == other.creation_ticks
            && same_path(&self.exe, &other.exe)
    }
}
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .replace('/', "\\")
        .eq_ignore_ascii_case(&b.to_string_lossy().replace('/', "\\"))
}

fn query_image_path(handle: &Handle, buf: &mut Vec<u16>) -> Option<PathBuf> {
    if buf.len() < 4096 {
        buf.resize(4096, 0);
    }
    loop {
        let mut length = buf.len() as u32;
        // SAFETY: `buf` is initialized and writable for `length` UTF-16 code units; handle is live.
        if unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &mut length) } != 0 {
            return Some(PathBuf::from(decode(&buf[..length as usize])));
        }
        // SAFETY: reads this thread's last Win32 error immediately after the failed call.
        let err = unsafe { GetLastError() };
        if err == ERROR_INSUFFICIENT_BUFFER && buf.len() < 32768 {
            buf.resize(32768, 0);
            continue;
        }
        return None;
    }
}
fn from_handle_with_exe(handle: &Handle, pid: u32, parent: u32, exe: PathBuf) -> Option<Process> {
    let mut created = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the owned handle supports querying; FILETIME outputs live for the call.
    if unsafe { GetProcessTimes(handle.0, &mut created, &mut exit, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let command = command_line(handle).unwrap_or_default();
    Some(Process {
        pid,
        parent,
        exe,
        creation_ticks: dotnet_ticks(created)?,
        args: split_command(&command).unwrap_or_default(),
    })
}
fn from_handle(handle: &Handle, pid: u32, parent: u32) -> Option<Process> {
    let mut path = vec![0_u16; 4096];
    let exe = query_image_path(handle, &mut path)?;
    from_handle_with_exe(handle, pid, parent, exe)
}
fn command_line(handle: &Handle) -> Option<String> {
    let mut needed = 0;
    // SAFETY: the null/zero buffer is a size query; returned length is writable.
    unsafe {
        NtQueryInformationProcess(handle.0, 60, ptr::null_mut(), 0, &mut needed);
    }
    if needed as usize > MAX_BUFFER || (needed as usize) < size_of::<UnicodeString>() {
        return None;
    }
    // usize backing storage provides alignment for the returned UNICODE_STRING and UTF-16.
    let mut buffer = vec![0_usize; (needed as usize).div_ceil(size_of::<usize>())];
    let capacity = buffer.len() * size_of::<usize>();
    // SAFETY: the buffer has at least needed writable bytes and natural pointer alignment.
    if unsafe {
        NtQueryInformationProcess(
            handle.0,
            60,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } < 0
    {
        return None;
    }
    // SAFETY: the allocation is aligned and its checked length includes a complete header.
    let header = unsafe { &*buffer.as_ptr().cast::<UnicodeString>() };
    let start = header.buffer as usize;
    let base = buffer.as_ptr() as usize;
    let length = usize::from(header.length);
    if length % 2 != 0
        || !start.is_multiple_of(2)
        || start < base
        || start.checked_add(length)? > base.checked_add(capacity)?
    {
        return None;
    }
    // SAFETY: the returned pointer and length have been range/alignment checked inside our owned allocation.
    Some(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(header.buffer, length / 2)
    }))
}
pub(crate) fn split_command(command: &str) -> Result<Vec<String>> {
    if command.is_empty() {
        return Ok(Vec::new());
    }
    let command = wide(OsStr::new(command))?;
    let mut count = 0;
    // SAFETY: input is null-terminated UTF-16; count is a writable output.
    let raw = unsafe { CommandLineToArgvW(command.as_ptr(), &mut count) };
    if raw.is_null() {
        return Err(error("command_line"));
    }
    let mut result = Vec::new();
    // SAFETY: CommandLineToArgvW returns count valid null-terminated UTF-16 strings in a LocalAlloc block.
    unsafe {
        for index in 0..count as usize {
            let string = *raw.add(index);
            let mut n = 0;
            while *string.add(n) != 0 {
                n += 1;
            }
            result.push(String::from_utf16_lossy(std::slice::from_raw_parts(
                string, n,
            )));
        }
        LocalFree(raw.cast());
    }
    Ok(result)
}
pub(crate) fn process(pid: u32) -> Option<Process> {
    // SAFETY: OpenProcess takes a numeric PID and returns a separately owned handle, if accessible.
    let handle = Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    from_handle(&handle, pid, 0)
}
pub(crate) fn processes_matching(
    mut matches: impl FnMut(u32, &Path) -> bool,
) -> Result<Vec<Process>> {
    // SAFETY: snapshot flags and PID 0 are defined for system-wide process enumeration.
    let snapshot = Handle::new(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })
        .ok_or_else(|| error("processes"))?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut path_buf = vec![0_u16; 4096];
    let mut result = Vec::new();
    // SAFETY: entry is correctly sized, initialized and writable; snapshot remains open.
    let mut present = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
    while present {
        let pid = entry.th32ProcessID;
        if let Some(handle) =
            // SAFETY: OpenProcess takes a numeric PID and returns a separately owned handle, if accessible.
            Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
            && let Some(exe) = query_image_path(&handle, &mut path_buf)
            && matches(pid, &exe)
            && let Some(item) = from_handle_with_exe(&handle, pid, entry.th32ParentProcessID, exe)
        {
            result.push(item);
        }
        // SAFETY: same valid snapshot and output structure as above.
        present = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
    }
    Ok(result)
}
pub(crate) fn module_loaded(process: &Process, expected: &Path) -> bool {
    if !self::process(process.pid).is_some_and(|p| p.same_identity(process)) {
        return false;
    }
    // SAFETY: toolhelp snapshot is read-only for the given PID.
    let Some(handle) = Handle::new(unsafe {
        CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, process.pid)
    }) else {
        return false;
    };
    let mut entry = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: initialized correctly sized module entry and valid snapshot.
    let mut present = unsafe { Module32FirstW(handle.0, &mut entry) } != 0;
    while present {
        if same_path(Path::new(&decode(&entry.szExePath)), expected) {
            return true;
        }
        // SAFETY: snapshot and writable output are still live.
        present = unsafe { Module32NextW(handle.0, &mut entry) } != 0;
    }
    false
}

struct Windows {
    pid: u32,
    handles: Vec<HWND>,
}
/// # Safety
/// data must point to a live exclusive Windows value for this synchronous EnumWindows call.
unsafe extern "system" fn collect_window(window: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumWindows is synchronous and the caller passes an exclusive stack value.
    let windows = unsafe { &mut *(data as *mut Windows) };
    let mut pid = 0;
    // SAFETY: window is supplied by EnumWindows; pid is a writable output.
    unsafe {
        GetWindowThreadProcessId(window, &mut pid);
    }
    if pid == windows.pid {
        windows.handles.push(window);
    }
    1
}
fn windows(pid: u32) -> Result<Vec<HWND>> {
    let mut windows = Windows {
        pid,
        handles: Vec::new(),
    };
    // SAFETY: callback cannot outlive this synchronous call and data references the matching type.
    if unsafe {
        EnumWindows(
            Some(collect_window),
            (&mut windows as *mut Windows) as LPARAM,
        )
    } == 0
    {
        return Err(error("windows"));
    }
    Ok(windows.handles)
}
pub(crate) fn has_window(pid: u32) -> bool {
    windows(pid).is_ok_and(|w| !w.is_empty())
}
fn verified_handle(expected: &Process, access: u32) -> Result<Handle> {
    // SAFETY: requested rights are constrained by our callers to query/wait/terminate.
    let handle = Handle::new(unsafe {
        OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, 0, expected.pid)
    })
    .ok_or_else(|| error("process"))?;
    if !from_handle(&handle, expected.pid, 0).is_some_and(|p| p.same_identity(expected)) {
        return Err(error("process_identity"));
    }
    Ok(handle)
}
pub(crate) fn wait(expected: &Process, timeout: Duration) -> Result<bool> {
    if process(expected.pid).is_none() {
        return Ok(true);
    }
    let handle = verified_handle(expected, PROCESS_SYNCHRONIZE)?;
    // SAFETY: the verified live handle has synchronization rights; the timeout is bounded.
    match unsafe {
        WaitForSingleObject(
            handle.0,
            timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32,
        )
    } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(error("wait")),
    }
}
pub(crate) fn close_windows(expected: &Process) -> Result<bool> {
    let _handle = verified_handle(expected, PROCESS_SYNCHRONIZE)?;
    let handles = windows(expected.pid)?;
    if handles.is_empty() {
        return Ok(false);
    }
    for window in handles {
        post_close_window(window, expected.pid)?;
    }
    Ok(true)
}
fn post_close_window(window: HWND, expected_pid: u32) -> Result<()> {
    // SAFETY: IsWindow accepts even a destroyed handle and does not dereference caller memory.
    if unsafe { IsWindow(window) } == 0 {
        return Ok(());
    }
    let mut pid = 0;
    // SAFETY: the PID output is valid; zero means the enumerated window has already gone away.
    unsafe {
        GetWindowThreadProcessId(window, &mut pid);
    }
    if pid == 0 {
        return Ok(());
    }
    if pid != expected_pid {
        return Err(error("window_identity"));
    }
    // SAFETY: WM_CLOSE carries no pointers or focus changes. The owner was checked immediately above.
    if unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } == 0 {
        // SAFETY: read this thread's error immediately after the failed API call.
        let last_error = unsafe { GetLastError() };
        // SAFETY: a sibling window may have been destroyed while handling the first WM_CLOSE.
        if last_error != ERROR_INVALID_WINDOW_HANDLE && unsafe { IsWindow(window) } != 0 {
            return Err(error("close_window"));
        }
    }
    Ok(())
}

pub(crate) fn terminate(expected: &Process, timeout: Duration) -> Result<()> {
    if process(expected.pid).is_none() {
        return Ok(());
    }
    let handle = verified_handle(expected, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE)?;
    // SAFETY: the SAME open handle whose executable and creation time were verified is terminated, preventing PID reuse races.
    if unsafe { TerminateProcess(handle.0, 1) } == 0 {
        return Err(error("terminate"));
    }
    // SAFETY: verified handle is live with wait rights.
    if unsafe {
        WaitForSingleObject(
            handle.0,
            timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32,
        )
    } != WAIT_OBJECT_0
    {
        return Err(error("wait"));
    }
    Ok(())
}
fn quote(value: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for ch in value.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        if ch == '"' {
            out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat_n('\\', slashes));
        }
        slashes = 0;
        out.push(ch);
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}
/// Pins the exact newly-created process for cleanup before identity commit.
pub(crate) struct ChildProcess {
    pub process: Process,
    handle: Handle,
}
impl ChildProcess {
    pub fn terminate(&self, timeout: Duration) -> Result<()> {
        // SAFETY: the original CreateProcess handle pins this child, never a reused PID.
        if unsafe { WaitForSingleObject(self.handle.0, 0) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        // SAFETY: only the original child can be terminated through this retained handle.
        if unsafe { TerminateProcess(self.handle.0, 1) } == 0 {
            return Err(error("terminate_child"));
        }
        // SAFETY: the retained handle remains valid for the finite exit wait.
        if unsafe {
            WaitForSingleObject(
                self.handle.0,
                timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32,
            )
        } != WAIT_OBJECT_0
        {
            return Err(error("wait_child"));
        }
        Ok(())
    }
}
pub(crate) fn spawn_retained(
    exe: &Path,
    args: &[String],
    directory: &Path,
    hidden: bool,
) -> Result<ChildProcess> {
    spawn_retained_with_env(exe, args, directory, hidden, &[])
}
pub(crate) fn spawn_retained_with_env(
    exe: &Path,
    args: &[String],
    directory: &Path,
    hidden: bool,
    env_overrides: &[(&str, &str)],
) -> Result<ChildProcess> {
    let (process, handle) = create_child_with_env(exe, args, directory, hidden, env_overrides)?;
    Ok(ChildProcess { process, handle })
}
pub(crate) fn spawn(
    exe: &Path,
    args: &[String],
    directory: &Path,
    hidden: bool,
) -> Result<Process> {
    create_child_with_env(exe, args, directory, hidden, &[]).map(|(process, _handle)| process)
}
fn build_unicode_env_block(env_overrides: &[(&str, &str)]) -> Result<Option<Vec<u16>>> {
    if env_overrides.is_empty() {
        return Ok(None);
    }
    let mut merged =
        std::collections::BTreeMap::<String, (std::ffi::OsString, std::ffi::OsString)>::new();
    for (key, value) in std::env::vars_os() {
        let lookup = key.to_string_lossy().to_uppercase();
        merged.insert(lookup, (key, value));
    }
    for (key, value) in env_overrides {
        if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
            return Err(error("env"));
        }
        let lookup = key.to_uppercase();
        merged.insert(
            lookup,
            (
                std::ffi::OsString::from(key),
                std::ffi::OsString::from(value),
            ),
        );
    }
    let mut block = Vec::new();
    for (_, (key, value)) in merged {
        let mut entry = key.encode_wide().collect::<Vec<u16>>();
        if entry.contains(&0) {
            return Err(error("env"));
        }
        entry.push(b'=' as u16);
        let val_wide = value.encode_wide().collect::<Vec<u16>>();
        if val_wide.contains(&0) {
            return Err(error("env"));
        }
        entry.extend(val_wide);
        entry.push(0);
        block.extend(entry);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(Some(block))
}
fn create_child_with_env(
    exe: &Path,
    args: &[String],
    directory: &Path,
    hidden: bool,
    env_overrides: &[(&str, &str)],
) -> Result<(Process, Handle)> {
    let executable = wide(exe.as_os_str())?;
    let directory = wide(directory.as_os_str())?;
    let command = std::iter::once(exe.to_string_lossy().into_owned())
        .chain(args.iter().cloned())
        .map(|s| quote(&s))
        .collect::<Vec<_>>()
        .join(" ");
    let mut command = wide(OsStr::new(&command))?;
    let env_block = build_unicode_env_block(env_overrides)?;
    let mut flags = if hidden { CREATE_NO_WINDOW } else { 0 };
    let env_ptr = if let Some(ref block) = env_block {
        flags |= CREATE_UNICODE_ENVIRONMENT;
        block.as_ptr().cast::<c_void>()
    } else {
        ptr::null()
    };
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: all strings are null-terminated; env_ptr is either null or points to a live double-NUL-terminated UTF-16 block matching CREATE_UNICODE_ENVIRONMENT; output is initialized; no inherited handles or raw user command is used.
    if unsafe {
        CreateProcessW(
            executable.as_ptr(),
            command.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            flags,
            env_ptr,
            directory.as_ptr(),
            &startup,
            &mut info,
        )
    } == 0
    {
        return Err(error("start_process"));
    }
    let handle = Handle::new(info.hProcess).ok_or_else(|| error("start_process"))?;
    let _thread = Handle::new(info.hThread);
    let process =
        from_handle(&handle, info.dwProcessId, 0).ok_or_else(|| error("start_identity"))?;
    Ok((process, handle))
}
pub(crate) fn run(
    exe: &Path,
    args: &[String],
    directory: &Path,
    timeout: Duration,
) -> Result<bool> {
    let (_process, handle) = create_child_with_env(exe, args, directory, true, &[])?;
    wait_child(&handle, timeout)
}

#[derive(Clone, Debug)]
pub(crate) struct CapturedOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    /// Bounded stderr drained to avoid child pipe deadlock; intentionally not echoed to callers.
    #[allow(dead_code)]
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    #[allow(dead_code)]
    pub stderr_truncated: bool,
}

fn drain_bounded<R: std::io::Read>(mut reader: R, limit: usize) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut chunk = [0_u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = limit.saturating_sub(out.len());
                if remaining > 0 {
                    let take = n.min(remaining);
                    out.extend_from_slice(&chunk[..take]);
                }
                if n > remaining {
                    truncated = true;
                }
            }
        }
    }
    (out, truncated)
}

pub(crate) fn run_captured(
    exe: &Path,
    args: &[String],
    directory: &Path,
    env_overrides: &[(&str, &str)],
    timeout: Duration,
    max_stdout: usize,
    max_stderr: usize,
) -> Result<CapturedOutput> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut command = Command::new(exe);
    command
        .args(args)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    for (key, value) in env_overrides {
        command.env(key, value);
    }
    let mut child = command
        .spawn()
        .map_err(|_| ConfigError::new("PROCESS_SPAWN", "process", "无法启动受控子进程。"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        stdout_pipe
            .map(|pipe| drain_bounded(pipe, max_stdout))
            .unwrap_or_default()
    });
    let stderr_reader = std::thread::spawn(move || {
        stderr_pipe
            .map(|pipe| drain_bounded(pipe, max_stderr))
            .unwrap_or_default()
    });

    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_reader.join();
                    let _ = stderr_reader.join();
                    return Err(ConfigError::new(
                        "PROCESS_TIMEOUT",
                        "process",
                        "子命令超时；已仅清理本次启动的子进程。",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10).min(remaining));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(error("wait_child"));
            }
        }
    };
    let (stdout, stdout_truncated) = stdout_reader.join().unwrap_or_default();
    let (stderr, stderr_truncated) = stderr_reader.join().unwrap_or_default();
    Ok(CapturedOutput {
        exit_code: status.code(),
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
    })
}
fn wait_child(handle: &Handle, timeout: Duration) -> Result<bool> {
    let milliseconds = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // SAFETY: this original CreateProcess handle pins the exact child even after it exits.
    match unsafe { WaitForSingleObject(handle.0, milliseconds) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => {
            // SAFETY: only the exact child created by this operation can be terminated through this handle.
            let terminated = unsafe { TerminateProcess(handle.0, 1) } != 0;
            // SAFETY: the retained child handle remains valid, including if it exited at the deadline.
            let stopped = unsafe { WaitForSingleObject(handle.0, milliseconds) } == WAIT_OBJECT_0;
            if !stopped {
                return Err(error(if terminated {
                    "wait_child"
                } else {
                    "terminate_child"
                }));
            }
            return Err(ConfigError::new(
                "PROCESS_TIMEOUT",
                "process",
                "子命令超时；已仅清理本次启动的子进程。",
            ));
        }
        _ => return Err(error("wait_child")),
    }
    let mut code = 0;
    // SAFETY: the original child handle is valid after exit and code is writable.
    if unsafe { GetExitCodeProcess(handle.0, &mut code) } == 0 {
        return Err(error("exit_code"));
    }
    Ok(code == 0)
}

#[derive(Clone, Debug)]
pub(crate) struct Listener {
    pub address: IpAddr,
    pub port: u16,
    pub pid: u32,
}
pub(crate) fn listeners() -> Result<Vec<Listener>> {
    let mut result = Vec::new();
    for family in [AF_INET, AF_INET6] {
        let mut length = 0_u32;
        // SAFETY: a null buffer and zero length requests the required table size.
        unsafe {
            GetExtendedTcpTable(
                ptr::null_mut(),
                &mut length,
                0,
                u32::from(family),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            );
        }
        let mut completed = false;
        for _ in 0..4 {
            if length < 4 || length as usize > MAX_BUFFER {
                return Err(error("tcp_table"));
            }
            let mut data = vec![0_u32; (length as usize).div_ceil(4)];
            let capacity = data.len() * 4;
            // SAFETY: allocation holds at least length writable bytes; header and rows have <=4 byte alignment.
            let rc = unsafe {
                GetExtendedTcpTable(
                    data.as_mut_ptr().cast(),
                    &mut length,
                    0,
                    u32::from(family),
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            if rc == 122 {
                continue;
            }
            if rc != 0 || length as usize > capacity {
                return Err(error("tcp_table"));
            }
            let count = data[0] as usize;
            let (offset, row_size) = if family == AF_INET {
                (
                    offset_of!(MIB_TCPTABLE_OWNER_PID, table),
                    size_of::<MIB_TCPROW_OWNER_PID>(),
                )
            } else {
                (
                    offset_of!(MIB_TCP6TABLE_OWNER_PID, table),
                    size_of::<MIB_TCP6ROW_OWNER_PID>(),
                )
            };
            if offset > length as usize || count > (length as usize - offset) / row_size {
                return Err(error("tcp_table"));
            }
            for n in 0..count {
                // SAFETY: offset + count*row_size was checked against the returned allocation length; unaligned read avoids layout assumptions.
                let listener = unsafe {
                    let p = data.as_ptr().cast::<u8>().add(offset + n * row_size);
                    if family == AF_INET {
                        let row = ptr::read_unaligned(p.cast::<MIB_TCPROW_OWNER_PID>());
                        Listener {
                            address: Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()).into(),
                            port: u16::from_be(row.dwLocalPort as u16),
                            pid: row.dwOwningPid,
                        }
                    } else {
                        let row = ptr::read_unaligned(p.cast::<MIB_TCP6ROW_OWNER_PID>());
                        Listener {
                            address: Ipv6Addr::from(row.ucLocalAddr).into(),
                            port: u16::from_be(row.dwLocalPort as u16),
                            pid: row.dwOwningPid,
                        }
                    }
                };
                result.push(listener);
            }
            completed = true;
            break;
        }
        if !completed {
            return Err(error("tcp_table"));
        }
    }
    Ok(result)
}

/// Returns the host's current local UTC offset in minutes (`UTC+8` -> `+480`, `UTC-5` -> `-300`).
/// Falls back to `0` (UTC) if the Win32 query fails or reports an out-of-range bias.
pub(crate) fn local_timezone_offset_minutes() -> i32 {
    use windows_sys::Win32::System::Time::{
        GetTimeZoneInformation, TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION,
    };
    const TIME_ZONE_ID_UNKNOWN: u32 = 0;
    const TIME_ZONE_ID_STANDARD: u32 = 1;
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;

    let mut tzi = TIME_ZONE_INFORMATION::default();
    // SAFETY: `tzi` is an initialized, writable `TIME_ZONE_INFORMATION` living for the call.
    let id = unsafe { GetTimeZoneInformation(&mut tzi) };
    if id == TIME_ZONE_ID_INVALID {
        return 0;
    }
    let total_bias = match id {
        TIME_ZONE_ID_UNKNOWN => Some(tzi.Bias),
        TIME_ZONE_ID_STANDARD => tzi.Bias.checked_add(tzi.StandardBias),
        TIME_ZONE_ID_DAYLIGHT => tzi.Bias.checked_add(tzi.DaylightBias),
        _ => None,
    };
    total_bias
        .and_then(i32::checked_neg)
        .filter(|m| (-1439..=1439).contains(m))
        .unwrap_or(0)
}

unsafe extern "system" fn shim_ctrl_handler(ctrl_type: u32) -> i32 {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    i32::from(ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT)
}

/// Registers a custom console control handler that absorbs `CTRL_C` / `CTRL_BREAK`
/// in the shim process without setting the inheritable NULL ignore flag, so interactive
/// child `agy.exe` receives console interrupts normally.
pub(crate) fn ignore_console_ctrl_signals() -> bool {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    // SAFETY: `shim_ctrl_handler` is a valid `'static` Win32 console handler with matching ABI
    // that performs no allocations, locks, or panics.
    unsafe { SetConsoleCtrlHandler(Some(shim_ctrl_handler), 1) != 0 }
}

pub(crate) fn random_token() -> Result<String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0_u8; 32];
    // SAFETY: the system-preferred RNG accepts a null provider and writes exactly the buffer length.
    if unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err(error("random"));
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Used only by isolated fixture executables; creates a hidden top-level window without focus.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn fixture_window(root: &Path, app: bool) -> Result<()> {
    use windows_sys::Win32::{
        System::LibraryLoader::{GetModuleHandleW, LoadLibraryW},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
            PeekMessageW, RegisterClassW, TranslateMessage, WNDCLASSW, WS_OVERLAPPEDWINDOW,
        },
    };
    let class = wide(OsStr::new("AgIsolatedFixtureWindow"))?;
    // SAFETY: null requests the module handle for the current fixture executable.
    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(DefWindowProcW),
        hInstance: instance,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    // SAFETY: wc and its class name remain live throughout registration and window creation.
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err(error("fixture_window"));
    }
    if app {
        let candidate = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("version.dll")))
            .filter(|p| p.is_file())
            .or_else(|| {
                let p = root.join("runtime/app/version.dll");
                p.is_file().then_some(p)
            })
            .unwrap_or_else(|| root.join("app/version.dll"));
        let path = wide(candidate.as_os_str())?;
        // SAFETY: this test DLL is owned; the OS retains the module until fixture process exit.
        if unsafe { LoadLibraryW(path.as_ptr()) }.is_null() {
            return Err(error("fixture_dll"));
        }
    }
    let role = if app { "app" } else { "firefox" };
    let count = if root.join("fixture-multi-window").exists() {
        64
    } else {
        1
    };
    let mut windows = Vec::with_capacity(count);
    for _ in 0..count {
        // SAFETY: registered class; no visible style is set and optional pointers are null.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                1,
                1,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        if window.is_null() {
            return Err(error("fixture_window"));
        }
        windows.push(window);
    }
    std::fs::write(
        root.join(format!("fixture-{role}-window-count")),
        count.to_string(),
    )
    .map_err(|_| error("fixture_window_count"))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    'messages: loop {
        let mut message = MSG::default();
        // SAFETY: writable message; a null filter reads only this fixture thread's windows.
        while unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            if message.message == WM_CLOSE {
                if !root.join("fixture-ignore-close").exists()
                    && !root.join(format!("fixture-ignore-{role}-close")).exists()
                {
                    break 'messages;
                }
            } else {
                // SAFETY: PeekMessageW initialized this message for a window owned by this thread.
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
        if root.join("fixture.shutdown").exists()
            || (app && root.join("fixture-close-app").exists())
            || std::time::Instant::now() >= deadline
        {
            break 'messages;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for window in &windows {
        // SAFETY: all windows were created on this thread and have not been destroyed.
        unsafe {
            DestroyWindow(*window);
        }
    }
    std::fs::write(
        root.join(format!("fixture-{role}-closed-windows")),
        windows.len().to_string(),
    )
    .map_err(|_| error("fixture_window_count"))?;
    Ok(())
}

pub fn is_elevated() -> bool {
    use windows_sys::Win32::{
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let mut token = ptr::null_mut();
    // SAFETY: query-only token; the successful handle is immediately wrapped in RAII.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let Some(token) = Handle::new(token) else {
        return false;
    };
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0;
    // SAFETY: initialized fixed-size output; token is owned and live for the query.
    let result = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    result != 0 && elevation.TokenIsElevated != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filetime_matches_dotnet_epoch_and_full_precision() {
        assert_eq!(
            dotnet_ticks(FILETIME {
                dwLowDateTime: 42,
                dwHighDateTime: 1
            }),
            Some(504_911_236_294_967_338)
        );
        assert_eq!(dotnet_ticks(FILETIME::default()), Some(DOTNET_EPOCH));
    }
    #[test]
    fn quoted_arguments_round_trip_utf16_without_shell() {
        let args = [
            "E:\\程序 目录\\控制.exe",
            "中文标签",
            "",
            "C:\\end\\",
            "a\"b",
            "a;b & c",
        ];
        let command = args.map(quote).join(" ");
        assert_eq!(split_command(&command).unwrap(), args);
        assert!(wide(OsStr::new("bad\0path")).is_err());
    }
    #[test]
    fn self_identity_and_loopback_listener_are_native() {
        let _loopback = crate::control::io::loopback_test_lock();
        let current = process(std::process::id()).expect("self");
        assert!(same_path(&current.exe, &std::env::current_exe().unwrap()));
        assert!(current.creation_ticks > DOTNET_EPOCH);
        for address in [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ] {
            let socket = std::net::TcpListener::bind((address, 0)).unwrap();
            let port = socket.local_addr().unwrap().port();
            assert!(
                listeners()
                    .unwrap()
                    .iter()
                    .any(|l| l.port == port && l.pid == current.pid && l.address == address)
            );
        }
    }
    #[test]
    fn original_child_handle_remains_waitable_after_fast_exit() {
        let exe = std::env::current_exe().unwrap();
        let directory = exe.parent().unwrap();
        let (_process, handle) =
            create_child_with_env(&exe, &["--list".into()], directory, true, &[]).unwrap();
        assert!(wait_child(&handle, Duration::from_secs(5)).unwrap());
        assert!(wait_child(&handle, Duration::from_secs(5)).unwrap());
    }
    #[test]
    fn r03_destroyed_window_does_not_turn_graceful_close_into_failure() {
        assert!(post_close_window(ptr::null_mut(), std::process::id()).is_ok());
    }
    #[test]
    fn run_captured_bounds_output_without_deadlock() {
        let exe = std::env::current_exe().unwrap();
        let directory = exe.parent().unwrap();
        let full = run_captured(
            &exe,
            &["--list".into()],
            directory,
            &[("AG_CAPTURE_TEST", "1")],
            Duration::from_secs(5),
            1024 * 1024,
            64 * 1024,
        )
        .unwrap();
        assert_eq!(full.exit_code, Some(0));
        assert!(!full.stdout.is_empty());
        assert!(!full.stdout_truncated);

        let bounded = run_captured(
            &exe,
            &["--list".into()],
            directory,
            &[],
            Duration::from_secs(5),
            16,
            64 * 1024,
        )
        .unwrap();
        assert_eq!(bounded.exit_code, Some(0));
        assert_eq!(bounded.stdout.len(), 16);
        assert!(bounded.stdout_truncated);
    }
    #[test]
    fn processes_matching_filters_before_heavy_query() {
        let self_pid = std::process::id();
        let self_exe = std::env::current_exe().unwrap();
        let matched = processes_matching(|pid, exe| pid == self_pid && same_path(exe, &self_exe))
            .expect("filtered snapshot");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].pid, self_pid);
        assert!(same_path(&matched[0].exe, &self_exe));
        assert!(matched[0].creation_ticks > DOTNET_EPOCH);

        let excluded = processes_matching(|_, _| false).expect("empty filtered snapshot");
        assert!(excluded.is_empty());
    }
}
