//! Workspace single-instance lock, on-demand UAC self-elevation, and Explorer file reveal.
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

pub type ElevationHandler = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;
pub type ExplorerHandler = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;
pub type UrlOpenHandler = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Holds the workspace `panel.lock` file handle across the full panel lifetime,
/// and supports explicit release/re-acquire around on-demand UAC self-elevation.
pub struct InstanceLock {
    root: PathBuf,
    guard: Mutex<Option<File>>,
}

impl InstanceLock {
    pub fn acquire(root: PathBuf) -> Result<Arc<Self>, String> {
        let file = open_and_lock(&root)?;
        Ok(Arc::new(Self {
            root,
            guard: Mutex::new(Some(file)),
        }))
    }

    pub fn release(&self) {
        if let Ok(mut slot) = self.guard.lock() {
            slot.take();
        }
    }

    pub fn reacquire(&self) -> Result<(), String> {
        let mut slot = self
            .guard
            .lock()
            .map_err(|_| "实例锁状态异常，请重启控制面板。".to_string())?;
        if slot.is_some() {
            return Ok(());
        }
        let file = open_and_lock(&self.root)?;
        *slot = Some(file);
        Ok(())
    }

    pub fn is_held(&self) -> bool {
        self.guard.lock().is_ok_and(|slot| slot.is_some())
    }
}

/// Resolves the project state directory from `config.toml` (`[paths].state`),
/// falling back to the runtime snapshot and then `data/state`.
pub fn resolve_state_dir(root: &Path) -> PathBuf {
    if let Ok(loaded) = ag_settings::load(root)
        && let Ok(dir) = ag_settings::owned_path(root, &loaded.settings.paths.state)
    {
        return dir;
    }
    if let Ok(runtime) = ag_settings::runtime_settings(root)
        && let Ok(dir) = ag_settings::owned_path(root, &runtime.settings.paths.state)
    {
        return dir;
    }
    root.join("data").join("state")
}

fn open_and_lock(root: &Path) -> Result<File, String> {
    let directory = resolve_state_dir(root);
    fs::create_dir_all(&directory).map_err(|_| "无法访问项目运行目录。".to_string())?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("panel.lock"))
        .map_err(|_| "无法创建面板实例锁。".to_string())?;
    file.try_lock()
        .map_err(|_| "该工作空间的控制台已打开，请使用已有窗口。".to_string())?;
    Ok(file)
}

pub fn default_elevation_handler() -> ElevationHandler {
    Arc::new(relaunch_elevated)
}

pub fn default_explorer_handler() -> ExplorerHandler {
    Arc::new(reveal_in_explorer)
}

pub fn default_url_open_handler() -> UrlOpenHandler {
    Arc::new(open_external_https_url)
}

pub(crate) fn system_explorer_path() -> PathBuf {
    let system = std::env::var_os("SystemRoot")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    system.join("explorer.exe")
}

pub fn reveal_in_explorer(abs_path: &Path) -> Result<(), String> {
    if !abs_path.exists() {
        return Err("目标配置文件不存在，无法在资源管理器中定位。".to_string());
    }
    #[cfg(windows)]
    {
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(abs_path.as_os_str());
        Command::new(system_explorer_path())
            .arg(arg)
            .spawn()
            .map_err(|_| "无法启动资源管理器定位该文件。".to_string())?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = abs_path;
        Err("仅原生 Windows 环境支持在资源管理器中显示。".to_string())
    }
}

/// Quotes a single command-line argument according to Windows `CommandLineToArgvW`
/// rules, doubling backslashes that precede `"` or the closing quote.
pub(crate) fn quote_windows_arg(value: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0usize;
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

pub(crate) fn format_root_params(root: &Path) -> String {
    format!("--root {}", quote_windows_arg(&root.to_string_lossy()))
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win32_uac {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path};

    const SW_SHOWNORMAL: i32 = 1;

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    fn wide_null(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn relaunch_elevated(root: &Path) -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|_| "无法定位当前控制台程序路径，请手动右键以管理员身份运行。".to_string())?;
        let verb = wide_null(OsStr::new("runas"));
        let file = wide_null(exe.as_os_str());
        let params_text = super::format_root_params(root);
        let params = wide_null(OsStr::new(&params_text));
        let dir = wide_null(root.as_os_str());
        // SAFETY: All pointers are NUL-terminated UTF-16 buffers kept alive across ShellExecuteW.
        let result = unsafe {
            ShellExecuteW(
                0,
                verb.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                dir.as_ptr(),
                SW_SHOWNORMAL,
            )
        };
        if result > 32 {
            Ok(())
        } else {
            Err("未能拉起管理员实例（您可能取消了 UAC 授权或系统拒绝提权）。".to_string())
        }
    }

    pub fn open_https_url(url: &str) -> Result<(), String> {
        let verb = wide_null(OsStr::new("open"));
        let target = wide_null(OsStr::new(url));
        // SAFETY: Both pointers are NUL-terminated UTF-16 buffers kept alive across ShellExecuteW.
        let result = unsafe {
            ShellExecuteW(
                0,
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result > 32 {
            Ok(())
        } else {
            Err("无法调用系统默认浏览器打开该链接。".to_string())
        }
    }
}

#[cfg(windows)]
pub fn relaunch_elevated(root: &Path) -> Result<(), String> {
    win32_uac::relaunch_elevated(root)
}

#[cfg(not(windows))]
pub fn relaunch_elevated(_root: &Path) -> Result<(), String> {
    Err("仅原生 Windows 环境支持按需管理员提权。".to_string())
}

pub fn has_dot_dot_path_segment(after_scheme: &str) -> bool {
    let Some(path_start) = after_scheme.find('/') else {
        return false;
    };
    let rest = &after_scheme[path_start..];
    let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
    let path_only = &rest[..path_end];
    if path_only.to_ascii_lowercase().contains("%2f") {
        return true;
    }
    path_only.split('/').any(|seg| {
        seg == ".."
            || seg.eq_ignore_ascii_case("%2e%2e")
            || seg.eq_ignore_ascii_case("%2e.")
            || seg.eq_ignore_ascii_case(".%2e")
    })
}

fn parse_https_host_and_port(authority: &str) -> Option<&str> {
    if authority.is_empty() {
        return None;
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let close_idx = after_open.find(']')?;
        let ipv6_host = &after_open[..close_idx];
        if ipv6_host.is_empty()
            || !ipv6_host
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        let remainder = &after_open[close_idx + 1..];
        if !remainder.is_empty() {
            let port_str = remainder.strip_prefix(':')?;
            if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let port: u16 = port_str.parse().ok()?;
            if port == 0 {
                return None;
            }
        }
        Some(ipv6_host)
    } else {
        if authority.contains('[') || authority.contains(']') {
            return None;
        }
        match authority.split_once(':') {
            Some((host, port_str)) => {
                if host.is_empty()
                    || port_str.is_empty()
                    || !port_str.bytes().all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                let port: u16 = port_str.parse().ok()?;
                if port == 0 {
                    return None;
                }
                Some(host)
            }
            None => Some(authority),
        }
    }
}

pub fn validate_external_https_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.len() > 1024
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        || trimmed.contains('@')
        || trimmed.contains('\\')
    {
        return Err("仅允许打开无凭据的合法 HTTPS 链接。".to_string());
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err("仅允许打开无凭据的合法 HTTPS 链接。".to_string());
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host = parse_https_host_and_port(authority)
        .ok_or_else(|| "仅允许打开无凭据的合法 HTTPS 链接。".to_string())?;
    if host.is_empty() || has_dot_dot_path_segment(rest) {
        return Err("仅允许打开无凭据的合法 HTTPS 链接。".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn open_external_https_url(url: &str) -> Result<(), String> {
    let trimmed = validate_external_https_url(url)?;
    #[cfg(windows)]
    {
        win32_uac::open_https_url(&trimmed)
    }
    #[cfg(not(windows))]
    {
        let _ = trimmed;
        Err("仅原生 Windows 环境支持打开外部链接。".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_lock_supports_exclusive_hold_release_and_reacquire() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lock = InstanceLock::acquire(dir.path().to_path_buf()).expect("acquire lock");
        assert!(lock.is_held());
        assert!(
            InstanceLock::acquire(dir.path().to_path_buf()).is_err(),
            "second instance must be rejected while lock is held"
        );

        // Releasing for self-elevation unlocks panel.lock immediately.
        lock.release();
        assert!(!lock.is_held());
        {
            let second = InstanceLock::acquire(dir.path().to_path_buf())
                .expect("elevated child can acquire released lock");
            assert!(second.is_held());
        }

        // If UAC fails or is cancelled, re-acquiring restores mutual exclusion.
        lock.reacquire().expect("reacquire lock after UAC cancel");
        assert!(lock.is_held());
        assert!(InstanceLock::acquire(dir.path().to_path_buf()).is_err());
    }

    #[test]
    fn quote_windows_arg_handles_trailing_backslashes_spaces_and_quotes() {
        assert_eq!(
            format_root_params(Path::new(r"C:\Tools\antigravity-launcher")),
            r#"--root "C:\Tools\antigravity-launcher""#
        );
        // Trailing backslash before closing quote must be doubled per CommandLineToArgvW.
        assert_eq!(
            format_root_params(Path::new(r"C:\Tools\antigravity-launcher\")),
            r#"--root "C:\Tools\antigravity-launcher\\""#
        );
        assert_eq!(format_root_params(Path::new(r"C:\")), r#"--root "C:\\""#);
        assert_eq!(
            format_root_params(Path::new(r"D:\my app\dir\\")),
            r#"--root "D:\my app\dir\\\\""#
        );
        // Backslashes immediately before an embedded quote are doubled + 1 escape backslash.
        assert_eq!(quote_windows_arg(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn resolve_state_dir_uses_data_state_default_and_honors_config_override() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        assert_eq!(resolve_state_dir(root), root.join("data").join("state"));

        // Acquiring lock without config.toml creates panel.lock under data/state.
        let lock = InstanceLock::acquire(root.to_path_buf()).expect("acquire default lock");
        assert!(root.join("data/state/panel.lock").is_file());
        drop(lock);

        // With config.toml overriding [paths].state, resolve_state_dir follows it.
        fs::write(
            root.join("config.toml"),
            "schema_version = 1\n[paths]\nstate = \"data/custom-state\"\n",
        )
        .expect("write config.toml");
        let custom = resolve_state_dir(root);
        let custom_norm = custom.to_string_lossy().replace('\\', "/").to_lowercase();
        assert!(
            custom_norm.ends_with("/data/custom-state"),
            "expected data/custom-state, got {custom_norm}"
        );
    }

    #[test]
    fn open_external_https_url_rejects_non_https_and_credentials() {
        assert!(open_external_https_url("http://example.com").is_err());
        assert!(open_external_https_url("https://user:pass@github.com/a/b").is_err());
        assert!(open_external_https_url("https://github.com/a b").is_err());
        assert!(validate_external_https_url("https://").is_err());
        assert!(validate_external_https_url("https:///path").is_err());
        assert!(validate_external_https_url("https://:443/path").is_err());
        assert!(validate_external_https_url(r"https://github.com\evil").is_err());
        assert!(validate_external_https_url("https://github.com/a/../b").is_err());
        assert!(validate_external_https_url("https://github.com/a/%2e%2e/b").is_err());
        assert!(validate_external_https_url("https://github.com/a%2fb").is_err());
        assert!(validate_external_https_url("https://github.com/a%2Fb").is_err());
        assert!(validate_external_https_url("https://github.com/a/%2e%2e%2fb").is_err());
        assert!(validate_external_https_url("https://example.com:443:8080/a").is_err());
        assert!(validate_external_https_url("https://::1/a").is_err());
        assert!(validate_external_https_url("https://example.com:/a").is_err());
        assert!(validate_external_https_url("https://example.com:abc/a").is_err());
        assert!(validate_external_https_url("https://[::1/a").is_err());
        assert!(validate_external_https_url("https://[::1]:0/a").is_err());
        assert!(validate_external_https_url("https://example.com:+443/a").is_err());
        assert!(validate_external_https_url("https://[::1]:+8443/a").is_err());
        assert_eq!(
            validate_external_https_url("https://[::1]:8443/a").unwrap(),
            "https://[::1]:8443/a"
        );
        assert_eq!(
            validate_external_https_url("https://github.com/a?q=x%2Fy").unwrap(),
            "https://github.com/a?q=x%2Fy"
        );
        assert_eq!(
            validate_external_https_url("https://github.com/grshlogan/antigravity-grsh-launcher")
                .unwrap(),
            "https://github.com/grshlogan/antigravity-grsh-launcher"
        );
    }

    #[test]
    fn system_explorer_path_resolves_absolute_system_root_binary() {
        let explorer = system_explorer_path();
        assert_eq!(
            explorer.file_name().and_then(|n| n.to_str()),
            Some("explorer.exe")
        );
        #[cfg(windows)]
        {
            assert!(
                explorer.is_absolute(),
                "explorer path must be absolute to avoid CWD lookup when elevated: {}",
                explorer.display()
            );
            let expected_root = std::env::var_os("SystemRoot")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
            assert_eq!(explorer, expected_root.join("explorer.exe"));
        }
    }
}
