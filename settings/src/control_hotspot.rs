//! Hotspot orchestration; every machine-changing operation is behind HotspotSystem.
use super::{
    io,
    runtime::{Context, Kind, owned_listener},
};
use crate::{ConfigError, Hotspot, Result, Settings, win32};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub(crate) use crate::config::{
    HOTSPOT_FAKE_IP_RANGE, HOTSPOT_TUN_CIDR, HOTSPOT_TUN_DNS_PEER, HOTSPOT_TUN_IP, HOTSPOT_TUN_MTU,
};

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
pub(crate) struct HotspotDiagnostics {
    pub link_speed_mbps: Option<u64>,
    pub active_band: Option<String>,
    pub band_5ghz_supported: Option<bool>,
    pub recent_11004_count: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub(crate) struct Observation {
    pub state: String,
    pub clients: u32,
    pub max_clients: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub(crate) struct Environment {
    pub peerless: Option<u32>,
    pub public_timeout: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Sidecar {
    pub pid: u32,
    pub exe: PathBuf,
    pub creation_ticks: u64,
    pub config_path: PathBuf,
    pub config_sha256: String,
    pub source_guid: String,
    pub mode: String,
    pub root: PathBuf,
    pub options: Hotspot,
    pub environment: Option<Environment>,
}
#[derive(Clone)]
pub(crate) struct Plan {
    pub root: PathBuf,
    pub exe: PathBuf,
    pub runtime: PathBuf,
    pub config: PathBuf,
    pub options: Hotspot,
}
pub(crate) trait HotspotSystem: Send + Sync {
    fn is_admin(&self) -> bool;
    fn spawn(&self, plan: &Plan, commit: &dyn Fn(&Sidecar) -> Result<()>) -> Result<Sidecar>;
    fn owns(&self, child: &Sidecar) -> bool;
    fn stop_child(&self, child: &Sidecar) -> Result<()>;
    fn prepare_adapter(&self, child: &Sidecar, timeout: Duration) -> Result<String>;
    fn has_profile(&self, guid: &str) -> Result<bool>;
    fn observe(&self, guid: &str) -> Result<Observation>;
    fn capture_environment(&self) -> Result<Environment>;
    fn apply_environment(&self, child: &Sidecar) -> Result<()>;
    fn restore_environment(&self, child: &Sidecar) -> Result<()>;
    fn configure(&self, child: &Sidecar) -> Result<()>;
    fn start(&self, guid: &str, timeout: Duration) -> Result<()>;
    fn stop(&self, guid: &str, timeout: Duration) -> Result<()>;
    fn gateway_status(&self, tun_device: &str) -> Result<(bool, String)>;
    fn restart_icssvc(&self, timeout: Duration) -> Result<()>;
    fn check_icssvc_ready(&self) -> Result<()> {
        Ok(())
    }
    fn diagnostics(
        &self,
        _source_guid: Option<&str>,
        _tun_device: &str,
        _is_on: bool,
    ) -> HotspotDiagnostics {
        HotspotDiagnostics::default()
    }
}
pub(crate) fn error(code: &str, message: &str) -> ConfigError {
    ConfigError::new(code, "hotspot", message)
}
pub(crate) fn sidecar_config(settings: &Settings, options: &Hotspot, secret: &str) -> Value {
    let proxy = options.mode == "proxy";
    let nameserver = if proxy {
        "https://1.1.1.1/dns-query#RESI"
    } else {
        options.normal_dns.trim()
    };
    let dns = if proxy {
        json!({
            "enable": true,
            "listen": format!("{HOTSPOT_TUN_IP}:53"),
            "ipv6": false,
            "enhanced-mode": "fake-ip",
            // Mihomo v1.19.34 derives TUN /30 from this prefix and starts fake-ip pool at `.4` (see config.rs).
            "fake-ip-range": HOTSPOT_FAKE_IP_RANGE,
            "nameserver": [nameserver]
        })
    } else {
        json!({
            "enable": true,
            "listen": format!("{HOTSPOT_TUN_IP}:53"),
            "ipv6": false,
            "enhanced-mode": "redir-host",
            "nameserver": [nameserver]
        })
    };
    json!({
        "mode":"rule","log-level":"silent","ipv6":false,
        "allow-lan":options.enable_fallback_proxy,"bind-address":"0.0.0.0",
        "mixed-port":if options.enable_fallback_proxy{options.fallback_mixed_port}else{0},
        "external-controller":format!("127.0.0.1:{}",options.controller_port),"secret":secret,
        "tun":{"enable":true,"stack":"mixed","device":options.tun_device,"mtu":HOTSPOT_TUN_MTU,"auto-route":false,"auto-detect-interface":false,"strict-route":false,"auto-redirect":false,"inet4-address":[HOTSPOT_TUN_CIDR],"dns-hijack":["any:53"]},
        "dns":dns,
        "proxies":if proxy{json!([{"name":"RESI","type":"socks5","server":"127.0.0.1","port":settings.proxy.app_port,"udp":true}])}else{json!([])},
        "lan-allowed-ips":["127.0.0.1/8","192.168.137.0/24"],
        "rules":[if proxy{"MATCH,RESI"}else{"MATCH,DIRECT"}]
    })
}
pub(crate) fn hotspot_runtime_dir(root: &Path, state_dir: &str) -> Result<PathBuf> {
    let base = crate::owned_path(root, state_dir)?;
    let dir = crate::owned_path(root, &base.join("hotspot").to_string_lossy())?;
    crate::profile::reject_reparse(root, &dir)?;
    Ok(dir)
}
pub(crate) fn read_hotspot_record(root: &Path, state_dir: &str) -> Result<Option<Sidecar>> {
    let path = crate::owned_path(root, ".local/state/hotspot-core.identity.json")?;
    crate::profile::reject_reparse(root, &path)?;
    let Some(bytes) = io::read_bytes(&path)? else {
        return Ok(None);
    };
    let child: Sidecar = serde_json::from_slice(&bytes)
        .map_err(|_| error("HOTSPOT_IDENTITY", "热点归属记录损坏，未接管未知热点。"))?;
    let expected_config = hotspot_runtime_dir(root, state_dir)?.join("sidecar.json");
    let legacy_config = crate::owned_path(root, "proxy/runtime/hotspot/sidecar.json")
        .ok()
        .filter(|p| crate::profile::reject_reparse(root, p).is_ok());
    let config_owned = crate::owned_path(root, &child.config_path.to_string_lossy()).is_ok()
        && crate::profile::reject_reparse(root, &child.config_path).is_ok();
    let matches_config = win32::same_path(&child.config_path, &expected_config)
        || legacy_config
            .as_ref()
            .is_some_and(|legacy| win32::same_path(&child.config_path, legacy));
    if !win32::same_path(&child.root, root)
        || crate::owned_path(root, &child.exe.to_string_lossy()).is_err()
        || !config_owned
        || !matches_config
        || !["proxy", "normal"].contains(&child.mode.as_str())
        || child.mode != child.options.mode
    {
        return Err(error("HOTSPOT_IDENTITY", "热点归属记录不属于本项目边车。"));
    }
    Ok(Some(child))
}
pub(crate) fn matches_process(child: &Sidecar, process: &win32::Process) -> bool {
    child.pid == process.pid
        && child.creation_ticks == process.creation_ticks
        && win32::same_path(&child.exe, &process.exe)
        && super::runtime::argument(&process.args, "-f")
            .is_some_and(|p| win32::same_path(Path::new(p), &child.config_path))
}
impl Context {
    fn assert_hotspot_module_enabled(&self) -> Result<()> {
        if !self.effective.modules.hotspot {
            return Err(ConfigError::new(
                "MODULE_DISABLED",
                "modules.hotspot",
                "受控热点模块未启用。",
            ));
        }
        Ok(())
    }
    fn hotspot_path(&self) -> Result<PathBuf> {
        self.local("state/hotspot-core.identity.json")
    }
    fn hotspot_record(&self) -> Result<Option<Sidecar>> {
        read_hotspot_record(&self.root, &self.effective.paths.state)
    }
    fn save_hotspot(&self, child: &Sidecar) -> Result<()> {
        let mut record = child.clone();
        record.options.passphrase.clear();
        io::write_json(&self.hotspot_path()?, &json!(record))
    }
    pub fn hotspot_owned_pid(&self) -> Option<u32> {
        self.hotspot_record()
            .ok()
            .flatten()
            .filter(|c| self.hotspot_system.owns(c))
            .map(|c| c.pid)
    }
    pub fn proxy_hotspot_in_use(&self) -> Result<bool> {
        let Some(child) = self.hotspot_record()? else {
            return Ok(false);
        };
        // Preserve the source while any owned proxy-sidecar or unfinished session remains.
        Ok(child.mode == "proxy")
    }
    fn admin_hotspot(&self) -> Result<()> {
        if self.hotspot_system.is_admin() {
            Ok(())
        } else {
            Err(error("ADMIN_REQUIRED", "热点启停需要管理员权限。"))
        }
    }
    fn wait_hotspot_stable(&self, guid: &str, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.hotspot_system.observe(guid)?.state != "in_transition" {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(error(
                    "HOTSPOT_TRANSITION_BUSY",
                    "热点状态转换尚未完成，请稍后重试。",
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    fn wait_hotspot(&self, guid: &str, target: &str, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.hotspot_system.observe(guid)?.state == target {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(error(
                    "HOTSPOT_TRANSITION_BUSY",
                    "热点未在限定时间内完成状态转换。",
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    fn wait_hotspot_gateway(&self, child: &Sidecar, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if !self.hotspot_system.owns(child) {
                return Err(error("HOTSPOT_CORE_EXITED", "热点边车在网关就绪前退出。"));
            }
            let (ready, _) = self
                .hotspot_system
                .gateway_status(&child.options.tun_device)?;
            if !self.hotspot_system.owns(child) {
                return Err(error("HOTSPOT_CORE_EXITED", "热点边车在网关就绪前退出。"));
            }
            if ready {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(error(
                    "HOTSPOT_GATEWAY_NOT_READY",
                    "热点已开启广播但 192.168.137.1 网关未在 3 秒内就绪；已回滚会话，请点击重置热点。",
                ));
            }
            thread::sleep(Duration::from_millis(50).min(remaining));
        }
    }
    pub fn hotspot_status(&self) -> Value {
        let options = &self.effective.hotspot;
        let record = self.hotspot_record();
        let mut observation = Observation {
            state: "off".into(),
            ..Observation::default()
        };
        let mut issue = record.as_ref().err().cloned();
        let session_active = matches!(&record, Ok(Some(_)));
        let child = record.ok().flatten();
        if let Some(child) = &child {
            if !child.source_guid.is_empty() {
                match self.hotspot_system.observe(&child.source_guid) {
                    Ok(value) => observation = value,
                    Err(e) => {
                        observation.state = "unavailable".into();
                        issue = Some(e);
                    }
                }
            } else {
                observation.state = "in_transition".into();
            }
        }
        if issue.is_some() {
            observation.state = "unavailable".into();
        }
        let tun_device = child
            .as_ref()
            .map(|c| c.options.tun_device.as_str())
            .unwrap_or(&options.tun_device);
        let (gateway_ready, gateway_ip) = if observation.state == "on" {
            match self.hotspot_system.gateway_status(tun_device) {
                Ok(value) => value,
                Err(e) => {
                    if issue.is_none() {
                        issue = Some(e);
                    }
                    (false, String::new())
                }
            }
        } else {
            (false, String::new())
        };
        let diagnostics = if self.effective.modules.hotspot || child.is_some() {
            let guid = child
                .as_ref()
                .map(|c| c.source_guid.as_str())
                .filter(|g| !g.is_empty());
            self.hotspot_system
                .diagnostics(guid, tun_device, observation.state == "on")
        } else {
            HotspotDiagnostics::default()
        };
        let mut out = json!({"is_admin":self.hotspot_system.is_admin(),"hotspot_running":observation.state=="on", "hotspot_session_active":session_active,"hotspot_mode":child.as_ref().map(|c|c.mode.as_str()).unwrap_or(&options.mode),"hotspot_state":observation.state,"hotspot_gateway_ready":gateway_ready,"hotspot_gateway_ip":gateway_ip,"hotspot_ssid":child.as_ref().map(|c|c.options.ssid.as_str()).unwrap_or(&options.ssid),"hotspot_band":child.as_ref().map(|c|c.options.band.as_str()).unwrap_or(&options.band),"hotspot_clients":observation.clients,"hotspot_max_clients":observation.max_clients,"hotspot_tun_ready":child.as_ref().is_some_and(|c|!c.source_guid.is_empty()&&self.hotspot_system.owns(c)),"hotspot_core_pid":child.as_ref().filter(|c|self.hotspot_system.owns(c)).map(|c|c.pid).unwrap_or(0),"hotspot_fallback_enabled":child.as_ref().map(|c|c.options.enable_fallback_proxy).unwrap_or(options.enable_fallback_proxy),"hotspot_fallback_port":child.as_ref().map(|c|c.options.fallback_mixed_port).unwrap_or(options.fallback_mixed_port),"hotspot_passphrase_configured":!options.passphrase.is_empty(),"hotspot_error":issue});
        out["link_speed_mbps"] = json!(diagnostics.link_speed_mbps);
        out["active_band"] = json!(diagnostics.active_band);
        out["band_5ghz_supported"] = json!(diagnostics.band_5ghz_supported);
        out["recent_11004_count"] = json!(diagnostics.recent_11004_count);
        out
    }
    pub fn set_hotspot_mode(&mut self, mode: &str) -> Result<()> {
        self.assert_hotspot_module_enabled()?;
        self.assert_settings(true)?;
        if self.hotspot_record()?.is_some() {
            return Err(error("HOTSPOT_RUNNING", "请先停止受控热点再切换模式。"));
        }
        if !["proxy", "normal"].contains(&mode) {
            return Err(error("HOTSPOT_MODE", "热点模式仅支持 proxy 或 normal。"));
        }
        let document = crate::editing_document(&self.root, "hotspot.mode", &json!(mode))?;
        crate::atomic_write(&self.root.join("config.toml"), document.as_bytes())
    }
    pub fn start_hotspot(&mut self, mode: Option<&str>) -> Result<()> {
        self.assert_hotspot_module_enabled()?;
        self.admin_hotspot()?;
        self.assert_settings(true)?;
        if let Some(old) = self.hotspot_record()? {
            if !old.source_guid.is_empty() && self.hotspot_system.has_profile(&old.source_guid)? {
                self.wait_hotspot_stable(
                    &old.source_guid,
                    Duration::from_millis(self.effective.lifecycle.stop_timeout_ms),
                )?;
            }
            return Err(error(
                "HOTSPOT_RUNNING",
                "已有受控热点会话或待恢复记录，请先执行 StopHotspot 清理。",
            ));
        }
        let mut options = self.effective.hotspot.clone();
        if let Some(mode) = mode {
            options.mode = mode.into();
        }
        let mut settings = self.effective.clone();
        settings.hotspot = options.clone();
        settings.validate(&self.root)?;
        if options.passphrase.is_empty() {
            return Err(error(
                "HOTSPOT_PASSPHRASE_REQUIRED",
                "请先在本机配置有效的热点口令。",
            ));
        }
        if options.mode == "proxy" {
            let process = self
                .recorded_by_pid(Kind::Core)
                .ok_or_else(|| error("HOTSPOT_CORE_REQUIRED", "代理热点需要已归属的主核心。"))?;
            if !owned_listener(
                &win32::listeners()?,
                self.effective.proxy.app_port,
                process.pid,
            ) {
                return Err(error(
                    "HOTSPOT_CORE_REQUIRED",
                    "App 代理端口未由主核心就绪监听。",
                ));
            }
        }
        self.hotspot_system.check_icssvc_ready()?;
        let runtime = hotspot_runtime_dir(&self.root, &self.effective.paths.state)?;
        let config = runtime.join("sidecar.json");
        let value = sidecar_config(&self.effective, &options, &win32::random_token()?);
        crate::atomic_write(
            &config,
            &serde_json::to_vec(&value)
                .map_err(|_| error("HOTSPOT_CONFIG", "无法生成边车配置。"))?,
        )?;
        let plan = Plan {
            root: self.root.clone(),
            exe: crate::owned_path(&self.root, &self.effective.paths.mihomo)?,
            runtime,
            config,
            options,
        };
        let mut child = self
            .hotspot_system
            .spawn(&plan, &|child| self.save_hotspot(child))?;
        let result = (|| {
            self.save_hotspot(&child)?;
            let timeout = Duration::from_millis(self.effective.lifecycle.start_timeout_ms);
            let deadline = Instant::now() + timeout;
            child.source_guid = self.hotspot_system.prepare_adapter(&child, timeout)?;
            loop {
                if !self.hotspot_system.owns(&child) {
                    return Err(error(
                        "HOTSPOT_CORE_EXITED",
                        "热点边车在连接配置就绪前退出。",
                    ));
                }
                let has_profile = self.hotspot_system.has_profile(&child.source_guid)?;
                if !self.hotspot_system.owns(&child) {
                    return Err(error(
                        "HOTSPOT_CORE_EXITED",
                        "热点边车在连接配置就绪前退出。",
                    ));
                }
                if has_profile {
                    break;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(error(
                        "HOTSPOT_SOURCE_MISSING",
                        "找不到与 HotspotTUN GUID 精确匹配的连接配置；未回退到实体网卡。",
                    ));
                }
                thread::sleep(Duration::from_millis(50).min(remaining));
            }
            self.wait_hotspot(
                &child.source_guid,
                "off",
                deadline.saturating_duration_since(Instant::now()),
            )?;
            child.environment = Some(self.hotspot_system.capture_environment()?);
            self.save_hotspot(&child)?;
            self.hotspot_system.apply_environment(&child)?;
            self.hotspot_system.configure(&child)?;
            self.hotspot_system
                .start(&child.source_guid, timeout)
                .map_err(|mut err| {
                    if err.code == "HOTSPOT_START" && child.options.band == "5ghz" {
                        err.message = "Windows 拒绝在 5 GHz 频段启动热点（部分地区监管或无线网卡驱动会限制 5 GHz SoftAP）；建议切回 auto 或 2.4 GHz 频段后重试。".into();
                    }
                    err
                })?;
            self.wait_hotspot(&child.source_guid, "on", timeout)?;
            self.wait_hotspot_gateway(&child, Duration::from_millis(3000).min(timeout))?;
            Ok(())
        })();
        if let Err(primary) = result {
            let cleanup = self.cleanup_hotspot(&child);
            self.warn_on_error("HOTSPOT_ROLLBACK_FAILED", cleanup);
            return Err(primary);
        }
        Ok(())
    }
    fn cleanup_hotspot(&self, child: &Sidecar) -> Result<()> {
        let mut first = None;
        let stop = (|| {
            if !child.source_guid.is_empty()
                && self.hotspot_system.has_profile(&child.source_guid)?
            {
                let timeout = Duration::from_millis(self.effective.lifecycle.stop_timeout_ms);
                self.hotspot_system.stop(&child.source_guid, timeout)?;
                self.wait_hotspot(&child.source_guid, "off", timeout)?;
            }
            Ok(())
        })();
        let restore = if child.environment.is_some() {
            self.hotspot_system.restore_environment(child)
        } else {
            Ok(())
        };
        let stop_child = self.hotspot_system.stop_child(child);
        let remove_record = if restore.is_ok() && stop_child.is_ok() {
            io::remove_file(&self.hotspot_path()?)
        } else {
            Ok(())
        };
        for result in [stop, restore, stop_child, remove_record] {
            if let Err(error) = result
                && first.is_none()
            {
                first = Some(error);
            }
        }
        if let Some(error) = first {
            return Err(error);
        }
        Ok(())
    }
    pub fn stop_hotspot(&mut self) -> Result<()> {
        self.assert_hotspot_module_enabled()?;
        self.stop_hotspot_unchecked()
    }
    fn stop_hotspot_unchecked(&mut self) -> Result<()> {
        self.admin_hotspot()?;
        if let Some(child) = self.hotspot_record()? {
            if !child.source_guid.is_empty()
                && self.hotspot_system.has_profile(&child.source_guid)?
            {
                self.wait_hotspot_stable(
                    &child.source_guid,
                    Duration::from_millis(self.effective.lifecycle.stop_timeout_ms),
                )?;
            }
            self.cleanup_hotspot(&child)?;
        }
        Ok(())
    }
    pub fn stop_proxy_hotspot(&mut self) -> Result<()> {
        if self.proxy_hotspot_in_use()? {
            self.stop_hotspot_unchecked()?;
        }
        Ok(())
    }
    pub fn reset_hotspot(&mut self, mode: Option<&str>) -> Result<()> {
        self.assert_hotspot_module_enabled()?;
        self.admin_hotspot()?;
        self.assert_settings(true)?;
        let target_mode = mode.unwrap_or(&self.effective.hotspot.mode).to_owned();
        if !["proxy", "normal"].contains(&target_mode.as_str()) {
            return Err(error("HOTSPOT_MODE", "热点模式仅支持 proxy 或 normal。"));
        }
        if let Some(child) = self.hotspot_record()? {
            if !child.source_guid.is_empty()
                && self.hotspot_system.has_profile(&child.source_guid)?
            {
                self.wait_hotspot_stable(
                    &child.source_guid,
                    Duration::from_millis(self.effective.lifecycle.stop_timeout_ms),
                )?;
            }
            self.cleanup_hotspot(&child)?;
        }
        self.hotspot_system
            .restart_icssvc(Duration::from_secs(15))?;
        self.start_hotspot(Some(&target_mode))
    }
}

#[cfg(test)]
#[path = "hotspot_tests.rs"]
mod tests;
