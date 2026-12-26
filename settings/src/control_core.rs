use super::{
    io,
    runtime::{Context, Kind, owned_listener},
};
use crate::win32::{self, Process};
use crate::{
    ConfigError, FileDifference, IntegrityMode, ResolvedSettings, Result, RouteBinding,
    atomic_write, build_route, check_app, hash_file, owned_path, prepared_trust, scan_integrity,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

impl Context {
    pub(super) fn static_route(&self, route: &RouteBinding) -> Result<Value> {
        let core = owned_path(&self.root, &self.effective.paths.mihomo)?;
        if !core.is_file() {
            return Err(ConfigError::new(
                "COMPONENT_MISSING",
                "paths.mihomo",
                "项目核心文件不存在。",
            ));
        }
        let built = build_route(&self.root, &self.effective, route)?;
        let config = built["config_path"]
            .as_str()
            .ok_or_else(|| ConfigError::new("ROUTE_INVALID", "route", "缺少运行配置。"))?;
        let args = vec![
            "-t".into(),
            "-d".into(),
            self.effective.paths.runtime.clone(),
            "-f".into(),
            config.into(),
        ];
        if !win32::run(
            &core,
            &args,
            &self.root,
            Duration::from_millis(self.effective.lifecycle.start_timeout_ms),
        )? {
            return Err(ConfigError::new(
                "CORE_CONFIG",
                "route",
                "核心拒绝运行配置，未启动代理。",
            ));
        }
        Ok(built)
    }
    pub fn trust_files(&mut self, scope: &str) -> Result<()> {
        self.assert_settings(true)?;
        let before = scan_integrity(&self.root, &self.effective, scope)?;
        if ["routes", "all"].contains(&scope) {
            for profile in &self.effective.proxy.profiles {
                self.static_route(&self.proxy_route(profile)?)?;
            }
        }
        if ["components", "all"].contains(&scope) {
            if !self.app_components_ready() {
                return Err(ConfigError::new(
                    "COMPONENT_MISSING",
                    "app",
                    "必需的 App 或汉化组件缺失。",
                ));
            }
            check_app(&self.root, &self.effective)?;
        }
        let after = scan_integrity(&self.root, &self.effective, scope)?;
        if before.len() != after.len()
            || before.iter().zip(&after).any(|(a, b)| {
                a.path != b.path || a.current_sha256 != b.current_sha256 || a.missing != b.missing
            })
        {
            return Err(ConfigError::new(
                "TRUST_CHANGED",
                "integrity",
                "检查期间文件发生变化，未更新信任记录。",
            ));
        }
        io::write_json(
            &self.local("file-trust.json")?,
            &prepared_trust(&self.root, &after)?,
        )
    }
    pub fn integrity_guard(&mut self, scope: &str) -> Result<()> {
        let differences = scan_integrity(&self.root, &self.effective, scope)?;
        if self.effective.integrity.auto_sync
            && differences
                .iter()
                .any(|d| d.mode != IntegrityMode::Off && d.changed)
        {
            return self.trust_files(scope);
        }
        for FileDifference {
            path,
            mode,
            missing,
            changed,
            ..
        } in differences
        {
            if mode == IntegrityMode::Off || (!missing && !changed) {
                continue;
            }
            if mode == IntegrityMode::Strict {
                return Err(ConfigError::new(
                    "INTEGRITY_CHANGED",
                    "integrity",
                    "文件缺失或指纹变化，请先验证后重新信任。",
                ));
            }
            self.warnings.push(json!({"code":"INTEGRITY_CHANGED","message":"文件指纹变化，仅警告模式；尚未重新建立信任。","path":path}));
        }
        Ok(())
    }
    pub fn verify(&mut self) -> Result<()> {
        self.assert_settings(false)?;
        self.static_route(&self.saved_route()?)?;
        if !self.effective.modules.app {
            return Ok(());
        }
        if self.app_components_ready() {
            check_app(&self.root, &self.effective)?;
        } else {
            self.warnings.push(json!({"code":"OPTIONAL_COMPONENTS_MISSING","message":"未验证 App 可选组件；此项不等同外网链路验收。"}));
        }
        Ok(())
    }
    pub(super) fn assert_core_idle(&self) -> Result<()> {
        let processes = self.project_processes()?;
        if processes.iter().any(|p| {
            win32::same_path(&p.exe, Path::new(&self.effective.paths.mihomo))
                && self.hotspot_owned_pid() != Some(p.pid)
        }) {
            return Err(ConfigError::new(
                "CORE_UNMANAGED",
                "proxy",
                "项目核心已运行但未通过归属核对，请先人工正常关闭。",
            ));
        }
        let ports = &self.effective.proxy;
        if win32::listeners()?
            .iter()
            .any(|r| [ports.firefox_port, ports.app_port, ports.controller_port].contains(&r.port))
        {
            return Err(ConfigError::new(
                "PORT_OCCUPIED",
                "proxy",
                "专用端口已占用，未接管端口所属进程。",
            ));
        }
        Ok(())
    }
    fn token(&self) -> Result<String> {
        let path = self.state("controller.secret")?;
        if let Some(bytes) = io::read_bytes(&path)?
            && let Ok(token) = std::str::from_utf8(&bytes)
        {
            let token = token.trim();
            if token.len() == 64
                && token
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Ok(token.into());
            }
        }
        let token = win32::random_token()?;
        atomic_write(&path, token.as_bytes())?;
        Ok(token)
    }
    pub(super) fn spawn_core(
        &mut self,
        built: &Value,
        route: &Value,
        snapshot: bool,
    ) -> Result<Process> {
        self.assert_core_idle()?;
        let config = built["config_path"]
            .as_str()
            .ok_or_else(|| ConfigError::new("ROUTE_INVALID", "route", "运行配置不存在。"))?;
        let config = owned_path(&self.root, config)?;
        if Some(hash_file(&config)?.as_str()) != built["runtime_sha256"].as_str() {
            return Err(ConfigError::new(
                "ROUTE_CHANGED",
                "route",
                "运行配置指纹变化，未启动核心。",
            ));
        }
        for path in [
            &self.effective.paths.runtime,
            &self.effective.paths.state,
            &self.effective.paths.logs,
        ] {
            fs::create_dir_all(owned_path(&self.root, path)?)
                .map_err(|_| ConfigError::new("FILE_WRITE", "runtime", "无法建立专用运行目录。"))?;
        }
        if snapshot {
            io::write_json(
                &self.local("runtime-settings.json")?,
                &json!(ResolvedSettings {
                    settings: self.effective.clone(),
                    revision: self.revision.clone(),
                    config_path: self.root.join("config.toml")
                }),
            )?;
        }
        let token = self.token()?;
        let args = vec![
            "-d".into(),
            self.effective.paths.runtime.clone(),
            "-f".into(),
            config.to_string_lossy().into_owned(),
            "-ext-ctl".into(),
            format!("127.0.0.1:{}", self.effective.proxy.controller_port),
            "-secret".into(),
            token,
        ];
        let process = win32::spawn(
            Path::new(&self.effective.paths.mihomo),
            &args,
            &self.root,
            true,
        )?;
        let result: Result<()> = (|| {
            let mut identity = built.clone();
            identity["route_id"] = route["id"].clone();
            identity["route"] = route.clone();
            identity["ports"] = json!(self.effective.proxy);
            identity["settings_revision"] = json!(self.revision);
            self.write_identity(Kind::Core, &process, identity)?;
            let deadline =
                Instant::now() + Duration::from_millis(self.effective.lifecycle.start_timeout_ms);
            loop {
                if !win32::process(process.pid).is_some_and(|p| p.same_identity(&process)) {
                    return Err(ConfigError::new(
                        "CORE_START",
                        "proxy",
                        "核心在就绪前退出。",
                    ));
                }
                let rows = win32::listeners()?;
                let p = &self.effective.proxy;
                if [p.firefox_port, p.app_port, p.controller_port]
                    .into_iter()
                    .all(|port| owned_listener(&rows, port, process.pid))
                    && self
                        .controller(&process, p.controller_port)
                        .is_ok_and(|v| Self::controller_matches(&v, route))
                {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(ConfigError::new(
                        "CORE_START_TIMEOUT",
                        "proxy",
                        "核心未在限定时间内完成回环监听和路线核对。",
                    ));
                }
                thread::sleep(Duration::from_millis(
                    self.effective.lifecycle.retry_interval_ms,
                ));
            }
        })();
        if let Err(error) = result {
            let cleanup = (|| {
                win32::terminate(
                    &process,
                    Duration::from_millis(self.effective.lifecycle.stop_timeout_ms),
                )?;
                if self
                    .identity(Kind::Core)
                    .is_some_and(|v| v["pid"] == process.pid)
                {
                    self.clear_identity(Kind::Core)?;
                }
                Ok(())
            })();
            self.warn_on_error("CORE_ROLLBACK_FAILED", cleanup);
            return Err(error);
        }
        Ok(process)
    }
    pub fn start_proxy(&mut self) -> Result<()> {
        self.assert_settings(false)?;
        let route = self.saved_route()?;
        let descriptor = self.descriptor(&route)?;
        let processes = self.project_processes()?;
        if let Some(core) = self.recorded(Kind::Core, &processes) {
            if self
                .active_route(Some(&core))
                .is_some_and(|r| r["id"] == descriptor["id"] && r["sha256"] == descriptor["sha256"])
            {
                return Ok(());
            }
            return Err(ConfigError::new(
                "ROUTE_MISMATCH",
                "route",
                "运行路线与保存选择不同，请先停止或明确切换路线。",
            ));
        }
        self.assert_core_idle()?;
        self.integrity_guard("routes")?;
        let built = self.static_route(&route)?;
        self.spawn_core(&built, &descriptor, true)?;
        Ok(())
    }
    pub fn stop_proxy(&mut self) -> Result<()> {
        if self.proxy_hotspot_in_use()? {
            return Err(ConfigError::new(
                "HOTSPOT_IN_USE",
                "hotspot",
                "代理热点依赖主核心，请先停止热点。",
            ));
        }
        let processes = self.project_processes()?;
        if !self.all_firefox(&processes).is_empty() {
            return Err(ConfigError::new(
                "FIREFOX_RUNNING",
                "firefox",
                "请先正常关闭项目 Firefox，核心继续保留。",
            ));
        }
        if !self.all_app(&processes).is_empty() {
            return Err(ConfigError::new(
                "APP_RUNNING",
                "app",
                "请先正常关闭项目 App，核心继续保留。",
            ));
        }
        if let Some(core) = self.recorded(Kind::Core, &processes) {
            win32::terminate(
                &core,
                Duration::from_millis(self.effective.lifecycle.stop_timeout_ms),
            )
            .map_err(|_| {
                ConfigError::new(
                    "CORE_STOP_PENDING",
                    "proxy",
                    "核心退出尚未确认，保留归属记录。",
                )
            })?;
            self.clear_identity(Kind::Core)?;
        } else if processes.iter().any(|p| {
            win32::same_path(&p.exe, Path::new(&self.effective.paths.mihomo))
                && self.hotspot_owned_pid() != Some(p.pid)
        }) {
            return Err(ConfigError::new(
                "CORE_UNMANAGED",
                "proxy",
                "核心未通过归属核对，未停止未知进程。",
            ));
        }
        Ok(())
    }
    pub fn set_route(&mut self, first: &str, second: &str) -> Result<()> {
        let id = self
            .effective
            .routes
            .iter()
            .find(|r| r.first_hop == first && r.second_hop == second)
            .map(|r| r.id.clone())
            .ok_or_else(|| ConfigError::new("ROUTE_SELECTION", "route", "旧路线组合未登记。"))?;
        self.select_proxy(&id)
    }
}
