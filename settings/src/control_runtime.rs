use super::io;
use crate::win32::{self, Listener, Process};
use crate::{
    ConfigError, Profile, ResolvedSettings, Result, RouteBinding, Settings, absolute,
    checked_route, load, owned_path, runtime_settings,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    fs,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Core,
    Firefox,
    App,
    Langpack,
}
impl Kind {
    fn stem(self) -> &'static str {
        match self {
            Self::Core => "mihomo",
            Self::Firefox => "firefox",
            Self::App => "antigravity",
            Self::Langpack => "langpack",
        }
    }
}
pub(super) struct Context {
    pub root: PathBuf,
    pub requested: Option<ResolvedSettings>,
    pub effective: Settings,
    pub revision: String,
    pub settings_error: Option<ConfigError>,
    pub pending_restart: bool,
    pub warnings: Vec<Value>,
    pub hotspot_system: std::sync::Arc<dyn super::hotspot::HotspotSystem>,
    initial_processes: Option<Vec<Process>>,
}
#[derive(Default)]
struct ProcessScanScope {
    dir_prefixes: Vec<String>,
    exact_exes: Vec<PathBuf>,
    exact_pids: Vec<u32>,
}
impl ProcessScanScope {
    fn normalize_dir_prefix(dir: &Path) -> String {
        let mut s = dir.to_string_lossy().replace('/', "\\").to_lowercase();
        if !s.ends_with('\\') {
            s.push('\\');
        }
        s
    }
    fn add_dir(&mut self, dir: &Path) {
        if dir.as_os_str().is_empty() {
            return;
        }
        let prefix = Self::normalize_dir_prefix(dir);
        if !self.dir_prefixes.contains(&prefix) {
            self.dir_prefixes.push(prefix);
        }
    }
    fn add_exe(&mut self, exe: &Path) {
        if exe.as_os_str().is_empty() {
            return;
        }
        if !self.exact_exes.iter().any(|p| win32::same_path(p, exe)) {
            self.exact_exes.push(exe.to_path_buf());
        }
    }
    fn add_pid(&mut self, pid: u32) {
        if pid > 0 && !self.exact_pids.contains(&pid) {
            self.exact_pids.push(pid);
        }
    }
    fn add_settings_paths(&mut self, settings: &Settings) {
        for p in [
            &settings.paths.mihomo,
            &settings.paths.firefox,
            &settings.paths.app,
            &settings.paths.node,
            &settings.paths.cli,
        ] {
            self.add_exe(Path::new(p));
        }
        if let Some(app_dir) = Path::new(&settings.paths.app).parent() {
            self.add_dir(app_dir);
        }
    }
    fn matches(&self, pid: u32, exe: &Path) -> bool {
        if self.exact_pids.contains(&pid) {
            return true;
        }
        if self.exact_exes.iter().any(|p| win32::same_path(p, exe)) {
            return true;
        }
        if !self.dir_prefixes.is_empty() {
            let norm = exe.to_string_lossy().replace('/', "\\").to_lowercase();
            if self
                .dir_prefixes
                .iter()
                .any(|prefix| norm.starts_with(prefix))
            {
                return true;
            }
        }
        false
    }
}
fn build_scan_scope(
    root: &Path,
    settings: &[&Settings],
    hotspot: Option<&super::hotspot::Sidecar>,
) -> ProcessScanScope {
    let mut scope = ProcessScanScope::default();
    scope.add_dir(root);
    for s in settings {
        scope.add_settings_paths(s);
        let state_dir = owned_path(root, &s.paths.state).ok();
        if let Some(ref dir) = state_dir {
            for kind in [Kind::Core, Kind::Firefox, Kind::App, Kind::Langpack] {
                if let Some(id) = io::read_json(&dir.join(format!("{}.identity.json", kind.stem())))
                {
                    if let Some(pid) = pid_value(&id["pid"]) {
                        scope.add_pid(pid);
                    }
                    if let Some(exe) = id["exe"].as_str() {
                        scope.add_exe(Path::new(exe));
                    }
                }
            }
        }
    }
    if let Some(child) = hotspot {
        scope.add_pid(child.pid);
        scope.add_exe(&child.exe);
    }
    if let Ok(history) = owned_path(root, ".local/firefox-profiles.json")
        && let Some(Value::Array(rows)) = io::read_json(&history)
    {
        for row in rows {
            if let Some(exe) = row["exe"].as_str() {
                scope.add_exe(Path::new(exe));
            }
        }
    }
    scope
}
pub(crate) fn argument<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let mut found = None;
    let mut seen = false;
    for (i, arg) in args.iter().enumerate() {
        let equals = arg
            .split_once('=')
            .filter(|(name, _)| name.eq_ignore_ascii_case(flag));
        if arg.eq_ignore_ascii_case(flag) || equals.is_some() {
            if seen {
                return None;
            }
            seen = true;
            found = if arg.eq_ignore_ascii_case(flag) {
                args.get(i + 1).map(String::as_str)
            } else {
                equals.map(|(_, value)| value)
            };
        }
    }
    found
}
pub(super) fn loopback(ip: IpAddr) -> bool {
    ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || ip == IpAddr::V6(Ipv6Addr::LOCALHOST)
}
pub(super) fn owned_listener(rows: &[Listener], port: u16, pid: u32) -> bool {
    let rows: Vec<_> = rows.iter().filter(|row| row.port == port).collect();
    !rows.is_empty()
        && rows
            .iter()
            .all(|row| row.pid == pid && loopback(row.address))
}
fn pid_value(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
}
fn ticks(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}
impl Context {
    pub(super) fn project_processes(&self) -> Result<Vec<Process>> {
        let mut settings_list = vec![&self.effective];
        if let Some(ref req) = self.requested {
            settings_list.push(&req.settings);
        }
        let hotspot = super::hotspot::read_hotspot_record(&self.root, &self.effective.paths.state)
            .ok()
            .flatten();
        let scope = build_scan_scope(&self.root, &settings_list, hotspot.as_ref());
        win32::processes_matching(|pid, exe| scope.matches(pid, exe))
    }
    pub(super) fn readonly_processes(&self) -> Result<Cow<'_, [Process]>> {
        if let Some(ref processes) = self.initial_processes {
            Ok(Cow::Borrowed(processes.as_slice()))
        } else {
            Ok(Cow::Owned(self.project_processes()?))
        }
    }
    pub(super) fn running_core_socks_proxy(&self) -> Option<String> {
        let core = self.recorded_by_pid(Kind::Core)?;
        let listeners = win32::listeners().ok()?;
        if owned_listener(&listeners, self.effective.proxy.firefox_port, core.pid) {
            Some(format!(
                "socks5h://127.0.0.1:{}",
                self.effective.proxy.firefox_port
            ))
        } else {
            None
        }
    }
    pub(super) fn active_component_processes(&self) -> crate::bootstrap::ActiveProcesses {
        let Ok(processes) = self.project_processes() else {
            return crate::bootstrap::ActiveProcesses::default();
        };
        let core_running = self.recorded(Kind::Core, &processes).is_some()
            || processes
                .iter()
                .any(|p| win32::same_path(&p.exe, Path::new(&self.effective.paths.mihomo)));
        let app_running =
            self.recorded(Kind::App, &processes).is_some() || !self.all_app(&processes).is_empty();
        let firefox_running = self.recorded(Kind::Firefox, &processes).is_some()
            || !self.all_firefox(&processes).is_empty();
        let langpack_running = self.recorded(Kind::Langpack, &processes).is_some();
        let cli_running = processes
            .iter()
            .any(|p| win32::same_path(&p.exe, Path::new(&self.effective.paths.cli)));
        let node_running = processes
            .iter()
            .any(|p| win32::same_path(&p.exe, Path::new(&self.effective.paths.node)));
        crate::bootstrap::ActiveProcesses {
            core_running,
            app_running,
            firefox_running,
            langpack_running,
            cli_running,
            node_running,
        }
    }
    pub fn warn_on_error(&mut self, code: &str, result: Result<()>) {
        if let Err(error) = result {
            self.warnings.push(json!({"code":code,"error_code":error.code,"message":"附加处理未完成；主操作结果保留，请检查本地状态后再操作。"}));
        }
    }
    pub fn new(root: &Path) -> Result<Self> {
        let root = absolute(root, ".")?;
        if !root.is_dir() {
            return Err(ConfigError::new(
                "PROJECT_ROOT",
                "root",
                "项目根目录不存在。",
            ));
        }
        let requested = load(&root);
        let snapshot = crate::store::load_runtime_snapshot(&root)?
            .or_else(|| requested.as_ref().ok().cloned());
        let need_active_check = snapshot.is_some()
            && match (&requested, &snapshot) {
                (Ok(req), Some(snap)) => {
                    req.settings != snap.settings || req.revision != snap.revision
                }
                _ => false,
            };
        let (active, initial_processes) = if need_active_check {
            let hotspot_state_dir = snapshot
                .as_ref()
                .map(|s| s.settings.paths.state.as_str())
                .unwrap_or("data/state");
            let hotspot = super::hotspot::read_hotspot_record(&root, hotspot_state_dir)
                .ok()
                .flatten();
            let mut settings_list = Vec::new();
            if let Some(ref old) = snapshot {
                settings_list.push(&old.settings);
            }
            if let Ok(ref req) = requested {
                settings_list.push(&req.settings);
            }
            let scope = build_scan_scope(&root, &settings_list, hotspot.as_ref());
            let processes = win32::processes_matching(|pid, exe| scope.matches(pid, exe))?;
            let active = snapshot.as_ref().is_some_and(|old| {
                processes.iter().any(|p| {
                    if hotspot
                        .as_ref()
                        .is_some_and(|child| super::hotspot::matches_process(child, p))
                    {
                        return false;
                    }
                    [
                        &old.settings.paths.mihomo,
                        &old.settings.paths.firefox,
                        &old.settings.paths.app,
                        &old.settings.paths.node,
                    ]
                    .iter()
                    .any(|path| win32::same_path(&p.exe, Path::new(path)))
                })
            });
            (active, Some(processes))
        } else {
            (false, None)
        };
        let pending = active
            && requested
                .as_ref()
                .ok()
                .zip(snapshot.as_ref())
                .is_some_and(|(new, old)| {
                    new.settings.paths != old.settings.paths
                        || new.settings.portable.enabled != old.settings.portable.enabled
                        || new.settings.portable.home_dir != old.settings.portable.home_dir
                        || new.settings.portable.force_file_token_storage
                            != old.settings.portable.force_file_token_storage
                        || new.settings.portable.preserve_dev_toolchains
                            != old.settings.portable.preserve_dev_toolchains
                        || new.settings.portable.inherit_git_config
                            != old.settings.portable.inherit_git_config
                        || new.settings.proxy.firefox_port != old.settings.proxy.firefox_port
                        || new.settings.proxy.app_port != old.settings.proxy.app_port
                        || new.settings.proxy.controller_port != old.settings.proxy.controller_port
                        || new.settings.routes != old.settings.routes
                        || new.settings.langpack != old.settings.langpack
                });
        let selected = if active || requested.is_err() {
            snapshot.as_ref().or(requested.as_ref().ok())
        } else {
            requested.as_ref().ok()
        };
        let mut effective = selected
            .map(|v| v.settings.clone())
            .unwrap_or(Settings::default().resolved(&root)?);
        let revision = selected.map(|v| v.revision.clone()).unwrap_or_default();
        if active && let Ok(new) = &requested {
            effective.modules = new.settings.modules.clone();
            effective.portable.cli_force_auth_code = new.settings.portable.cli_force_auth_code;
            effective.monitor = new.settings.monitor.clone();
            effective.lifecycle = new.settings.lifecycle.clone();
            effective.integrity = new.settings.integrity.clone();
            effective.firefox = new.settings.firefox.clone();
            effective.proxy.profiles = new.settings.proxy.profiles.clone();
            effective.proxy.selected_profile = new.settings.proxy.selected_profile.clone();
            effective.proxy.profiles_dir = new.settings.proxy.profiles_dir.clone();
            effective.hotspot = new.settings.hotspot.clone();
            effective.usage = new.settings.usage.clone();
            effective.update = new.settings.update.clone();
            effective.bootstrap = new.settings.bootstrap.clone();
        }
        let settings_error = requested.as_ref().err().cloned();
        Ok(Self {
            root,
            requested: requested.ok(),
            effective,
            revision,
            settings_error,
            pending_restart: pending,
            warnings: Vec::new(),
            hotspot_system: std::sync::Arc::new(crate::win32_hotspot::NativeHotspot),
            initial_processes,
        })
    }
    pub fn assert_settings(&self, allow_pending: bool) -> Result<()> {
        if let Some(error) = &self.settings_error {
            return Err(error.clone());
        }
        if self.pending_restart && !allow_pending {
            return Err(ConfigError::new(
                "SETTINGS_RESTART_REQUIRED",
                "settings",
                "路径或端口已变更，请正常停止现有实例后再启动。",
            ));
        }
        Ok(())
    }
    pub fn state(&self, name: &str) -> Result<PathBuf> {
        owned_path(
            &self.root,
            &Path::new(&self.effective.paths.state)
                .join(name)
                .to_string_lossy(),
        )
    }
    pub(crate) fn portable_home_dir(&self) -> Result<Option<PathBuf>> {
        if !self.effective.portable.enabled {
            return Ok(None);
        }
        let lexical = crate::lexical_owned_path(&self.root, &self.effective.portable.home_dir)?;
        crate::profile::reject_reparse(&self.root, &lexical)?;
        let home = owned_path(&self.root, &self.effective.portable.home_dir)?;
        crate::profile::reject_reparse(&self.root, &home)?;
        Ok(Some(home))
    }
    pub(crate) fn portable_user_data_dir(&self) -> Result<Option<PathBuf>> {
        Ok(self
            .portable_home_dir()?
            .map(|home| home.join("AppData").join("Roaming").join("Antigravity")))
    }
    pub(crate) fn ensure_portable_dirs(&self) -> Result<Option<PathBuf>> {
        let Some(home) = self.portable_home_dir()? else {
            return Ok(None);
        };
        for rel in [
            PathBuf::new(),
            PathBuf::from("AppData/Roaming/Antigravity"),
            PathBuf::from("AppData/Local"),
            PathBuf::from(".gemini/antigravity"),
            PathBuf::from(".agy-desktop-host"),
        ] {
            let dir = if rel.as_os_str().is_empty() {
                home.clone()
            } else {
                home.join(rel)
            };
            crate::profile::reject_reparse(&self.root, &dir)?;
            fs::create_dir_all(&dir).map_err(|_| {
                ConfigError::new(
                    "FILE_WRITE",
                    "portable.home_dir",
                    "无法创建便携式用户数据目录。",
                )
            })?;
            crate::profile::reject_reparse(&self.root, &dir)?;
        }
        Ok(Some(home))
    }
    pub(crate) fn portable_env_vars(&self) -> Result<Vec<(String, String)>> {
        let Some(home) = self.portable_home_dir()? else {
            return Ok(Vec::new());
        };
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
        if self.effective.portable.force_file_token_storage {
            vars.push(("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "true".into()));
        }
        let host_profile = std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        if self.effective.portable.preserve_dev_toolchains {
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
        if self.effective.portable.inherit_git_config {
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
        Ok(vars)
    }
    pub fn local(&self, name: &str) -> Result<PathBuf> {
        owned_path(&self.root, &format!(".local/{name}"))
    }
    pub fn identity_path(&self, kind: Kind) -> Result<PathBuf> {
        self.state(&format!("{}.identity.json", kind.stem()))
    }
    pub fn pid_path(&self, kind: Kind) -> Result<PathBuf> {
        self.state(&format!("{}.pid", kind.stem()))
    }
    pub fn identity(&self, kind: Kind) -> Option<Value> {
        io::read_json(&self.identity_path(kind).ok()?)
    }
    pub fn executable(&self, kind: Kind) -> &str {
        match kind {
            Kind::Core => &self.effective.paths.mihomo,
            Kind::Firefox => &self.effective.paths.firefox,
            Kind::App => &self.effective.paths.app,
            Kind::Langpack => &self.effective.paths.node,
        }
    }
    pub fn host(&self) -> Result<PathBuf> {
        owned_path(&self.root, "script/langpack-host.mjs")
    }
    fn validate_recorded(&self, kind: Kind, id: &Value, process: Process) -> Option<Process> {
        if !win32::same_path(&process.exe, Path::new(self.executable(kind)))
            || !creation_matches(id, process.creation_ticks)
        {
            return None;
        }
        if let Some(exe) = id["exe"].as_str()
            && !win32::same_path(&process.exe, Path::new(exe))
        {
            return None;
        }
        match kind {
            Kind::Core => {}
            Kind::App => {
                let port = id["proxy_port"]
                    .as_u64()
                    .unwrap_or(u64::from(self.effective.proxy.app_port));
                if argument(&process.args, "--remote-debugging-port") != Some("0")
                    || argument(&process.args, "--proxy-server")
                        != Some(format!("socks5://127.0.0.1:{port}").as_str())
                {
                    return None;
                }
                if id["portable"].as_bool() == Some(true) {
                    let expected_user_data = id["user_data_dir"].as_str()?;
                    if !argument(&process.args, "--user-data-dir").is_some_and(|arg| {
                        win32::same_path(Path::new(arg), Path::new(expected_user_data))
                    }) {
                        return None;
                    }
                }
            }
            Kind::Firefox => {
                let path = id["profile_path"].as_str()?;
                if !self.known_profile_path(path)
                    || !argument(&process.args, "-profile")
                        .is_some_and(|arg| win32::same_path(Path::new(arg), Path::new(path)))
                {
                    return None;
                }
            }
            Kind::Langpack => {
                if process.args.iter().any(|arg| arg == "--close")
                    || !process.args.iter().any(|arg| {
                        win32::same_path(Path::new(arg), &self.host().unwrap_or_default())
                    })
                {
                    return None;
                }
            }
        }
        Some(process)
    }
    pub fn recorded_by_pid(&self, kind: Kind) -> Option<Process> {
        let id = self.identity(kind)?;
        let pid: u32 = fs::read_to_string(self.pid_path(kind).ok()?)
            .ok()?
            .trim()
            .parse()
            .ok()?;
        if pid_value(&id["pid"])? != pid {
            return None;
        }
        let process = win32::process(pid)?;
        self.validate_recorded(kind, &id, process)
    }
    pub fn recorded(&self, kind: Kind, processes: &[Process]) -> Option<Process> {
        let id = self.identity(kind)?;
        let pid: u32 = fs::read_to_string(self.pid_path(kind).ok()?)
            .ok()?
            .trim()
            .parse()
            .ok()?;
        if pid_value(&id["pid"])? != pid {
            return None;
        }
        let process = processes.iter().find(|p| p.pid == pid)?.clone();
        self.validate_recorded(kind, &id, process)
    }
    pub fn write_identity(&self, kind: Kind, process: &Process, mut extra: Value) -> Result<()> {
        extra["schema_version"] = json!(2);
        extra["pid"] = json!(process.pid);
        extra["exe"] = json!(process.exe);
        extra["creation_ticks"] = json!(process.creation_ticks.to_string());
        extra["creation_ticks_precision"] = json!("100ns");
        io::write_json(&self.identity_path(kind)?, &extra)?;
        crate::atomic_write(&self.pid_path(kind)?, process.pid.to_string().as_bytes())
    }
    pub fn clear_identity(&self, kind: Kind) -> Result<()> {
        io::remove_file(&self.pid_path(kind)?)?;
        io::remove_file(&self.identity_path(kind)?)
    }
    pub fn known_profile_path(&self, path: &str) -> bool {
        if crate::lexical_owned_path(&self.root, path).is_err() {
            return false;
        }
        let equal = |value: &str| win32::same_path(Path::new(path), Path::new(value));
        self.effective
            .firefox
            .profiles
            .iter()
            .any(|p| equal(&p.path))
            || absolute(&self.root, "firefox/profile")
                .is_ok_and(|old| win32::same_path(&old, Path::new(path)))
            || io::read_json(&self.local("firefox-profiles.json").unwrap_or_default())
                .and_then(|v| v.as_array().cloned())
                .is_some_and(|rows| {
                    rows.iter()
                        .any(|row| row["profile_path"].as_str().is_some_and(equal))
                })
            || runtime_settings(&self.root)
                .is_ok_and(|old| old.settings.firefox.profiles.iter().any(|p| equal(&p.path)))
    }
    pub fn all_firefox(&self, processes: &[Process]) -> Vec<Process> {
        let mut paths = vec![PathBuf::from(&self.effective.paths.firefox)];
        if let Some(id) = self.identity(Kind::Firefox)
            && let Some(path) = id["exe"].as_str()
            && owned_path(&self.root, path).is_ok()
        {
            paths.push(path.into());
        }
        if let Ok(history) = self.local("firefox-profiles.json")
            && let Some(Value::Array(rows)) = io::read_json(&history)
        {
            for row in rows {
                if let Some(path) = row["exe"].as_str()
                    && owned_path(&self.root, path).is_ok()
                {
                    paths.push(path.into());
                }
            }
        }
        processes
            .iter()
            .filter(|p| paths.iter().any(|path| win32::same_path(path, &p.exe)))
            .cloned()
            .collect()
    }
    pub fn all_app(&self, processes: &[Process]) -> Vec<Process> {
        let Some(dir) = Path::new(&self.effective.paths.app).parent() else {
            return Vec::new();
        };
        let prefix = format!("{}\\", dir.display())
            .replace('/', "\\")
            .to_lowercase();
        processes
            .iter()
            .filter(|p| {
                p.exe
                    .to_string_lossy()
                    .replace('/', "\\")
                    .to_lowercase()
                    .starts_with(&prefix)
                    && !p.exe.file_name().is_some_and(|name| {
                        name.to_string_lossy()
                            .eq_ignore_ascii_case("Uninstall Antigravity.exe")
                    })
            })
            .cloned()
            .collect()
    }
    pub fn assert_no_firefox(&self) -> Result<()> {
        if !self.all_firefox(&self.project_processes()?).is_empty() {
            return Err(ConfigError::new(
                "PROFILE_IN_USE",
                "firefox",
                "请先正常关闭本项目全部 Firefox 进程。",
            ));
        }
        Ok(())
    }
    pub fn selected_profile(&self) -> Option<&Profile> {
        self.effective
            .firefox
            .profiles
            .iter()
            .find(|p| p.id == self.effective.firefox.selected_profile)
    }
    pub fn saved_route(&self) -> Result<RouteBinding> {
        self.proxy_route(&self.proxy_profile(&self.effective.proxy.selected_profile)?)
    }
    pub fn descriptor(&self, route: &RouteBinding) -> Result<Value> {
        let profile = self.proxy_profile(&route.id)?;
        let checked = crate::checked_proxy(&self.root, &self.effective, &profile)?;
        let members = checked.config["proxy-groups"]
            .as_sequence()
            .and_then(|rows| {
                rows.iter()
                    .find(|r| r["name"].as_str() == Some(&checked.target_group))
            })
            .and_then(|r| r["proxies"].as_sequence());
        let expected = members
            .filter(|m| m.len() == 1)
            .and_then(|m| m[0].as_str())
            .unwrap_or_default();
        Ok(
            json!({"id":route.id,"name":profile.name,"first_hop":route.first_hop,"second_hop":route.second_hop,"label":route.label,"config_path":checked.source_path,"sha256":checked.source_sha256,"proxy_name":route.proxy_name,"target_group":checked.target_group,"expected_now":expected,"expected_exit":route.expected_exit}),
        )
    }
    pub fn controller_with_listeners(
        &self,
        process: &Process,
        port: u16,
        rows: &[Listener],
    ) -> Result<Value> {
        if !owned_listener(rows, port, process.pid) {
            return Err(ConfigError::new(
                "CORE_API",
                "controller",
                "控制端口不属于已核对的项目核心。",
            ));
        }
        let address = rows
            .iter()
            .find(|row| row.port == port && row.address == IpAddr::V4(Ipv4Addr::LOCALHOST))
            .or_else(|| rows.iter().find(|row| row.port == port))
            .map(|r| r.address)
            .ok_or_else(|| ConfigError::new("CORE_API", "controller", "控制端口尚未监听。"))?;
        let bytes = io::read_bytes(&self.state("controller.secret")?)?.unwrap_or_default();
        let token = std::str::from_utf8(&bytes)
            .map_err(|_| ConfigError::new("CORE_API", "controller", "控制令牌格式无效。"))?
            .trim();
        io::http_json(
            address,
            port,
            "/proxies",
            Some(token),
            self.effective.monitor.connect_timeout_ms,
            self.effective.monitor.request_timeout_ms,
        )
    }
    pub fn controller(&self, process: &Process, port: u16) -> Result<Value> {
        let rows = win32::listeners()?;
        self.controller_with_listeners(process, port, &rows)
    }
    fn active_route_with_cache(
        &self,
        process: Option<&Process>,
        rows: &[Listener],
        controller_cache: &mut Option<(u16, Result<Value>)>,
    ) -> Option<Value> {
        let process = process?;
        let identity = self.identity(Kind::Core)?;
        let path = identity["config_path"].as_str()?;
        if owned_path(&self.root, path).is_err()
            || !argument(&process.args, "-f")
                .is_some_and(|arg| win32::same_path(Path::new(arg), Path::new(path)))
        {
            return None;
        }
        let route = if identity["route"].is_object() {
            identity["route"].clone()
        } else {
            let id = identity["route_id"].as_str()?;
            let binding = self
                .effective
                .routes
                .iter()
                .find(|route| route.id == id)
                .cloned()
                .or_else(|| {
                    let profile = self.proxy_profile(id).ok()?;
                    self.proxy_route(&profile).ok()
                })?;
            self.descriptor(&binding).ok()?
        };
        for field in ["id", "first_hop", "second_hop", "label", "proxy_name"] {
            route[field].as_str()?;
        }
        let port = identity["ports"]["controller_port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(self.effective.proxy.controller_port);
        let value = match controller_cache {
            Some((cached_port, res)) if *cached_port == port => res.as_ref().ok()?,
            slot => {
                let res = self.controller_with_listeners(process, port, rows);
                *slot = Some((port, res));
                slot.as_ref()?.1.as_ref().ok()?
            }
        };
        if !Self::controller_matches(value, &route) {
            return None;
        }
        Some(route)
    }
    pub fn active_route(&self, process: Option<&Process>) -> Option<Value> {
        let rows = win32::listeners().ok()?;
        let mut cache = None;
        self.active_route_with_cache(process, &rows, &mut cache)
    }
    pub fn controller_matches(value: &Value, route: &Value) -> bool {
        let group = route["target_group"].as_str().unwrap_or("PROXY");
        let expected = route["expected_now"]
            .as_str()
            .unwrap_or_else(|| route["proxy_name"].as_str().unwrap_or_default());
        value["proxies"]
            .get(group)
            .is_some_and(|v| expected.is_empty() || v["now"].as_str() == Some(expected))
    }
    pub fn app_components_ready(&self) -> bool {
        let Some(dir) = Path::new(&self.effective.paths.app).parent() else {
            return false;
        };
        let base = Path::new(&self.effective.paths.app).is_file()
            && dir.join("version.dll").is_file()
            && dir.join("config.json").is_file();
        base && (!(self.effective.modules.langpack && self.effective.langpack.enabled)
            || (Path::new(&self.effective.paths.node).is_file()
                && self.host().is_ok_and(|p| p.is_file())
                && [
                    "src/injector.js",
                    "src/paths.mjs",
                    "dict/base.zh-CN.json",
                    "dict/config.json",
                ]
                .iter()
                .all(|p| {
                    Path::new(&self.effective.langpack.directory)
                        .join(p)
                        .is_file()
                })))
    }
    pub fn profile_list(&self, processes: &[Process]) -> Value {
        let running = self
            .recorded(Kind::Firefox, processes)
            .and_then(|_| self.identity(Kind::Firefox))
            .and_then(|v| v["profile_path"].as_str().map(str::to_owned));
        json!(self.effective.firefox.profiles.iter().map(|p| {
            let health = crate::profile_health(&self.root, p);
            json!({"id":p.id,"name":p.name,"path":p.path,"selected":p.id==self.effective.firefox.selected_profile,"running":running.as_ref().is_some_and(|path| win32::same_path(Path::new(path),Path::new(&p.path))),"exists":health.exists,"owner_valid":health.owner_valid,"issue_code":health.issue_code,"issue_message":health.issue_message})
        }).collect::<Vec<_>>())
    }
    pub fn status(&self) -> Result<Value> {
        let processes = self.readonly_processes()?;
        self.status_with_processes(&processes)
    }
    pub fn status_with_processes(&self, processes: &[Process]) -> Result<Value> {
        let rows = win32::listeners()?;
        let core = self.recorded(Kind::Core, processes);
        let firefox = self.recorded(Kind::Firefox, processes);
        let app = self.recorded(Kind::App, processes);
        let langpack = self.recorded(Kind::Langpack, processes);
        let firefox_all = self.all_firefox(processes);
        let app_all = self.all_app(processes);
        let ports = &self.effective.proxy;
        let saved = self.saved_route().and_then(|route| {
            if self.settings_error.is_none() && !self.pending_restart {
                checked_route(&self.root, &self.effective, &route)?;
            }
            self.descriptor(&route)
        });
        let route_error = saved.as_ref().err();
        let saved = saved.as_ref().ok();
        let mut controller_cache: Option<(u16, Result<Value>)> = None;
        let active = self.active_route_with_cache(core.as_ref(), &rows, &mut controller_cache);
        let api_ready = core.as_ref().is_some_and(|p| match &controller_cache {
            Some((cached_port, res)) if *cached_port == ports.controller_port => res.is_ok(),
            _ => self
                .controller_with_listeners(p, ports.controller_port, &rows)
                .is_ok(),
        });
        let empty = |value: Option<&Value>, key: &str| {
            value
                .and_then(|v| v[key].as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let id = self.identity(Kind::Firefox);
        let heartbeat = io::read_json(&self.state("langpack-status.json")?);
        let targets = app
            .as_ref()
            .zip(langpack.as_ref())
            .zip(heartbeat.as_ref())
            .and_then(|((a, l), h)| {
                let age = io::now_ms().checked_sub(io::timestamp_ms(h["heartbeat"].as_str()?)?)?;
                (pid_value(&h["pid"]) == Some(l.pid)
                    && pid_value(&h["app_pid"]) == Some(a.pid)
                    && age < self.effective.langpack.heartbeat_timeout_ms
                    && h["error"].as_str().unwrap_or_default().is_empty())
                .then(|| h["attached_targets"].as_u64().unwrap_or(0))
            })
            .unwrap_or(0);
        let profiles = self.profile_list(processes);
        let issues: Vec<_> = profiles.as_array().into_iter().flatten().filter(|p| p["issue_code"] != "").map(|p| json!({"id":p["id"],"name":p["name"],"path":p["path"],"code":p["issue_code"],"message":p["issue_message"],"selected":p["selected"]})).collect();
        let selected_valid = profiles.as_array().is_some_and(|p| {
            p.iter()
                .any(|p| p["selected"] == true && p["issue_code"] == "")
        });
        let pid = |process: Option<&Process>| process.map(|p| p.pid).unwrap_or(0);
        let proxy_profiles = self.proxy_profiles_with_active(active.as_ref());
        let hotspot = self.hotspot_status();
        let core_pid = pid(core.as_ref());
        let hotspot_pid = self.hotspot_owned_pid();
        let mut status = json!({
            "proxy_running":core.is_some(),"firefox_running":!firefox_all.is_empty(),"unrecorded_firefox":firefox_all.iter().any(|p| firefox.as_ref().is_none_or(|f| f.pid!=p.pid && argument(&p.args,"-profile").is_some())),
            "proxy_pid":core_pid,"firefox_pid":pid(firefox.as_ref()),
            "listeners_ready":core.is_some() && owned_listener(&rows,ports.firefox_port,core_pid) && owned_listener(&rows,ports.app_port,core_pid),
            "api_ready":api_ready,
            "ports_occupied":core.is_none() && rows.iter().any(|row| [ports.firefox_port,ports.app_port,ports.controller_port].contains(&row.port)),
            "unrecorded_proxy":processes.iter().any(|p| win32::same_path(&p.exe,Path::new(&self.effective.paths.mihomo)) && p.pid!=core_pid && Some(p.pid)!=hotspot_pid),
            "app_running":!app_all.is_empty(),"unrecorded_app":app.is_none() && !app_all.is_empty(),"app_pid":pid(app.as_ref()),
            "hook_loaded":app.as_ref().is_some_and(|p| Path::new(&self.effective.paths.app).parent().is_some_and(|dir| win32::module_loaded(p,&dir.join("version.dll")))),"app_components_ready":self.app_components_ready(),
            "langpack_running":langpack.is_some(),"langpack_ready":targets>0,"langpack_targets":targets,
            "first_hops":[{"id":"xhttp-reality-vless","label":"XHTTP + REALITY + VLESS","available":true},{"id":"tcp-reality-vless","label":"TCP + REALITY + VLESS","available":false},{"id":"amneziawg","label":"AmneziaWG","available":false}],
            "route_selection_valid":saved.is_some() && self.settings_error.is_none() && !self.pending_restart,
            "saved_first_hop":empty(saved,"first_hop"),"saved_second_hop":empty(saved,"second_hop"),"saved_route_label":empty(saved,"label"),
            "active_route_known":active.is_some(),"active_first_hop":empty(active.as_ref(),"first_hop"),"active_second_hop":empty(active.as_ref(),"second_hop"),"active_route_label":empty(active.as_ref(),"label"),
            "route_matches_selection":saved.zip(active.as_ref()).is_some_and(|(a,b)|a["id"]==b["id"]),
            "settings_valid":self.settings_error.is_none(),"settings_error":self.settings_error,"settings_pending_restart":self.pending_restart,"settings_revision":self.revision,"route_error":route_error,"warnings":self.warnings,
            "firefox_selected_profile":self.effective.firefox.selected_profile,"firefox_selected_path":self.selected_profile().map(|p|p.path.as_str()).unwrap_or_default(),
            "firefox_running_profile":if firefox.is_some(){id.as_ref().and_then(|v|v["profile_id"].as_str()).unwrap_or_default()}else{""},"firefox_running_path":if firefox.is_some(){id.as_ref().and_then(|v|v["profile_path"].as_str()).unwrap_or_default()}else{""},
            "firefox_selected_profile_valid":selected_valid,"firefox_profile_issues":issues,"proxy_ports":ports
        });
        status["app_module_enabled"] = json!(self.effective.modules.app);
        status["cli_ready"] = json!(self.resolve_cli_exe_path().ok().flatten().is_some());
        let active_proxy_profile_id = empty(active.as_ref(), "id");
        let active_proxy_profile_name = self
            .proxy_profile(&active_proxy_profile_id)
            .ok()
            .map(|profile| profile.name)
            .or_else(|| {
                active
                    .as_ref()
                    .and_then(|value| value["name"].as_str().map(str::to_owned))
            })
            .or_else(|| {
                active
                    .as_ref()
                    .and_then(|value| value["label"].as_str().map(str::to_owned))
            })
            .unwrap_or_default();
        let proxy = json!({
            "saved_proxy_profile_id":self.effective.proxy.selected_profile,"saved_proxy_profile_name":self.proxy_profile(&self.effective.proxy.selected_profile).map(|p|p.name).unwrap_or_default(),
            "active_proxy_profile_id":active_proxy_profile_id,"active_proxy_profile_name":active_proxy_profile_name,
            "proxy_profile_valid":saved.is_some(),"proxy_profile_matches_selection":saved.zip(active.as_ref()).is_some_and(|(a,b)|a["id"]==b["id"] && a["sha256"]==b["sha256"]),"proxy_profiles":proxy_profiles["profiles"]
        });
        if let (Some(out), Some(extra)) = (status.as_object_mut(), proxy.as_object()) {
            out.extend(extra.clone());
        }
        if let (Some(out), Some(extra)) = (status.as_object_mut(), hotspot.as_object()) {
            out.extend(extra.clone());
        }
        Ok(status)
    }
}

/// CIM_DATETIME stores six fractional digits, so historical PowerShell records
/// truncate FILETIME to microseconds. Native records retain all seven digits.
fn creation_matches(identity: &Value, actual: u64) -> bool {
    let Some(recorded) = ticks(&identity["creation_ticks"]) else {
        return false;
    };
    recorded == actual
        || (identity.get("creation_ticks_precision").is_none() && recorded == actual / 10 * 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_cim_truncation_is_narrow_and_native_identity_stays_exact() {
        let actual = 639005123456789017;
        assert!(creation_matches(
            &json!({"creation_ticks": actual.to_string()}),
            actual
        ));
        assert!(creation_matches(
            &json!({"schema_version": 2, "creation_ticks": "639005123456789010"}),
            actual
        ));
        assert!(!creation_matches(
            &json!({"creation_ticks": "639005123456789011"}),
            actual
        ));
        assert!(!creation_matches(
            &json!({"creation_ticks": "639005123456789010", "creation_ticks_precision": "100ns"}),
            actual
        ));
        assert!(!creation_matches(
            &json!({"creation_ticks": "639005123456789010", "creation_ticks_precision": "unknown"}),
            actual
        ));
    }
}

#[cfg(test)]
mod argument_tests {
    use super::*;
    #[test]
    fn r03_duplicate_identity_flags_fail_closed_in_any_form() {
        for flag in [
            "--proxy-server",
            "--remote-debugging-port",
            "-f",
            "-profile",
        ] {
            for args in [
                vec![flag.to_string(), "safe".into(), format!("{flag}=unsafe")],
                vec![format!("{flag}=safe"), flag.to_uppercase(), "unsafe".into()],
                vec![flag.into(), "safe".into(), flag.into()],
            ] {
                assert_eq!(argument(&args, flag), None);
            }
            assert_eq!(argument(&[format!("{flag}=safe")], flag), Some("safe"));
            assert_eq!(argument(&[flag.into(), "safe".into()], flag), Some("safe"));
        }
    }
}
