use crate::model::{ConnectionSnapshot, CoreStatus};
use ag_settings::{
    Settings,
    control::{ACTIONS, ControlResponse},
};
use reqwest::blocking::Client;
use serde::de::DeserializeOwned;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

pub fn is_supported_control_action(action: &str) -> bool {
    ACTIONS.contains(&action)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    StartApp,
    StopApp,
    RestartLangpack,
    StartFirefox,
    StartProxy,
    StopFirefox,
    StopProxy,
    StopAll,
    Verify,
    SelectProxyProfile(String),
    StartHotspot(Option<String>),
    StopHotspot,
    ResetHotspot(Option<String>),
    SetHotspotMode(String),
    Refresh,
    Shutdown,
}

impl Action {
    pub fn action_name(&self) -> &'static str {
        match self {
            Self::StartApp => "StartApp",
            Self::StopApp => "StopApp",
            Self::RestartLangpack => "RestartLangpack",
            Self::StartFirefox => "StartFirefox",
            Self::StartProxy => "StartProxy",
            Self::StopFirefox => "StopFirefox",
            Self::StopProxy => "StopProxy",
            Self::StopAll => "StopAll",
            Self::Verify => "Verify",
            Self::SelectProxyProfile(_) => "SelectProxyProfile",
            Self::StartHotspot(_) => "StartHotspot",
            Self::StopHotspot => "StopHotspot",
            Self::ResetHotspot(_) => "ResetHotspot",
            Self::SetHotspotMode(_) => "SetHotspotMode",
            Self::Refresh | Self::Shutdown => "Status",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::StartApp => "启动 Antigravity 与汉化",
            Self::StopApp => "正常关闭 Antigravity",
            Self::RestartLangpack => "重连界面汉化",
            Self::StartFirefox => "启动隔离 Firefox",
            Self::StartProxy => "启动专属核心",
            Self::StopFirefox => "正常关闭 Firefox",
            Self::StopProxy => "停止专属核心",
            Self::StopAll => "停止全部项目应用与核心",
            Self::Verify => "检查配置与连接",
            Self::SelectProxyProfile(_) => "切换代理配置",
            Self::StartHotspot(_) => "开启受控移动热点",
            Self::StopHotspot => "关闭受控移动热点",
            Self::ResetHotspot(_) => "重置受控移动热点",
            Self::SetHotspotMode(_) => "切换移动热点模式",
            Self::Refresh => "刷新状态",
            Self::Shutdown => "关闭面板",
        }
    }

    pub fn success(&self) -> &'static str {
        match self {
            Self::StartApp => "Antigravity 已启动，汉化正在附加到界面。",
            Self::StopApp => "Antigravity 与汉化已正常退出，专属核心继续运行。",
            Self::RestartLangpack => "汉化宿主已重新连接，稍后查看附加状态。",
            Self::StartFirefox => "隔离 Firefox 已启动，使用专属代理。",
            Self::StartProxy => "专属核心已启动，正在读取实时流量。",
            Self::StopFirefox => "Firefox 已正常退出，专属核心继续运行。",
            Self::StopProxy => "专属核心已停止。",
            Self::StopAll => "Antigravity、汉化、Firefox、代理模式热点与专属核心已停止。",
            Self::Verify => "设置与必要的结构检查通过。",
            Self::SelectProxyProfile(_) => {
                "代理配置已保存；核心运行时会同步重启应用，未启动时下次生效。"
            }
            Self::StartHotspot(_) => "受控移动热点已开启。",
            Self::StopHotspot => "受控移动热点已停止，系统参数已恢复。",
            Self::ResetHotspot(_) => "受控移动热点已重置并完成网关验真。",
            Self::SetHotspotMode(_) => "移动热点模式已保存。",
            Self::Refresh => "状态已刷新。",
            Self::Shutdown => "",
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub enum Event {
    Status(Result<CoreStatus, String>),
    Metrics(Result<ConnectionSnapshot, String>),
    Version(String),
    Finished {
        message: String,
        error: bool,
        admin_required: bool,
    },
}

pub struct ControlCallError {
    pub message: String,
    pub admin_required: bool,
}

type FileStamp = Option<(u64, Option<SystemTime>)>;

struct EffectiveSettingsCache {
    config_stamp: FileStamp,
    runtime_stamp: FileStamp,
    pid_mask: u8,
    state_dir: PathBuf,
    settings: Settings,
}

fn file_stamp(path: &Path) -> FileStamp {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

fn compute_pid_mask(state_dir: &Path) -> u8 {
    let mut mask = 0u8;
    for (idx, name) in [
        "mihomo.pid",
        "firefox.pid",
        "antigravity.pid",
        "langpack.pid",
    ]
    .iter()
    .enumerate()
    {
        if state_dir.join(name).is_file() {
            mask |= 1u8 << idx;
        }
    }
    mask
}

pub struct Backend {
    pub root: PathBuf,
    client: Mutex<(u64, u64, Client)>,
    settings_cache: Mutex<Option<EffectiveSettingsCache>>,
}

fn hidden_command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
}

fn local_client(monitor: &ag_settings::Monitor) -> Result<Client, String> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(monitor.connect_timeout_ms))
        .timeout(Duration::from_millis(monitor.request_timeout_ms))
        .build()
        .map_err(|_| "无法初始化本地监控客户端。".to_string())
}

impl Backend {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        let monitor = ag_settings::Monitor::default();
        let client = local_client(&monitor)?;
        Ok(Self {
            root,
            client: Mutex::new((
                monitor.connect_timeout_ms,
                monitor.request_timeout_ms,
                client,
            )),
            settings_cache: Mutex::new(None),
        })
    }

    fn effective_settings(&self) -> Result<Settings, String> {
        let config_stamp = file_stamp(&self.root.join("config.toml"));
        let runtime_stamp = file_stamp(&self.root.join(".local/runtime-settings.json"));
        if let Ok(guard) = self.settings_cache.lock()
            && let Some(cached) = guard.as_ref()
            && cached.config_stamp == config_stamp
            && cached.runtime_stamp == runtime_stamp
            && compute_pid_mask(&cached.state_dir) == cached.pid_mask
        {
            return Ok(cached.settings.clone());
        }

        let requested = ag_settings::load(&self.root);
        let mut runtime = ag_settings::runtime_settings(&self.root)
            .map_err(|e| format!("{}（{} · {}）", e.message, e.code, e.field))?
            .settings;
        let state =
            ag_settings::owned_path(&self.root, &runtime.paths.state).map_err(|e| e.message)?;
        let pid_mask = compute_pid_mask(&state);
        let recorded = pid_mask != 0;
        let resolved = if let Ok(current) = requested {
            if !recorded {
                current.settings
            } else {
                runtime.monitor = current.settings.monitor;
                runtime.lifecycle = current.settings.lifecycle;
                runtime
            }
        } else {
            runtime
        };

        if let Ok(mut guard) = self.settings_cache.lock() {
            *guard = Some(EffectiveSettingsCache {
                config_stamp,
                runtime_stamp,
                pid_mask,
                state_dir: state,
                settings: resolved.clone(),
            });
        }
        Ok(resolved)
    }

    fn poll_interval(&self, status: bool) -> Duration {
        let monitor = self
            .effective_settings()
            .map(|s| s.monitor)
            .unwrap_or_default();
        Duration::from_millis(if status {
            monitor.status_interval_ms
        } else {
            monitor.metrics_interval_ms
        })
    }

    /// Executes any allowlisted native Rust control action directly in-process.
    pub fn execute_action(
        &self,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<ControlResponse, String> {
        if !is_supported_control_action(action) {
            return Err("不支持的控制操作。".into());
        }
        Ok(ag_settings::control::execute_action(
            &self.root, action, payload,
        ))
    }

    pub fn control(&self, action: Action) -> Result<CoreStatus, String> {
        self.control_detailed(&action).map_err(|err| err.message)
    }

    pub fn control_detailed(&self, action: &Action) -> Result<CoreStatus, ControlCallError> {
        let payload = match action {
            Action::SelectProxyProfile(id) => serde_json::json!({ "id": id }),
            Action::StartHotspot(Some(mode)) => serde_json::json!({ "mode": mode }),
            Action::StartHotspot(None) => serde_json::json!({}),
            Action::ResetHotspot(Some(mode)) => serde_json::json!({ "mode": mode }),
            Action::ResetHotspot(None) => serde_json::json!({}),
            Action::SetHotspotMode(mode) => serde_json::json!({ "mode": mode }),
            _ => serde_json::json!({}),
        };
        let response = self
            .execute_action(action.action_name(), payload)
            .map_err(|message| ControlCallError {
                message,
                admin_required: false,
            })?;
        if !response.ok {
            if let Some(err) = response.error {
                let admin_required = err.code == "ADMIN_REQUIRED";
                let message = if response.message.is_empty() {
                    err.message
                } else {
                    response.message
                };
                let formatted = if err.suggestion.is_empty() {
                    format!("{message}（{} · {}）", err.code, err.field)
                } else {
                    format!(
                        "{message}（{} · {}） {}",
                        err.code, err.field, err.suggestion
                    )
                };
                return Err(ControlCallError {
                    message: formatted,
                    admin_required,
                });
            }
            return Err(ControlCallError {
                message: localize_error(&response.message),
                admin_required: false,
            });
        }
        let status_value = response.status.ok_or_else(|| ControlCallError {
            message: "未收到进程状态。".to_string(),
            admin_required: false,
        })?;
        serde_json::from_value::<CoreStatus>(status_value).map_err(|_| ControlCallError {
            message: "控制状态格式异常。".to_string(),
            admin_required: false,
        })
    }

    /// Unified settings and profile backend contract invoked in-process via native Rust.
    pub fn settings_request(
        &self,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        if !is_supported_control_action(action) {
            return Err("不支持的设置操作。".into());
        }
        let response = ag_settings::control::execute_action(&self.root, action, payload);
        serde_json::to_value(response).map_err(|_| "设置响应编码异常。".to_string())
    }

    fn get<T: DeserializeOwned>(&self, route: &str) -> Result<T, String> {
        let settings = self.effective_settings()?;
        let state =
            ag_settings::owned_path(&self.root, &settings.paths.state).map_err(|e| e.message)?;
        let token = fs::read_to_string(state.join("controller.secret"))
            .map_err(|_| "无法读取专属核心的监控令牌。".to_string())?;
        let token = token.trim();
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("监控令牌无效，请停止并重新启动专属核心。".into());
        }
        let client = {
            let mut cached = self
                .client
                .lock()
                .map_err(|_| "监控客户端状态异常。".to_string())?;
            let m = &settings.monitor;
            if cached.0 != m.connect_timeout_ms || cached.1 != m.request_timeout_ms {
                *cached = (m.connect_timeout_ms, m.request_timeout_ms, local_client(m)?);
            }
            cached.2.clone()
        };
        let response = client
            .get(format!(
                "http://127.0.0.1:{}{route}",
                settings.proxy.controller_port
            ))
            .bearer_auth(token)
            .send()
            .map_err(|_| "暂时无法连接专属核心，正在等待恢复。".to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "专属核心监控接口返回 {}，请检查核心状态。",
                response.status().as_u16()
            ));
        }
        serde_json::from_reader(response).map_err(|_| "监控数据格式异常或响应超时。".into())
    }

    pub fn connections(&self) -> Result<ConnectionSnapshot, String> {
        self.get("/connections")
    }

    fn version(&self) -> Result<String, String> {
        #[derive(serde::Deserialize)]
        struct Version {
            version: String,
        }
        Ok(self.get::<Version>("/version")?.version)
    }

    pub fn probe_exit(&self) -> Result<String, String> {
        let settings = self.effective_settings()?;
        if !settings.monitor.probe_url.starts_with("https://")
            || settings.monitor.probe_url.contains('@')
            || settings.monitor.probe_url.chars().any(char::is_control)
        {
            return Err("出口探测地址必须是无凭据的 HTTPS 地址。".into());
        }
        let system = std::env::var_os("SystemRoot")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let connect = format!(
            "{:.3}",
            settings.monitor.probe_connect_timeout_ms as f64 / 1000.0
        );
        let timeout = format!("{:.3}", settings.monitor.probe_timeout_ms as f64 / 1000.0);
        let proxy = format!("127.0.0.1:{}", settings.proxy.firefox_port);
        let output = hidden_command(&system.join("System32/curl.exe"))
            .args([
                "--silent",
                "--show-error",
                "--fail",
                "--connect-timeout",
                &connect,
                "--max-time",
                &timeout,
                "--noproxy",
                "",
                "--socks5-hostname",
                &proxy,
                "--url",
                &settings.monitor.probe_url,
            ])
            .stdin(Stdio::null())
            .output()
            .map_err(|_| "无法执行代理连通性检查。".to_string())?;
        let ip = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if output.status.success() && ip.parse::<IpAddr>().is_ok() {
            Ok(ip)
        } else {
            Err("配置有效，但代理 HTTPS 请求未成功；请稍后重试。".into())
        }
    }
}

fn localize_error(message: &str) -> String {
    if message.contains("unrecorded workspace core") {
        return "专属核心缺少有效身份记录，请核对本机进程记录后处理；未接管或停止该进程。".into();
    }
    if message.contains("rollback could not finish") {
        return "代理配置切换失败，恢复也未完成；请刷新状态后检查核心，再重试。".into();
    }
    if message.contains("Previous selection and core state were restored") {
        return "代理配置切换失败，已恢复原来的选择和核心运行状态。".into();
    }
    if message.contains("Close App and isolated Firefox") {
        return "请先正常关闭 Antigravity、隔离 Firefox 与代理模式热点，再切换代理配置。".into();
    }
    if message.contains("App")
        && (message.contains("outside this controller")
            || message.contains("unmanaged")
            || message.contains("surviving children"))
    {
        "检测到未管理的 App 或仍存活的子进程，请正常关闭后重试；核心保持运行。".into()
    } else if message.contains("App component") {
        "App 固定组件缺失或已改变，请检查部署与本机组件清单后重试。".into()
    } else if message.contains("App")
        && (message.contains("debugging") || message.contains("proxy DLL"))
    {
        "App 的代理或本机调试端口未通过核对；请检查项目日志，核心保持运行。".into()
    } else if message.contains("App")
        && (message.contains("saving")
            || message.contains("closed normally")
            || message.contains("close identity"))
    {
        "App 尚未正常退出，请处理保存或确认提示；核心保持运行。".into()
    } else if message.contains("Stop managed App") {
        "请先正常关闭 Antigravity，再停止专属核心。".into()
    } else if message.contains("localization") {
        "汉化宿主未能附加，请使用重连汉化或检查 langpack.stderr.log。".into()
    } else if message.contains("App exited") {
        "Antigravity 在启动时退出，请检查 App 日志后重试。".into()
    } else if message.contains("is occupied") {
        "专属端口被其他进程占用，未更改该进程。".into()
    } else if message.contains("profile is already open") {
        "独立 profile 已在面板外打开，请先正常关闭该 Firefox。".into()
    } else if message.contains("Stop isolated Firefox") {
        "请先正常关闭隔离 Firefox，再停止专属核心。".into()
    } else if message.contains("still saving") || message.contains("could not be closed normally") {
        "Firefox 尚未完成正常退出，请处理它的窗口提示；核心继续运行。".into()
    } else if message.contains("did not open a window") {
        "Firefox 未能打开独立窗口，请检查是否有启动提示。".into()
    } else if message.contains("validation failed") {
        "配置校验失败，请点击「检查连接」或运行 --verify 查看本地诊断。".into()
    } else if message.contains("exited during startup")
        || message.contains("three loopback listeners")
    {
        "专属核心启动失败，请检查配置或端口占用。".into()
    } else if message.contains("operation is in progress") {
        "已有启停操作正在执行，请稍后重试。".into()
    } else if !message.is_empty() {
        message.to_string()
    } else {
        "操作未完成，请刷新状态后检查项目文件和进程。".into()
    }
}

pub fn spawn_worker(root: PathBuf) -> (Sender<Action>, crate::async_runtime::EventReceiver<Event>) {
    let (commands, receiver) = mpsc::channel();
    let (events, updates) = crate::async_runtime::event_channel();
    thread::spawn(move || {
        let backend = match Backend::new(root) {
            Ok(backend) => backend,
            Err(error) => {
                let _ = events.send(Event::Status(Err(error)));
                return;
            }
        };
        let mut status = CoreStatus::default();
        let mut next_status = Instant::now();
        let mut next_metrics = Instant::now();
        let mut version_pid = 0;
        loop {
            let wait = next_status
                .min(next_metrics)
                .saturating_duration_since(Instant::now());
            match receiver.recv_timeout(wait) {
                Ok(Action::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Ok(action) => {
                    let result = backend.control_detailed(&action);
                    let action_succeeded = result.is_ok();
                    let (message, error, admin_required) = match result {
                        Ok(updated) => {
                            status = updated.clone();
                            let _ = events.send(Event::Status(Ok(updated)));
                            if action == Action::Verify && status.listeners_ready {
                                match backend.probe_exit() {
                                    Ok(ip) => {
                                        (format!("配置与 HTTPS 检查通过 · 出口 {ip}"), false, false)
                                    }
                                    Err(error) => (error, true, false),
                                }
                            } else if action == Action::Verify {
                                (
                                    "配置校验通过；专属核心未启动，尚未检查外网连接。".into(),
                                    false,
                                    false,
                                )
                            } else {
                                (action.success().into(), false, false)
                            }
                        }
                        Err(err) => (err.message, true, err.admin_required),
                    };
                    if events
                        .send(Event::Finished {
                            message,
                            error,
                            admin_required,
                        })
                        .is_err()
                    {
                        return;
                    }
                    // Successful control actions already returned and emitted a fresh status;
                    // avoid firing a redundant immediate Action::Refresh in the same loop turn.
                    next_status = if action_succeeded {
                        Instant::now() + backend.poll_interval(true)
                    } else {
                        Instant::now()
                    };
                    next_metrics = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= next_status {
                match backend.control(Action::Refresh) {
                    Ok(updated) => {
                        status = updated.clone();
                        if events.send(Event::Status(Ok(updated))).is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        if events.send(Event::Status(Err(error))).is_err() {
                            return;
                        }
                    }
                }
                next_status = Instant::now() + backend.poll_interval(true);
            }
            if Instant::now() >= next_metrics {
                if status.api_ready && status.proxy_running {
                    if version_pid != status.proxy_pid
                        && let Ok(version) = backend.version()
                    {
                        version_pid = status.proxy_pid;
                        let _ = events.send(Event::Version(version));
                    }
                    if events.send(Event::Metrics(backend.connections())).is_err() {
                        return;
                    }
                }
                next_metrics += backend.poll_interval(false);
                if next_metrics <= Instant::now() {
                    next_metrics = Instant::now() + Duration::from_millis(100);
                }
            }
        }
    });
    (commands, updates)
}

#[cfg(all(test, windows))]
mod settings_contract_tests {
    use super::*;

    #[test]
    fn assert_gui_action_contract() {
        assert_eq!(ACTIONS.len(), 67);
        assert_eq!(ACTIONS[64], "DeleteUsageQuotaSnapshot");
        assert_eq!(ACTIONS[65], "SaveUiPreferences");
        assert_eq!(ACTIONS[66], "InitializeWorkspace");
    }

    #[test]
    fn native_rust_control_runs_without_scripts_and_supports_v06_proxy_and_hotspot_actions() {
        let directory = tempfile::tempdir().expect("temporary settings fixture");
        ag_settings::initialize(directory.path()).expect("valid isolated settings");
        assert!(!directory.path().join("script/gui-control.ps1").exists());
        let backend = Backend::new(directory.path().to_path_buf()).expect("fixture backend");

        let reply = backend
            .settings_request(
                "UpdateSettings",
                serde_json::json!({"key":"proxy.app_port","value":7990}),
            )
            .expect("business errors remain structured JSON");
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"]["code"], "CONFIG_INVALID");
        assert!(reply["status"].is_object());

        let status = backend
            .control(Action::Refresh)
            .expect("native Status succeeds without PowerShell scripts");
        assert_eq!(status.settings_valid, Some(true));
        assert_eq!(status.hotspot_state, "off");

        let list_proxy = backend
            .settings_request("ListProxyProfiles", serde_json::json!({}))
            .expect("ListProxyProfiles succeeds natively");
        assert_eq!(list_proxy["ok"], true);
        assert!(list_proxy["data"]["profiles"].is_array());
        assert!(list_proxy["data"]["unregistered_files"].is_array());

        let hotspot = backend
            .settings_request("GetHotspot", serde_json::json!({}))
            .expect("GetHotspot succeeds natively");
        assert_eq!(hotspot["ok"], true);
        assert_eq!(hotspot["data"]["hotspot_state"], "off");

        let mode_disabled = backend
            .settings_request("SetHotspotMode", serde_json::json!({"mode":"normal"}))
            .expect("SetHotspotMode fails closed when module disabled");
        assert_eq!(mode_disabled["ok"], false);
        assert_eq!(mode_disabled["error"]["code"], "MODULE_DISABLED");

        let enable_hs = backend
            .settings_request(
                "UpdateSettings",
                serde_json::json!({"key":"modules.hotspot","value":true}),
            )
            .expect("enable modules.hotspot");
        assert_eq!(enable_hs["ok"], true);

        let mode_ok = backend
            .settings_request("SetHotspotMode", serde_json::json!({"mode":"normal"}))
            .expect("SetHotspotMode succeeds once module enabled");
        assert_eq!(mode_ok["ok"], true);

        let mode_bad = backend
            .settings_request("SetHotspotMode", serde_json::json!({"mode":"invalid"}))
            .expect("SetHotspotMode rejects invalid mode");
        assert_eq!(mode_bad["ok"], false);
        assert_eq!(mode_bad["error"]["code"], "HOTSPOT_MODE");

        for (action, payload, expected_code) in [
            (
                "RenameProxyProfile",
                serde_json::json!({"id":"missing","name":"NewName"}),
                "PROXY_PROFILE_MISSING",
            ),
            (
                "DeleteProxyProfile",
                serde_json::json!({"id":"missing","delete_file":false}),
                "PROXY_PROFILE_MISSING",
            ),
            (
                "InspectProxyProfile",
                serde_json::json!({"id":"missing"}),
                "PROXY_PROFILE_MISSING",
            ),
            (
                "RenameProfile",
                serde_json::json!({"id":"nonexistent","new_name":"work_us"}),
                "PROFILE_MISSING",
            ),
        ] {
            let res = backend
                .settings_request(action, payload)
                .expect("allowlisted action returns structured JSON");
            assert_eq!(res["ok"], false);
            assert_eq!(res["error"]["code"], expected_code);
        }

        assert_gui_action_contract();
        assert!(!ACTIONS.contains(&"RecordUsageQuotaSnapshot"));
        assert!(ACTIONS.contains(&"GetCliIntegration"));
        assert!(ACTIONS.contains(&"SetUsageSoloWindow"));
        assert!(ACTIONS.contains(&"RunAutoUsageQuotaProbe"));
        assert!(ACTIONS.contains(&"GetUpdateState"));
        assert!(ACTIONS.contains(&"CheckAppUpdate"));
        assert!(ACTIONS.contains(&"DismissUpdateVersion"));
        assert!(ACTIONS.contains(&"GetRuntimeComponents"));
        assert!(ACTIONS.contains(&"InstallRuntimeComponent"));
        assert!(ACTIONS.contains(&"ImportRuntimeComponent"));
        assert!(ACTIONS.contains(&"VerifyRuntimeComponents"));
        assert!(ACTIONS.contains(&"ResetHotspot"));
        assert!(ACTIONS.contains(&"GetUsageDashboard"));
        assert!(ACTIONS.contains(&"GetUsageSession"));
        assert!(ACTIONS.contains(&"GetUsageLedger"));
        assert!(ACTIONS.contains(&"SetUsageActiveAccount"));
        assert!(ACTIONS.contains(&"BindUsageCurrentAccount"));
        assert!(ACTIONS.contains(&"AssignUsageStepsAccount"));
        assert!(ACTIONS.contains(&"BatchAssignUsageAccount"));
        assert!(ACTIONS.contains(&"SaveUsageSessionAnnotation"));
        assert!(ACTIONS.contains(&"RestoreUsageSessionAttribution"));
        assert!(ACTIONS.contains(&"ResetUsageLedger"));
        assert!(ACTIONS.contains(&"SetUsageQuotaSoloClaimed"));
        let reset_act = Action::ResetHotspot(Some("proxy".to_string()));
        assert_eq!(reset_act.action_name(), "ResetHotspot");
        assert_eq!(reset_act.label(), "重置受控移动热点");
        assert_eq!(reset_act.success(), "受控移动热点已重置并完成网关验真。");

        let ledger_res = backend
            .settings_request("GetUsageLedger", serde_json::json!({}))
            .expect("GetUsageLedger passes allowlist natively");
        assert_eq!(ledger_res["ok"], true);

        let update_res = backend
            .settings_request(
                "GetUpdateState",
                serde_json::json!({"current_version": env!("CARGO_PKG_VERSION")}),
            )
            .expect("GetUpdateState passes allowlist natively");
        assert_eq!(update_res["ok"], true);
        assert_eq!(
            update_res["data"]["repo"],
            "grshlogan/antigravity-grsh-launcher"
        );

        let comps_res = backend
            .settings_request("GetRuntimeComponents", serde_json::json!({}))
            .expect("GetRuntimeComponents passes allowlist natively");
        assert_eq!(comps_res["ok"], true);
        assert_eq!(comps_res["data"]["components"].as_array().unwrap().len(), 7);

        let verify_res = backend
            .settings_request("VerifyRuntimeComponents", serde_json::json!({}))
            .expect("VerifyRuntimeComponents passes allowlist natively");
        assert_eq!(verify_res["ok"], true);
        assert!(verify_res["data"]["issues"].is_array());

        let cli_res = backend
            .settings_request("GetCliIntegration", serde_json::json!({}))
            .expect("GetCliIntegration passes allowlist natively");
        assert_eq!(cli_res["ok"], true);
        let cli_info: crate::model::CliIntegrationInfo =
            serde_json::from_value(cli_res["data"].clone())
                .expect("deserialize CliIntegrationInfo");
        assert!(cli_info.app_module_enabled);
        assert!(cli_info.login_command.contains("login --no-browser"));

        assert!(
            backend
                .settings_request("EraseEverything", serde_json::json!({}))
                .is_err()
        );
    }

    #[test]
    fn effective_settings_propagates_corrupted_runtime_snapshot_error() {
        let directory = tempfile::tempdir().expect("temporary settings fixture");
        ag_settings::initialize(directory.path()).expect("valid isolated settings");
        let runtime_path = directory.path().join(".local/runtime-settings.json");
        fs::create_dir_all(runtime_path.parent().unwrap()).expect("create .local");
        fs::write(&runtime_path, "{broken-json").expect("write corrupted snapshot");

        let backend = Backend::new(directory.path().to_path_buf()).expect("fixture backend");
        let err = backend
            .effective_settings()
            .expect_err("corrupted runtime snapshot must not fail-open to config.toml");
        assert!(
            err.contains("RUNTIME_IDENTITY"),
            "expected RUNTIME_IDENTITY error, got: {err}"
        );

        fs::remove_file(&runtime_path).expect("remove corrupted snapshot");
        assert!(backend.effective_settings().is_ok());
    }

    #[test]
    fn effective_settings_caches_when_files_unchanged_and_invalidates_on_change() {
        let directory = tempfile::tempdir().expect("temporary settings fixture");
        ag_settings::initialize(directory.path()).expect("valid isolated settings");
        let backend = Backend::new(directory.path().to_path_buf()).expect("fixture backend");

        let first = backend.effective_settings().expect("first load");
        assert!(backend.settings_cache.lock().unwrap().is_some());
        let second = backend.effective_settings().expect("cached load");
        assert_eq!(first.proxy.app_port, second.proxy.app_port);

        // Mutating config.toml invalidates cache immediately on next read.
        let cfg_path = directory.path().join("config.toml");
        let raw = fs::read_to_string(&cfg_path).expect("read config.toml");
        let updated = raw.replace("app_port = 7991", "app_port = 17991");
        let updated = if updated == raw {
            raw.replace(
                &format!("app_port = {}", first.proxy.app_port),
                &format!("app_port = {}", first.proxy.app_port + 1000),
            )
        } else {
            updated
        };
        assert_ne!(updated, raw, "fixture must modify app_port");
        fs::write(&cfg_path, updated).expect("write updated config.toml");
        let reloaded = backend.effective_settings().expect("reloaded settings");
        assert_ne!(reloaded.proxy.app_port, first.proxy.app_port);
    }
}
