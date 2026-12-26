use super::{
    io,
    runtime::{Context, Kind, argument, owned_listener},
};
use crate::profile::check_profile_owner;
use crate::win32;
use crate::{
    ConfigError, Result, check_firefox_binary_fence, check_firefox_profile_fence, owned_path,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const EMBEDDED_FIREFOX_POLICIES: &str = include_str!("../../templates/firefox/policies.json");

pub(crate) fn ensure_firefox_policy(
    root: &Path,
    firefox_exe: &Path,
    firefox_port: u16,
) -> Result<PathBuf> {
    let dist_dir = firefox_exe
        .parent()
        .ok_or_else(|| ConfigError::new("FIREFOX_PATH", "firefox", "Firefox 路径没有父目录。"))?
        .join("distribution");
    crate::profile::reject_reparse(root, &dist_dir)?;
    let path = dist_dir.join("policies.json");
    crate::profile::reject_reparse(root, &path)?;
    owned_path(root, &path.to_string_lossy())?;
    let target_socks = format!("127.0.0.1:{firefox_port}");
    if !path.exists() {
        let mut template: Value =
            serde_json::from_str(EMBEDDED_FIREFOX_POLICIES).map_err(|_| {
                ConfigError::new(
                    "FIREFOX_POLICY",
                    "firefox.policy",
                    "内嵌 Firefox 策略模板无效。",
                )
            })?;
        template["policies"]["Proxy"]["SOCKSProxy"] = json!(target_socks);
        fs::create_dir_all(&dist_dir).map_err(|_| {
            ConfigError::new(
                "FIREFOX_POLICY",
                "firefox.policy",
                "无法创建 Firefox distribution 目录。",
            )
        })?;
        crate::profile::reject_reparse(root, &dist_dir)?;
        io::write_json(&path, &template)?;
    }
    let mut policy = io::read_json_required(&path)?;
    let proxy = &policy["policies"]["Proxy"];
    let prefs = &policy["policies"]["Preferences"];
    let socks = proxy["SOCKSProxy"]
        .as_str()
        .and_then(|s| s.strip_prefix("127.0.0.1:"))
        .and_then(|s| s.parse::<u16>().ok())
        .is_some_and(|port| port != 0);
    if proxy["Mode"] != "manual"
        || proxy["SOCKSVersion"] != 5
        || !socks
        || proxy["UseProxyForDNS"] != true
        || prefs["network.proxy.failover_direct"]["Value"] != false
        || prefs["network.proxy.allow_hijacking_localhost"]["Value"] != false
        || prefs["network.proxy.no_proxies_on"]["Value"] != "localhost, 127.0.0.1"
        || prefs["media.peerconnection.enabled"]["Value"] != false
        || prefs["network.dns.disableIPv6"]["Value"] != true
    {
        return Err(ConfigError::new(
            "FIREFOX_POLICY",
            "firefox.policy",
            "Firefox 的 SOCKS5、禁止直连或防泄露策略发生变化。",
        ));
    }
    if policy["policies"]["Proxy"]["SOCKSProxy"] != target_socks {
        policy["policies"]["Proxy"]["SOCKSProxy"] = json!(target_socks);
        io::write_json(&path, &policy)?;
    }
    Ok(path)
}

impl Context {
    pub(super) fn assert_firefox_module_enabled(&self) -> Result<()> {
        if !self.effective.modules.firefox {
            return Err(ConfigError::new(
                "MODULE_DISABLED",
                "modules.firefox",
                "Firefox 模块未启用。",
            ));
        }
        Ok(())
    }
    fn sync_firefox_policy(&self) -> Result<()> {
        let executable = check_firefox_binary_fence(&self.root, &self.effective.paths.firefox)?;
        ensure_firefox_policy(&self.root, &executable, self.effective.proxy.firefox_port)?;
        Ok(())
    }
    pub fn assert_selected_profile(&self) -> Result<()> {
        self.assert_settings(false)?;
        let profile = self.selected_profile().ok_or_else(|| {
            ConfigError::new(
                "PROFILE_MISSING",
                "firefox.selected_profile",
                "尚未选择已登记的配置目录。",
            )
        })?;
        check_firefox_profile_fence(&self.root, &profile.path, "firefox.profiles", false)?;
        check_profile_owner(&self.root, Path::new(&profile.path))
    }
    pub fn start_firefox(&mut self) -> Result<()> {
        self.assert_firefox_module_enabled()?;
        self.assert_selected_profile()?;
        let executable = check_firefox_binary_fence(&self.root, &self.effective.paths.firefox)?;
        let profile = self
            .selected_profile()
            .cloned()
            .ok_or_else(|| ConfigError::new("PROFILE_MISSING", "id", "所选配置目录不存在。"))?;
        let processes = self.project_processes()?;
        if let Some(existing) = self.recorded(Kind::Firefox, &processes) {
            if argument(&existing.args, "-profile")
                .is_some_and(|path| win32::same_path(Path::new(path), Path::new(&profile.path)))
            {
                return Ok(());
            }
            return Err(ConfigError::new(
                "PROFILE_IN_USE",
                "firefox",
                "另一个配置目录正在使用中。",
            ));
        }
        if !self.all_firefox(&processes).is_empty() {
            return Err(ConfigError::new(
                "FIREFOX_UNMANAGED",
                "firefox",
                "项目 Firefox 已运行但未通过归属核对。",
            ));
        }
        let core = self
            .recorded(Kind::Core, &processes)
            .ok_or_else(|| ConfigError::new("PROXY_REQUIRED", "firefox", "请先启动专用核心。"))?;
        if !owned_listener(
            &win32::listeners()?,
            self.effective.proxy.firefox_port,
            core.pid,
        ) {
            return Err(ConfigError::new(
                "PROXY_REQUIRED",
                "firefox",
                "Firefox 端口不属于受管理核心。",
            ));
        }
        self.sync_firefox_policy()?;
        let directory = executable.parent().ok_or_else(|| {
            ConfigError::new("FIREFOX_PATH", "firefox", "Firefox 路径没有父目录。")
        })?;
        let spawned = win32::spawn(
            &executable,
            &["-no-remote".into(), "-profile".into(), profile.path.clone()],
            directory,
            false,
        )?;
        let deadline =
            Instant::now() + Duration::from_millis(self.effective.lifecycle.start_timeout_ms);
        loop {
            let current = self.project_processes()?;
            let candidate = self.all_firefox(&current).into_iter().find(|p| {
                p.creation_ticks >= spawned.creation_ticks
                    && !processes.iter().any(|old| old.same_identity(p))
                    && argument(&p.args, "-profile").is_some_and(|path| {
                        win32::same_path(Path::new(path), Path::new(&profile.path))
                    })
            });
            if let Some(process) = candidate {
                self.write_identity(Kind::Firefox,&process,json!({"profile_id":profile.id,"profile_path":profile.path,"settings_revision":self.revision}))?;
                if win32::has_window(process.pid) {
                    return Ok(());
                }
            }
            if Instant::now() >= deadline {
                return Err(ConfigError::new(
                    "FIREFOX_START_TIMEOUT",
                    "firefox",
                    "Firefox 窗口尚未就绪，保留进程和核心供正常关闭。",
                ));
            }
            thread::sleep(Duration::from_millis(
                self.effective.lifecycle.retry_interval_ms,
            ));
        }
    }
    pub fn stop_firefox(&self) -> Result<()> {
        self.assert_firefox_module_enabled()?;
        self.stop_firefox_unchecked()
    }
    pub(super) fn stop_firefox_unchecked(&self) -> Result<()> {
        let processes = self.project_processes()?;
        let Some(process) = self.recorded(Kind::Firefox, &processes) else {
            if !self.all_firefox(&processes).is_empty() {
                return Err(ConfigError::new(
                    "FIREFOX_UNMANAGED",
                    "firefox",
                    "Firefox 归属不明确，未关闭未知进程。",
                ));
            }
            return self.clear_identity(Kind::Firefox);
        };
        win32::close_windows(&process)?;
        if !win32::wait(
            &process,
            Duration::from_millis(self.effective.lifecycle.stop_timeout_ms),
        )? {
            return Err(ConfigError::new(
                "FIREFOX_CLOSE_PENDING",
                "firefox",
                "Firefox 尚未正常关闭；未强杀，核心保持运行。",
            ));
        }
        for _ in 0..self.effective.lifecycle.retries {
            if self.all_firefox(&self.project_processes()?).is_empty() {
                return self.clear_identity(Kind::Firefox);
            }
            thread::sleep(Duration::from_millis(
                self.effective.lifecycle.retry_interval_ms,
            ));
        }
        Err(ConfigError::new(
            "FIREFOX_CLOSE_PENDING",
            "firefox",
            "Firefox 子进程尚未退出，保留核心和记录。",
        ))
    }
}
