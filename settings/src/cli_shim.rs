//! Safe, transparent Windows console shim library for `ag-cli.exe`.
//! Enforces fail-closed loopback proxy routing and shared portable home isolation
//! without reading, copying, or printing any OAuth token files.

use crate::{ConfigError, Result, Settings, owned_path};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const CLI_OAUTH_TOKEN_REL: &str = ".gemini/antigravity-cli/antigravity-oauth-token-unified";
pub const CLI_OAUTH_TOKEN_LEGACY_REL: &str = ".gemini/antigravity-oauth-token-unified";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShimArgs {
    pub help: bool,
    pub check: bool,
    pub no_server: bool,
    pub auto_start_proxy: bool,
    pub allow_browser: bool,
    pub root_override: Option<PathBuf>,
    pub home_override: Option<PathBuf>,
    pub forward_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAuthAction {
    RunDirect,
    PreLoginThenRun { login_args: Vec<String> },
}

pub fn ignore_console_ctrl_signals() -> bool {
    #[cfg(windows)]
    {
        crate::win32::ignore_console_ctrl_signals()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn shim_usage() -> &'static str {
    "Usage: ag-cli.exe [--ag-help] [--ag-root <dir>] [--ag-home <dir>] [--ag-no-server] [--ag-auto-start-proxy] [--ag-allow-browser] [--ag-check] [--] [agy args...]\n\
     Wrapper flags are parsed only before '--' or the first non-'--ag-*' argument.\n\
     All remaining arguments are forwarded verbatim to runtime/cli/agy.exe."
}

pub fn parse_shim_args<I: IntoIterator<Item = String>>(
    args: I,
) -> std::result::Result<ShimArgs, String> {
    let mut parsed = ShimArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            parsed.forward_args.extend(iter);
            break;
        }
        if !arg.starts_with("--ag-") {
            parsed.forward_args.push(arg);
            parsed.forward_args.extend(iter);
            break;
        }
        match arg.as_str() {
            "--ag-help" => parsed.help = true,
            "--ag-check" => parsed.check = true,
            "--ag-no-server" => parsed.no_server = true,
            "--ag-auto-start-proxy" => parsed.auto_start_proxy = true,
            "--ag-allow-browser" => parsed.allow_browser = true,
            "--ag-root" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "缺少 --ag-root 参数值。".to_string())?;
                if value.trim().is_empty() {
                    return Err("--ag-root 不能为空。".into());
                }
                parsed.root_override = Some(PathBuf::from(value));
            }
            "--ag-home" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "缺少 --ag-home 参数值。".to_string())?;
                if value.trim().is_empty() {
                    return Err("--ag-home 不能为空。".into());
                }
                parsed.home_override = Some(PathBuf::from(value));
            }
            other => {
                if let Some(value) = other.strip_prefix("--ag-root=") {
                    if value.trim().is_empty() {
                        return Err("--ag-root 不能为空。".into());
                    }
                    parsed.root_override = Some(PathBuf::from(value));
                } else if let Some(value) = other.strip_prefix("--ag-home=") {
                    if value.trim().is_empty() {
                        return Err("--ag-home 不能为空。".into());
                    }
                    parsed.home_override = Some(PathBuf::from(value));
                } else {
                    return Err(format!(
                        "不支持的包装器参数：{other}（使用 -- 透传给 agy.exe）。"
                    ));
                }
            }
        }
    }
    Ok(parsed)
}

fn looks_like_launcher_root(dir: &Path) -> bool {
    dir.join("config.toml").is_file() || dir.join("runtime").is_dir()
}

pub fn resolve_launcher_root(
    root_override: Option<&Path>,
    exe_path: Option<&Path>,
) -> Result<PathBuf> {
    if let Some(explicit) = root_override {
        return crate::absolute(explicit, ".");
    }
    if let Some(env_root) = std::env::var_os("AG_LAUNCHER_ROOT").filter(|v| !v.is_empty()) {
        return crate::absolute(Path::new(&env_root), ".");
    }
    let exe_dir = exe_path
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        })
        .ok_or_else(|| ConfigError::new("PROJECT_ROOT", "root", "无法定位启动器根目录。"))?;
    if looks_like_launcher_root(&exe_dir) {
        return crate::absolute(&exe_dir, ".");
    }
    if let Some(parent) = exe_dir.parent() {
        let name = exe_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if (name.eq_ignore_ascii_case("bin") || name.eq_ignore_ascii_case("cli"))
            && looks_like_launcher_root(parent)
        {
            return crate::absolute(parent, ".");
        }
        if let Some(grand) = parent.parent()
            && name.eq_ignore_ascii_case("bin")
            && parent
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("runtime"))
            && looks_like_launcher_root(grand)
        {
            return crate::absolute(grand, ".");
        }
    }
    crate::absolute(&exe_dir, ".")
}

/// Checks metadata ONLY (`is_file() && len() > 0`) of the portable CLI unified OAuth token file:
/// primary `<portable_home>/.gemini/antigravity-cli/antigravity-oauth-token-unified` (written by agy CLI),
/// with fallback `<portable_home>/.gemini/antigravity-oauth-token-unified`.
/// Rejects symlinks/reparse points on every traversed segment and NEVER opens or reads token bytes.
pub fn portable_cli_token_file_present(portable_home: &Path) -> bool {
    let gemini = portable_home.join(".gemini");
    if is_reparse_or_symlink(portable_home) || is_reparse_or_symlink(&gemini) {
        return false;
    }
    let cli_dir = gemini.join("antigravity-cli");
    let primary = cli_dir.join("antigravity-oauth-token-unified");
    if !is_reparse_or_symlink(&cli_dir)
        && !is_reparse_or_symlink(&primary)
        && fs::symlink_metadata(&primary).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    {
        return true;
    }
    let legacy = gemini.join("antigravity-oauth-token-unified");
    !is_reparse_or_symlink(&legacy)
        && fs::symlink_metadata(&legacy).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn is_reparse_or_symlink(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if (meta.file_attributes() & 0x0400) != 0 {
            return true;
        }
    }
    false
}

fn lexical_absolute_home(explicit: &Path) -> Result<PathBuf> {
    let raw = explicit.to_string_lossy();
    if raw.trim().is_empty() {
        return Err(ConfigError::new(
            "PATH_INVALID",
            "portable.home_dir",
            "指定的 --ag-home 路径不能为空。",
        ));
    }
    if raw.chars().any(char::is_control) {
        return Err(ConfigError::new(
            "PATH_INVALID",
            "portable.home_dir",
            "指定的 --ag-home 路径包含不允许的控制字符。",
        ));
    }
    let abs = std::path::absolute(explicit).map_err(|_| {
        ConfigError::new(
            "PATH_INVALID",
            "portable.home_dir",
            "无法解析指定的 --ag-home 绝对路径。",
        )
    })?;
    let mut normalized = PathBuf::new();
    for part in abs.components() {
        match part {
            std::path::Component::ParentDir => {
                if !normalized.pop() {
                    return Err(ConfigError::new(
                        "PATH_INVALID",
                        "portable.home_dir",
                        "指定的 --ag-home 路径越过根目录。",
                    ));
                }
            }
            std::path::Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

fn resolve_explicit_home(explicit: &Path) -> Result<PathBuf> {
    let lexical = lexical_absolute_home(explicit)?;
    reject_reparse_ancestors(&lexical)?;
    let canonical = crate::absolute(&lexical, ".")?;
    reject_reparse_ancestors(&canonical)?;
    Ok(canonical)
}

fn reject_reparse_ancestors(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        if is_reparse_or_symlink(ancestor) {
            return Err(ConfigError::new(
                "PATH_REPARSE",
                "portable.home_dir",
                "便携目录或其父目录不能经过符号链接或目录联接。",
            ));
        }
    }
    Ok(())
}

fn resolve_cli_exe(root_abs: &Path, settings: &Settings) -> Result<Option<PathBuf>> {
    let configured = owned_path(root_abs, &settings.paths.cli)?;
    crate::profile::reject_reparse(root_abs, &configured)?;
    if configured.is_file() {
        return Ok(Some(configured));
    }
    let default_cli = owned_path(root_abs, "runtime/cli/agy.exe")?;
    let legacy_cli = owned_path(root_abs, "cli/agy.exe")?;
    #[cfg(windows)]
    let is_default = crate::win32::same_path(&configured, &default_cli);
    #[cfg(not(windows))]
    let is_default = configured == default_cli;
    if is_default
        && crate::profile::reject_reparse(root_abs, &legacy_cli).is_ok()
        && legacy_cli.is_file()
    {
        Ok(Some(legacy_cli))
    } else {
        Ok(None)
    }
}

fn ensure_portable_dir_tree(root: Option<&Path>, home: &Path) -> Result<()> {
    for rel in [
        PathBuf::new(),
        PathBuf::from("AppData/Roaming/Antigravity"),
        PathBuf::from("AppData/Local"),
        PathBuf::from(".gemini/antigravity"),
        PathBuf::from(".agy-desktop-host"),
    ] {
        let dir = if rel.as_os_str().is_empty() {
            home.to_path_buf()
        } else {
            home.join(rel)
        };
        if let Some(project_root) = root {
            crate::profile::reject_reparse(project_root, &dir)?;
        } else {
            reject_reparse_ancestors(&dir)?;
        }
        fs::create_dir_all(&dir).map_err(|_| {
            ConfigError::new(
                "FILE_WRITE",
                "portable.home_dir",
                "无法创建便携式用户数据目录。",
            )
        })?;
        if let Some(project_root) = root {
            crate::profile::reject_reparse(project_root, &dir)?;
        } else {
            reject_reparse_ancestors(&dir)?;
        }
    }
    Ok(())
}

pub fn build_portable_env_vars(home: &Path, settings: &Settings) -> Vec<(String, String)> {
    let home_str = home.to_string_lossy().into_owned();
    let appdata = home
        .join("AppData")
        .join("Roaming")
        .to_string_lossy()
        .into_owned();
    let localappdata = home
        .join("AppData")
        .join("Local")
        .to_string_lossy()
        .into_owned();
    let desktop_host_dir = home
        .join(".agy-desktop-host")
        .to_string_lossy()
        .into_owned();
    let mut vars = vec![
        ("USERPROFILE".into(), home_str.clone()),
        ("HOME".into(), home_str),
        ("APPDATA".into(), appdata),
        ("LOCALAPPDATA".into(), localappdata),
        ("AGY_DESKTOP_HOST_DIR".into(), desktop_host_dir),
    ];
    if settings.portable.force_file_token_storage {
        vars.push(("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "true".into()));
    }
    let host_profile = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    if settings.portable.preserve_dev_toolchains {
        if let Some(cargo) = std::env::var_os("CARGO_HOME").filter(|v| !v.is_empty()) {
            vars.push(("CARGO_HOME".into(), cargo.to_string_lossy().into_owned()));
        } else if let Some(ref hp) = host_profile {
            vars.push((
                "CARGO_HOME".into(),
                hp.join(".cargo").to_string_lossy().into_owned(),
            ));
        }
        if let Some(rustup) = std::env::var_os("RUSTUP_HOME").filter(|v| !v.is_empty()) {
            vars.push(("RUSTUP_HOME".into(), rustup.to_string_lossy().into_owned()));
        } else if let Some(ref hp) = host_profile {
            vars.push((
                "RUSTUP_HOME".into(),
                hp.join(".rustup").to_string_lossy().into_owned(),
            ));
        }
    }
    if settings.portable.inherit_git_config {
        if let Some(cfg) = std::env::var_os("GIT_CONFIG_GLOBAL").filter(|v| !v.is_empty()) {
            vars.push((
                "GIT_CONFIG_GLOBAL".into(),
                cfg.to_string_lossy().into_owned(),
            ));
        } else if let Some(ref hp) = host_profile {
            vars.push((
                "GIT_CONFIG_GLOBAL".into(),
                hp.join(".gitconfig").to_string_lossy().into_owned(),
            ));
        }
    }
    vars
}

pub fn build_proxy_env_vars(app_port: u16) -> Vec<(String, String)> {
    let proxy = format!("socks5://127.0.0.1:{app_port}");
    vec![
        ("HTTP_PROXY".into(), proxy.clone()),
        ("HTTPS_PROXY".into(), proxy.clone()),
        ("ALL_PROXY".into(), proxy.clone()),
        ("http_proxy".into(), proxy.clone()),
        ("https_proxy".into(), proxy.clone()),
        ("all_proxy".into(), proxy),
        ("NO_PROXY".into(), String::new()),
        ("no_proxy".into(), String::new()),
        ("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into()),
    ]
}

#[derive(Debug, Clone)]
pub struct PreparedCliLaunch {
    pub root: PathBuf,
    pub cli_exe: PathBuf,
    pub app_port: u16,
    pub proxy_url: String,
    pub portable_home: Option<PathBuf>,
    pub env_vars: Vec<(String, String)>,
    pub child_args: Vec<String>,
    pub cli_force_auth_code: bool,
    pub cli_token_file_present: bool,
    pub auth_action: CliAuthAction,
}

fn flag_takes_value(flag: &str) -> bool {
    matches!(
        flag,
        "--add-dir"
            | "--agent"
            | "--conversation"
            | "--effort"
            | "--hub-port"
            | "--input-format"
            | "--json-schema"
            | "--log-file"
            | "--mode"
            | "--model"
            | "--output-format"
            | "-p"
            | "--print"
            | "--print-timeout"
            | "--project"
            | "--prompt"
            | "-i"
            | "--prompt-interactive"
            | "-r"
            | "--resume"
            | "--remote-agent"
            | "--settings"
    )
}

fn find_first_subcommand(args: &[String]) -> Option<(usize, &str)> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return None;
        }
        if a.starts_with('-') {
            if !a.contains('=') && flag_takes_value(a) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        return Some((i, a));
    }
    None
}

fn has_help_or_version_flag(args: &[String]) -> bool {
    for a in args {
        if a == "--" {
            break;
        }
        if matches!(a.as_str(), "-h" | "--help" | "-V" | "--version") {
            return true;
        }
    }
    false
}

fn is_non_interactive_cli_invocation(args: &[String], subcmd: Option<&str>) -> bool {
    if matches!(subcmd, Some("usage" | "acp")) {
        return true;
    }
    for a in args {
        if a == "--" {
            break;
        }
        let s = a.as_str();
        if matches!(
            s,
            "-p" | "--print" | "--prompt" | "--output-format" | "--input-format" | "--json-schema"
        ) || s.starts_with("--print=")
            || s.starts_with("--prompt=")
            || s.starts_with("--output-format=")
            || s.starts_with("--input-format=")
        {
            return true;
        }
    }
    false
}

/// Applies the `portable.cli_force_auth_code` guard to `child_args`:
/// - On `login` (excluding `--status` / `--help` / `-h`): injects `--no-browser` when enabled.
/// - On interactive portable launch while unauthenticated: returns `PreLoginThenRun` with
///   `["--no-server", "login", "--no-browser"]` so the user finishes auth-code login first
///   instead of triggering a host default browser OAuth popup.
pub fn apply_auth_code_guard(
    child_args: &mut Vec<String>,
    force_auth_code: bool,
    allow_browser: bool,
    portable_file_token_mode: bool,
    cli_token_file_present: bool,
    stdin_is_tty: bool,
) -> CliAuthAction {
    if !force_auth_code || allow_browser {
        return CliAuthAction::RunDirect;
    }
    if has_help_or_version_flag(child_args) {
        return CliAuthAction::RunDirect;
    }
    let subcmd = find_first_subcommand(child_args);
    if let Some((idx, "login")) = subcmd {
        let tail = &child_args[idx + 1..];
        let skip_inject = tail
            .iter()
            .any(|a| matches!(a.as_str(), "--status" | "--no-browser" | "-h" | "--help"));
        if !skip_inject {
            child_args.insert(idx + 1, "--no-browser".into());
        }
        return CliAuthAction::RunDirect;
    }
    if matches!(
        subcmd.map(|(_, s)| s),
        Some("help" | "logout" | "changelog" | "update" | "install")
    ) {
        return CliAuthAction::RunDirect;
    }
    if portable_file_token_mode
        && !cli_token_file_present
        && stdin_is_tty
        && !is_non_interactive_cli_invocation(child_args, subcmd.map(|(_, s)| s))
    {
        return CliAuthAction::PreLoginThenRun {
            login_args: vec!["--no-server".into(), "login".into(), "--no-browser".into()],
        };
    }
    CliAuthAction::RunDirect
}

fn is_proxy_ready(root: &Path, app_port: u16) -> bool {
    let status = crate::control::execute_action(root, "Status", json!({}));
    if let Some(st) = status.status.as_ref() {
        let running = st["proxy_running"].as_bool().unwrap_or(false);
        let listeners_ready = st["listeners_ready"].as_bool().unwrap_or(false);
        if running && listeners_ready {
            return true;
        }
        if running {
            #[cfg(windows)]
            {
                if let Ok(rows) = crate::win32::listeners()
                    && let Some(core_pid) =
                        st["proxy_pid"].as_u64().and_then(|n| u32::try_from(n).ok())
                    && rows.iter().any(|r| {
                        r.pid == core_pid
                            && r.port == app_port
                            && (r.address == std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                                || r.address == std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST))
                    })
                {
                    return true;
                }
            }
        }
    }
    let _ = app_port;
    false
}

pub fn prepare_cli_launch(
    root: &Path,
    home_override: Option<&Path>,
    no_server: bool,
    auto_start_proxy: bool,
    forward_args: &[String],
) -> Result<PreparedCliLaunch> {
    prepare_cli_launch_with_options(
        root,
        home_override,
        no_server,
        auto_start_proxy,
        false,
        false,
        forward_args,
    )
}

pub fn prepare_cli_launch_with_options(
    root: &Path,
    home_override: Option<&Path>,
    no_server: bool,
    auto_start_proxy: bool,
    allow_browser: bool,
    stdin_is_tty: bool,
    forward_args: &[String],
) -> Result<PreparedCliLaunch> {
    let root_abs = crate::absolute(root, ".")?;
    let loaded = crate::runtime_settings(&root_abs)?;
    let mut settings = loaded.settings;
    // Allow cli_force_auth_code changes in config.toml to take effect immediately
    // without requiring a proxy core restart.
    if let Ok(req) = crate::load(&root_abs) {
        settings.portable.cli_force_auth_code = req.settings.portable.cli_force_auth_code;
    }

    let cli_exe = resolve_cli_exe(&root_abs, &settings)?.ok_or_else(|| {
        ConfigError::new(
            "QUOTA_CLI_MISSING",
            "paths.cli",
            "未找到项目内命令行工具 runtime/cli/agy.exe。",
        )
    })?;

    let explicit_home_abs = if let Some(explicit_home) = home_override {
        Some(resolve_explicit_home(explicit_home)?)
    } else {
        None
    };

    let app_port = settings.proxy.app_port;
    if !is_proxy_ready(&root_abs, app_port) {
        if auto_start_proxy {
            let started = crate::control::execute_action(&root_abs, "StartProxy", json!({}));
            if !started.ok {
                return Err(started.error.unwrap_or_else(|| {
                    ConfigError::new(
                        "PROXY_REQUIRED",
                        "proxy",
                        "自动启动专用代理核心失败，已拒绝直连启动 agy.exe。",
                    )
                }));
            }
        }
        if !is_proxy_ready(&root_abs, app_port) {
            return Err(ConfigError::new(
                "PROXY_REQUIRED",
                "proxy",
                "专用代理核心未运行或监听未就绪，已拒绝直连启动 agy.exe（请先启动核心或传入 --ag-auto-start-proxy）。",
            ));
        }
    }

    let mut env_vars = build_proxy_env_vars(app_port);
    let portable_home = if let Some(home_abs) = explicit_home_abs {
        ensure_portable_dir_tree(None, &home_abs)?;
        env_vars.extend(build_portable_env_vars(&home_abs, &settings));
        Some(home_abs)
    } else if settings.portable.enabled {
        let home_abs = owned_path(&root_abs, &settings.portable.home_dir)?;
        ensure_portable_dir_tree(Some(&root_abs), &home_abs)?;
        env_vars.extend(build_portable_env_vars(&home_abs, &settings));
        Some(home_abs)
    } else {
        None
    };

    let mut child_args = Vec::with_capacity(forward_args.len() + usize::from(no_server) + 1);
    if no_server && !forward_args.iter().any(|a| a == "--no-server") {
        child_args.push("--no-server".into());
    }
    child_args.extend(forward_args.iter().cloned());

    let portable_file_token_mode =
        portable_home.is_some() && settings.portable.force_file_token_storage;
    let cli_token_file_present = portable_home.as_deref().is_some_and(|h| {
        settings.portable.force_file_token_storage && portable_cli_token_file_present(h)
    });
    let auth_action = apply_auth_code_guard(
        &mut child_args,
        settings.portable.cli_force_auth_code,
        allow_browser,
        portable_file_token_mode,
        cli_token_file_present,
        stdin_is_tty,
    );

    Ok(PreparedCliLaunch {
        root: root_abs,
        cli_exe,
        app_port,
        proxy_url: format!("socks5://127.0.0.1:{app_port}"),
        portable_home,
        env_vars,
        child_args,
        cli_force_auth_code: settings.portable.cli_force_auth_code,
        cli_token_file_present,
        auth_action,
    })
}

pub fn check_cli_environment(root: &Path, home_override: Option<&Path>) -> Value {
    let root_abs = match crate::absolute(root, ".") {
        Ok(p) => p,
        Err(err) => {
            return json!({
                "ok": false,
                "root": root.to_string_lossy(),
                "settings_valid": false,
                "cli_present": false,
                "proxy_running": false,
                "error_code": err.code,
                "error_message": err.message,
            });
        }
    };
    let loaded = match crate::runtime_settings(&root_abs) {
        Ok(v) => v,
        Err(err) => {
            return json!({
                "ok": false,
                "root": root_abs.to_string_lossy(),
                "settings_valid": false,
                "cli_present": false,
                "proxy_running": false,
                "error_code": err.code,
                "error_message": err.message,
            });
        }
    };
    let mut settings = loaded.settings;
    if let Ok(req) = crate::load(&root_abs) {
        settings.portable.cli_force_auth_code = req.settings.portable.cli_force_auth_code;
    }
    let resolved_cli = resolve_cli_exe(&root_abs, &settings).ok().flatten();
    let cli_present = resolved_cli.is_some();
    let cli_path = resolved_cli.or_else(|| owned_path(&root_abs, &settings.paths.cli).ok());
    let app_port = settings.proxy.app_port;
    let proxy_running = is_proxy_ready(&root_abs, app_port);

    let (portable_home, home_error) = if let Some(explicit) = home_override {
        match resolve_explicit_home(explicit) {
            Ok(p) => (Some(p), None),
            Err(err) if err.code == "PATH_REPARSE" => (
                None,
                Some((
                    "PATH_REPARSE",
                    "指定的 --ag-home 或其父目录不能是符号链接或重解析点。".to_string(),
                )),
            ),
            Err(err) => (
                None,
                Some((
                    "PATH_INVALID",
                    if err.message.trim().is_empty() {
                        "指定的 --ag-home 路径无效。".to_string()
                    } else {
                        err.message
                    },
                )),
            ),
        }
    } else if settings.portable.enabled {
        (
            owned_path(&root_abs, &settings.portable.home_dir).ok(),
            None,
        )
    } else {
        (None, None)
    };

    let cli_token_file_present = portable_home.as_deref().is_some_and(|h| {
        settings.portable.force_file_token_storage && portable_cli_token_file_present(h)
    });

    let (ok, error_code, error_message) = if let Some((code, msg)) = home_error {
        (false, Some(code), Some(msg))
    } else if !cli_present {
        (
            false,
            Some("QUOTA_CLI_MISSING"),
            Some("未找到 runtime/cli/agy.exe。".to_string()),
        )
    } else if !proxy_running {
        (
            false,
            Some("PROXY_REQUIRED"),
            Some("专用代理核心未运行。".to_string()),
        )
    } else {
        (true, None, None)
    };

    json!({
        "ok": ok,
        "root": root_abs.to_string_lossy(),
        "settings_valid": true,
        "cli_path": cli_path.map(|p| p.to_string_lossy().into_owned()),
        "cli_present": cli_present,
        "proxy_running": proxy_running,
        "app_port": app_port,
        "portable_enabled": portable_home.is_some(),
        "portable_home_dir": portable_home.map(|p| p.to_string_lossy().into_owned()),
        "force_file_token_storage": settings.portable.force_file_token_storage,
        "cli_force_auth_code": settings.portable.cli_force_auth_code,
        "cli_token_file_present": cli_token_file_present,
        "app_module_enabled": settings.modules.app,
        "error_code": error_code,
        "error_message": error_message,
    })
}
