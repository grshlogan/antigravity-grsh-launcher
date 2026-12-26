use super::{
    io,
    runtime::{Context, Kind, loopback, owned_listener},
};
use crate::win32::{self, Process};
use crate::{ConfigError, Result, atomic_write, check_app, owned_path};
use serde_json::{Value, json};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

impl Context {
    fn cleanup_identity_failure(
        &mut self,
        kind: Kind,
        child: &win32::ChildProcess,
        timeout_ms: u64,
    ) {
        let cleanup = child
            .terminate(Duration::from_millis(timeout_ms))
            .and_then(|()| {
                if self
                    .identity(kind)
                    .is_some_and(|value| value["pid"] == child.process.pid)
                {
                    self.clear_identity(kind)?;
                }
                Ok(())
            });
        self.warn_on_error("IDENTITY_ROLLBACK_FAILED", cleanup);
    }
    fn app_endpoint(&self, process: &Process) -> Result<Value> {
        if !win32::process(process.pid).is_some_and(|p| p.same_identity(process)) {
            return Err(ConfigError::new(
                "APP_ENDPOINT",
                "app",
                "App 进程归属已变化。",
            ));
        }
        let rows = win32::listeners()?;
        for row in rows
            .iter()
            .filter(|r| r.pid == process.pid && loopback(r.address))
            .take(32)
        {
            if !owned_listener(&rows, row.port, process.pid) {
                continue;
            }
            let Ok(value) = io::http_json(
                row.address,
                row.port,
                "/json/version",
                None,
                self.effective.langpack.connect_timeout_ms,
                self.effective.langpack.http_timeout_ms,
            ) else {
                continue;
            };
            let Some(ws) = value["webSocketDebuggerUrl"].as_str() else {
                continue;
            };
            let prefixes = [
                format!("ws://127.0.0.1:{}/devtools/browser/", row.port),
                format!("ws://[::1]:{}/devtools/browser/", row.port),
            ];
            if prefixes.iter().any(|prefix| {
                ws.strip_prefix(prefix).is_some_and(|tail| {
                    !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            }) {
                return Ok(json!({"pid":process.pid,"port":row.port,"browser_ws":ws}));
            }
        }
        Err(ConfigError::new(
            "APP_ENDPOINT",
            "app",
            "未找到归属明确的回环调试端点。",
        ))
    }
    fn sync_app_proxy(&self) -> Result<()> {
        let path = Path::new(&self.effective.paths.app)
            .parent()
            .ok_or_else(|| ConfigError::new("APP_PATH", "app", "App 路径没有父目录。"))?
            .join("config.json");
        owned_path(&self.root, &path.to_string_lossy())?;
        let mut config = io::read_json_required(&path)?;
        if config["proxy"]["type"] != "socks5"
            || config["proxy"]["host"] != "127.0.0.1"
            || config["proxy"]["port"]
                .as_u64()
                .is_none_or(|port| port == 0 || port > 65535)
        {
            return Err(ConfigError::new(
                "APP_CONFIG_UNSAFE",
                "proxy",
                "App 代理必须为回环 SOCKS5。",
            ));
        }
        if config["proxy"]["port"] != self.effective.proxy.app_port {
            config["proxy"]["port"] = json!(self.effective.proxy.app_port);
            io::write_json(&path, &config)?;
        }
        Ok(())
    }
    fn redacted_runtime_settings(&self) -> Value {
        let mut value = json!({"settings": self.effective});
        if let Some(settings) = value.get_mut("settings") {
            if let Some(hotspot) = settings.get_mut("hotspot").and_then(Value::as_object_mut) {
                let configured = hotspot
                    .remove("passphrase")
                    .and_then(|v| v.as_str().map(|s| !s.is_empty()))
                    .unwrap_or(false);
                hotspot.insert("passphrase_configured".into(), Value::Bool(configured));
            }
            for section in ["update", "bootstrap"] {
                if let Some(url) = settings
                    .get(section)
                    .and_then(|s| s.get("proxy_url"))
                    .and_then(Value::as_str)
                    .map(crate::redact_proxy_url)
                {
                    settings[section]["proxy_url"] = Value::String(url);
                }
            }
        }
        value
    }
    fn host_settings(&self, endpoint: &Value) -> Result<()> {
        io::write_json(&self.state("langpack-target.json")?, endpoint)?;
        io::write_json(
            &self.state("langpack-runtime.json")?,
            &self.redacted_runtime_settings(),
        )
    }
    pub(crate) fn sync_langpack_runtime_if_present(&self) -> Result<()> {
        let path = self.state("langpack-runtime.json")?;
        crate::profile::reject_reparse(&self.root, &path)?;
        if path.is_file() {
            io::write_json(&path, &self.redacted_runtime_settings())?;
        }
        Ok(())
    }
    pub fn start_langpack(&mut self) -> Result<()> {
        self.assert_settings(false)?;
        if !self.effective.modules.langpack || !self.effective.langpack.enabled {
            return Ok(());
        }
        let processes = self.project_processes()?;
        let app = self
            .recorded(Kind::App, &processes)
            .ok_or_else(|| ConfigError::new("APP_REQUIRED", "app", "请先启动受管理的 App。"))?;
        let endpoint = self.app_endpoint(&app)?;
        if self.recorded(Kind::Langpack, &processes).is_some() {
            return Ok(());
        }
        let host = self.host()?;
        let node = owned_path(&self.root, &self.effective.paths.node)?;
        if !host.is_file() || !node.is_file() {
            return Err(ConfigError::new(
                "COMPONENT_MISSING",
                "langpack",
                "Node 或汉化宿主不存在。",
            ));
        }
        self.host_settings(&endpoint)?;
        io::remove_file(&self.state("langpack.stop")?)?;
        io::remove_file(&self.state("langpack-status.json")?)?;
        let child = win32::spawn_retained(
            &node,
            &[
                host.to_string_lossy().into_owned(),
                "--settings".into(),
                self.state("langpack-runtime.json")?
                    .to_string_lossy()
                    .into_owned(),
            ],
            &self.root,
            true,
        )?;
        let process = child.process.clone();
        if let Err(error) = self.write_identity(Kind::Langpack, &process, json!({})) {
            self.cleanup_identity_failure(
                Kind::Langpack,
                &child,
                self.effective.langpack.stop_timeout_ms,
            );
            return Err(error);
        }
        thread::sleep(Duration::from_millis(
            self.effective.lifecycle.retry_interval_ms,
        ));
        if !win32::process(process.pid).is_some_and(|p| p.same_identity(&process)) {
            let error = ConfigError::new("LANGPACK_START", "langpack", "汉化宿主在启动期间退出。");
            let cleanup = self.clear_identity(Kind::Langpack);
            self.warn_on_error("LANGPACK_ROLLBACK_FAILED", cleanup);
            return Err(error);
        }
        Ok(())
    }
    pub fn stop_langpack(&self) -> Result<()> {
        if let Some(process) = self.recorded_by_pid(Kind::Langpack) {
            atomic_write(&self.state("langpack.stop")?, b"stop")?;
            if !win32::wait(
                &process,
                Duration::from_millis(self.effective.langpack.stop_timeout_ms),
            )? {
                win32::terminate(
                    &process,
                    Duration::from_millis(self.effective.langpack.stop_timeout_ms),
                )?;
            }
        }
        self.clear_identity(Kind::Langpack)
    }
    pub(super) fn assert_app_module_enabled(&self) -> Result<()> {
        if !self.effective.modules.app {
            return Err(ConfigError::new(
                "MODULE_DISABLED",
                "modules.app",
                "桌面端 App 模块未启用（当前为纯 CLI 模式）。",
            ));
        }
        Ok(())
    }
    pub fn start_app(&mut self) -> Result<()> {
        self.assert_app_module_enabled()?;
        self.assert_settings(false)?;
        let processes = self.project_processes()?;
        if self.recorded(Kind::App, &processes).is_some() {
            return self.start_langpack();
        }
        if !self.all_app(&processes).is_empty() {
            return Err(ConfigError::new(
                "APP_UNMANAGED",
                "app",
                "项目 App 已运行但未通过归属核对，请先正常关闭。",
            ));
        }
        self.sync_app_proxy()?;
        if !self.app_components_ready() {
            return Err(ConfigError::new(
                "COMPONENT_MISSING",
                "app",
                "App 或启用中的汉化组件缺失。",
            ));
        }
        check_app(&self.root, &self.effective)?;
        self.integrity_guard("components")?;
        let core = self
            .recorded(Kind::Core, &processes)
            .ok_or_else(|| ConfigError::new("PROXY_REQUIRED", "app", "请先启动专用核心。"))?;
        if !owned_listener(
            &win32::listeners()?,
            self.effective.proxy.app_port,
            core.pid,
        ) {
            return Err(ConfigError::new(
                "PROXY_REQUIRED",
                "app",
                "App 代理端口不属于受管理核心。",
            ));
        }
        let executable = std::path::PathBuf::from(&self.effective.paths.app);
        let directory = executable
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| ConfigError::new("APP_PATH", "app", "App 路径没有父目录。"))?;
        let mut args = vec![
            "--remote-debugging-port=0".into(),
            "--remote-debugging-address=127.0.0.1".into(),
            format!(
                "--proxy-server=socks5://127.0.0.1:{}",
                self.effective.proxy.app_port
            ),
            "--proxy-bypass-list=localhost;127.0.0.1".into(),
        ];
        let (env_owned, extra_identity) = if let Some(home) = self.ensure_portable_dirs()? {
            let user_data_dir = home.join("AppData").join("Roaming").join("Antigravity");
            args.push(format!("--user-data-dir={}", user_data_dir.display()));
            (
                self.portable_env_vars()?,
                json!({
                    "proxy_port": self.effective.proxy.app_port,
                    "settings_revision": self.revision,
                    "portable": true,
                    "user_data_dir": user_data_dir
                }),
            )
        } else {
            (
                Vec::new(),
                json!({
                    "proxy_port": self.effective.proxy.app_port,
                    "settings_revision": self.revision,
                    "portable": false
                }),
            )
        };
        let env_refs: Vec<(&str, &str)> = env_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let child =
            win32::spawn_retained_with_env(&executable, &args, &directory, false, &env_refs)?;
        let app = child.process.clone();
        if let Err(error) = self.write_identity(Kind::App, &app, extra_identity) {
            self.cleanup_identity_failure(
                Kind::App,
                &child,
                self.effective.lifecycle.stop_timeout_ms,
            );
            return Err(error);
        }
        let deadline =
            Instant::now() + Duration::from_millis(self.effective.lifecycle.start_timeout_ms);
        loop {
            if self.app_endpoint(&app).is_ok()
                && win32::module_loaded(&app, &directory.join("version.dll"))
            {
                break;
            }
            if !win32::process(app.pid).is_some_and(|p| p.same_identity(&app)) {
                return Err(ConfigError::new("APP_START", "app", "App 在就绪前退出。"));
            }
            if Instant::now() >= deadline {
                return Err(ConfigError::new(
                    "APP_START_TIMEOUT",
                    "app",
                    "未确认 App 调试端点和代理 DLL，保留进程及核心供正常关闭。",
                ));
            }
            thread::sleep(Duration::from_millis(
                self.effective.lifecycle.retry_interval_ms,
            ));
        }
        self.start_langpack()
    }
    pub fn stop_app(&mut self) -> Result<()> {
        let processes = self.project_processes()?;
        let Some(app) = self.recorded(Kind::App, &processes) else {
            if !self.all_app(&processes).is_empty() {
                return Err(ConfigError::new(
                    "APP_UNMANAGED",
                    "app",
                    "App 归属不明确，未关闭任何未知进程。",
                ));
            }
            self.stop_langpack()?;
            return self.clear_identity(Kind::App);
        };
        let endpoint = self.app_endpoint(&app)?;
        self.host_settings(&endpoint)?;
        let node = owned_path(&self.root, &self.effective.paths.node)?;
        let host = self.host()?;
        if !node.is_file() || !host.is_file() {
            return Err(ConfigError::new(
                "COMPONENT_MISSING",
                "langpack",
                "正常关闭 App 需要项目 Node 和汉化宿主。",
            ));
        }
        let args = vec![
            host.to_string_lossy().into_owned(),
            "--close".into(),
            "--settings".into(),
            self.state("langpack-runtime.json")?
                .to_string_lossy()
                .into_owned(),
        ];
        if !win32::run(
            &node,
            &args,
            &self.root,
            Duration::from_millis(self.effective.lifecycle.stop_timeout_ms),
        )? {
            return Err(ConfigError::new(
                "APP_CLOSE_PENDING",
                "app",
                "App 正常关闭请求失败，未强杀，核心保持运行。",
            ));
        }
        if !win32::wait(
            &app,
            Duration::from_millis(self.effective.lifecycle.stop_timeout_ms),
        )? {
            return Err(ConfigError::new(
                "APP_CLOSE_PENDING",
                "app",
                "App 尚未正常退出，核心保持运行。",
            ));
        }
        for _ in 0..self.effective.lifecycle.retries {
            if self.all_app(&self.project_processes()?).is_empty() {
                self.stop_langpack()?;
                self.clear_identity(Kind::App)?;
                io::remove_file(&self.state("langpack-target.json")?)?;
                return Ok(());
            }
            thread::sleep(Duration::from_millis(
                self.effective.lifecycle.retry_interval_ms,
            ));
        }
        Err(ConfigError::new(
            "APP_CLOSE_PENDING",
            "app",
            "App 子进程尚未退出，保留核心和记录。",
        ))
    }
}

#[cfg(test)]
mod keep_alive_tests {
    use super::*;
    use crate::control::io::test_support::KeepAliveServer;
    use std::net::{Ipv4Addr, TcpListener};

    #[test]
    fn app_endpoint_skips_unauthorized_keep_alive_listener() {
        let _loopback = crate::control::io::loopback_test_lock();
        let root = tempfile::tempdir().unwrap();
        crate::initialize(root.path()).unwrap();
        let mut context = Context::new(root.path()).unwrap();
        context.effective.langpack.http_timeout_ms = 3000;
        let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let second = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (first, second) =
            if first.local_addr().unwrap().port() < second.local_addr().unwrap().port() {
                (first, second)
            } else {
                (second, first)
            };
        // Win32 returns sorted listeners: the lower unauthorized port is tried first.
        let mut rejected = KeepAliveServer::new(
            first,
            vec![b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 999\r\n\r\n".to_vec()],
        );
        let port = second.local_addr().unwrap().port();
        let body = json!({"webSocketDebuggerUrl":format!("ws://127.0.0.1:{port}/devtools/browser/keep-alive-fixture")}).to_string();
        let mut devtools = KeepAliveServer::new(
            second,
            vec![
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes(),
            ],
        );
        let process = win32::process(std::process::id()).unwrap();
        let start = Instant::now();
        let result = context.app_endpoint(&process);
        let elapsed = start.elapsed();
        assert!(
            rejected.was_requested(),
            "test must exercise the unauthorized listener first"
        );
        assert!(rejected.client_disconnected());
        assert!(devtools.client_disconnected());
        assert_eq!(result.unwrap()["port"], port);
        eprintln!("app endpoint scan completed in {elapsed:?} (per-port timeout 3000 ms)");
        assert!(
            elapsed < Duration::from_millis(750),
            "scan waited for EOF: {elapsed:?}"
        );
    }
}
