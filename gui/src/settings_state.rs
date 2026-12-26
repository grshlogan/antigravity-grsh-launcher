use crate::{
    model::{CoreStatus, ProxyProfileSummary},
    state::SemanticTone,
};
use ag_settings::{IntegrityMode, Settings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

pub type SettingsDispatcher = Arc<dyn Fn(&str, Value) -> Result<Value, String> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    PathsAndPorts,
    Components,
    Monitor,
    Langpack,
    Integrity,
    FirefoxProfiles,
    ProxyProfiles,
    Hotspot,
}

impl SettingsTab {
    pub const ALL: [Self; 9] = [
        Self::General,
        Self::PathsAndPorts,
        Self::Components,
        Self::Monitor,
        Self::Langpack,
        Self::Integrity,
        Self::FirefoxProfiles,
        Self::ProxyProfiles,
        Self::Hotspot,
    ];

    pub fn visible_for(modules: &ag_settings::Modules) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|tab| match tab {
                Self::Langpack => modules.app,
                Self::FirefoxProfiles => modules.firefox,
                Self::Hotspot => modules.hotspot,
                _ => true,
            })
            .collect()
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::General => "settings-tab-general",
            Self::PathsAndPorts => "settings-tab-paths",
            Self::Components => "settings-tab-components",
            Self::Monitor => "settings-tab-monitor",
            Self::Langpack => "settings-tab-langpack",
            Self::Integrity => "settings-tab-integrity",
            Self::FirefoxProfiles => "settings-tab-firefox",
            Self::ProxyProfiles => "settings-tab-proxy-profiles",
            Self::Hotspot => "settings-tab-hotspot",
        }
    }

    pub fn accessibility_id(self) -> &'static str {
        match self {
            Self::General => "settings.tab.lifecycle",
            Self::PathsAndPorts => "settings.tab.paths",
            Self::Components => "settings.tab.components",
            Self::Monitor => "settings.tab.monitor",
            Self::Langpack => "settings.tab.langpack",
            Self::Integrity => "settings.tab.integrity",
            Self::FirefoxProfiles => "settings.tab.firefox",
            Self::ProxyProfiles => "settings.tab.proxy",
            Self::Hotspot => "settings.tab.hotspot",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "常规与生命周期",
            Self::PathsAndPorts => "路径与端口",
            Self::Components => "运行组件",
            Self::Monitor => "监控与检查",
            Self::Langpack => "汉化",
            Self::Integrity => "校验与信任",
            Self::FirefoxProfiles => "Firefox 目录",
            Self::ProxyProfiles => "代理配置",
            Self::Hotspot => "移动热点",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetPreset {
    AppAndFirefox,
    AppOnly,
    FirefoxOnly,
    CoreOnly,
}

impl TargetPreset {
    pub const ALL: [Self; 4] = [
        Self::AppAndFirefox,
        Self::AppOnly,
        Self::FirefoxOnly,
        Self::CoreOnly,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::AppAndFirefox => "target-preset-both",
            Self::AppOnly => "target-preset-app",
            Self::FirefoxOnly => "target-preset-firefox",
            Self::CoreOnly => "target-preset-core",
        }
    }

    pub fn accessibility_id(self) -> &'static str {
        match self {
            Self::AppAndFirefox => "settings.preset.both",
            Self::AppOnly => "settings.preset.app",
            Self::FirefoxOnly => "settings.preset.firefox",
            Self::CoreOnly => "settings.preset.core",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AppAndFirefox => "App + Firefox（推荐）",
            Self::AppOnly => "仅 App",
            Self::FirefoxOnly => "仅 Firefox",
            Self::CoreOnly => "仅代理核心",
        }
    }

    pub fn to_targets(self) -> Vec<String> {
        match self {
            Self::AppAndFirefox => vec!["app".into(), "firefox".into()],
            Self::AppOnly => vec!["app".into()],
            Self::FirefoxOnly => vec!["firefox".into()],
            Self::CoreOnly => Vec::new(),
        }
    }

    pub fn from_targets(targets: &[String]) -> Self {
        let has_app = targets.iter().any(|t| t == "app");
        let has_ff = targets.iter().any(|t| t == "firefox");
        match (has_app, has_ff) {
            (true, true) => Self::AppAndFirefox,
            (true, false) => Self::AppOnly,
            (false, true) => Self::FirefoxOnly,
            (false, false) => Self::CoreOnly,
        }
    }

    pub fn visible_for(modules: &ag_settings::Modules) -> Vec<Self> {
        match (modules.app, modules.firefox) {
            (true, true) => Self::ALL.to_vec(),
            (true, false) => vec![Self::AppOnly, Self::CoreOnly],
            (false, true) => vec![Self::FirefoxOnly, Self::CoreOnly],
            (false, false) => vec![Self::CoreOnly],
        }
    }

    pub fn reconcile_for(self, modules: &ag_settings::Modules) -> Self {
        let has_app = matches!(self, Self::AppAndFirefox | Self::AppOnly) && modules.app;
        let has_ff = matches!(self, Self::AppAndFirefox | Self::FirefoxOnly) && modules.firefox;
        match (has_app, has_ff) {
            (true, true) => Self::AppAndFirefox,
            (true, false) => Self::AppOnly,
            (false, true) => Self::FirefoxOnly,
            (false, false) => Self::CoreOnly,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SettingsErrorDetail {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub field: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub suggestion: String,
    #[serde(default)]
    pub is_transport: bool,
}

impl SettingsErrorDetail {
    pub fn transport(message: impl Into<String>) -> Self {
        Self {
            code: "TRANSPORT_ERROR".into(),
            field: String::new(),
            message: message.into(),
            suggestion: "请检查本地配置与控制内核状态或稍后重试，您的草稿输入已保留。".into(),
            is_transport: true,
        }
    }

    pub fn display_headline(&self) -> String {
        if self.code.is_empty() {
            "设置操作未完成".into()
        } else if self.field.is_empty() {
            format!("操作失败 · {}", self.code)
        } else {
            format!("操作失败 · {}（{}）", self.code, self.field)
        }
    }

    pub fn display_body(&self) -> String {
        if self.suggestion.is_empty() {
            self.message.clone()
        } else if self.message.is_empty() {
            self.suggestion.clone()
        } else {
            format!("{} 建议：{}", self.message, self.suggestion)
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct IntegrityFileRow {
    pub path: String,
    #[serde(default)]
    pub display_path: String,
    pub scope: String,
    pub mode: IntegrityMode,
    #[serde(default)]
    pub missing: bool,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub recorded_sha256: String,
    #[serde(default)]
    pub current_sha256: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ProfileRow {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub running: bool,
    #[serde(default = "default_true")]
    pub exists: bool,
    #[serde(default = "default_true")]
    pub owner_valid: bool,
    #[serde(default)]
    pub issue_code: String,
    #[serde(default)]
    pub issue_message: String,
}

impl ProfileRow {
    pub fn is_healthy(&self) -> bool {
        self.exists && self.owner_valid && self.issue_code.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct InspectedProxyFile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub config: String,
    #[serde(default)]
    pub abs_path: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub redacted_content: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsDraft {
    // 1. lifecycle
    pub default_targets: TargetPreset,
    pub start_timeout_ms: String,
    pub stop_timeout_ms: String,
    pub retry_interval_ms: String,
    pub retries: String,
    pub lock_timeout_ms: String,
    pub control_timeout_ms: String,
    // 2. paths & proxy
    pub firefox_port: String,
    pub app_port: String,
    pub controller_port: String,
    pub proxy_profiles_dir: String,
    pub path_mihomo: String,
    pub path_firefox: String,
    pub path_app: String,
    pub path_cli: String,
    pub path_node: String,
    pub path_runtime: String,
    pub path_state: String,
    pub path_logs: String,
    // 2b. modules & portable
    pub module_app: bool,
    pub module_hotspot: bool,
    pub module_firefox: bool,
    pub module_langpack: bool,
    pub module_usage: bool,
    pub portable_enabled: bool,
    pub portable_home_dir: String,
    pub portable_force_file_token_storage: bool,
    pub portable_preserve_dev_toolchains: bool,
    pub portable_inherit_git_config: bool,
    pub portable_cli_force_auth_code: bool,
    pub portable_restore_shell_host_home: bool,
    pub portable_host_dir_links: String,
    // 2c. update & bootstrap
    pub update_auto_check: bool,
    pub update_check_interval_hours: String,
    pub update_network_mode: String,
    pub update_proxy_url: String,
    pub update_dismissed_version: String,
    pub bootstrap_network_mode: String,
    pub bootstrap_proxy_url: String,
    // 3. monitor
    pub status_interval_ms: String,
    pub metrics_interval_ms: String,
    pub connect_timeout_ms: String,
    pub request_timeout_ms: String,
    pub probe_url: String,
    pub probe_connect_timeout_ms: String,
    pub probe_timeout_ms: String,
    // 4. langpack
    pub langpack_enabled: bool,
    pub langpack_directory: String,
    pub langpack_http_timeout_ms: String,
    pub langpack_command_timeout_ms: String,
    pub langpack_connect_timeout_ms: String,
    pub langpack_poll_interval_ms: String,
    pub langpack_heartbeat_timeout_ms: String,
    pub langpack_failure_limit: String,
    pub langpack_stop_timeout_ms: String,
    // 5. integrity
    pub integrity_routes: IntegrityMode,
    pub integrity_components: IntegrityMode,
    pub integrity_auto_sync: bool,
    // 6. firefox
    pub firefox_new_profiles_dir: String,
    // 8. hotspot (passphrase is write-only draft; baseline is always empty "")
    pub hotspot_mode: String,
    pub hotspot_normal_dns: String,
    pub hotspot_ssid: String,
    pub hotspot_passphrase: String,
    pub hotspot_band: String,
    pub hotspot_enable_fallback_proxy: bool,
    pub hotspot_fallback_mixed_port: String,
    pub hotspot_controller_port: String,
    pub hotspot_tun_device: String,
}

impl Default for SettingsDraft {
    fn default() -> Self {
        Self::from_settings(&Settings::default(), None)
    }
}

impl SettingsDraft {
    pub fn from_settings(s: &Settings, root: Option<&Path>) -> Self {
        Self {
            default_targets: TargetPreset::from_targets(&s.lifecycle.default_targets),
            start_timeout_ms: s.lifecycle.start_timeout_ms.to_string(),
            stop_timeout_ms: s.lifecycle.stop_timeout_ms.to_string(),
            retry_interval_ms: s.lifecycle.retry_interval_ms.to_string(),
            retries: s.lifecycle.retries.to_string(),
            lock_timeout_ms: s.lifecycle.lock_timeout_ms.to_string(),
            control_timeout_ms: s.lifecycle.control_timeout_ms.to_string(),

            firefox_port: s.proxy.firefox_port.to_string(),
            app_port: s.proxy.app_port.to_string(),
            controller_port: s.proxy.controller_port.to_string(),
            proxy_profiles_dir: to_project_relative(&s.proxy.profiles_dir, root),
            path_mihomo: to_project_relative(&s.paths.mihomo, root),
            path_firefox: to_project_relative(&s.paths.firefox, root),
            path_app: to_project_relative(&s.paths.app, root),
            path_cli: to_project_relative(&s.paths.cli, root),
            path_node: to_project_relative(&s.paths.node, root),
            path_runtime: to_project_relative(&s.paths.runtime, root),
            path_state: to_project_relative(&s.paths.state, root),
            path_logs: to_project_relative(&s.paths.logs, root),

            module_app: s.modules.app,
            module_hotspot: s.modules.hotspot,
            module_firefox: s.modules.firefox,
            module_langpack: s.modules.langpack,
            module_usage: s.modules.usage,
            portable_enabled: s.portable.enabled,
            portable_home_dir: to_project_relative(&s.portable.home_dir, root),
            portable_force_file_token_storage: s.portable.force_file_token_storage,
            portable_preserve_dev_toolchains: s.portable.preserve_dev_toolchains,
            portable_inherit_git_config: s.portable.inherit_git_config,
            portable_cli_force_auth_code: s.portable.cli_force_auth_code,
            portable_restore_shell_host_home: s.portable.restore_shell_host_home,
            portable_host_dir_links: json!(s.portable.host_dir_links).to_string(),

            update_auto_check: s.update.auto_check,
            update_check_interval_hours: s.update.check_interval_hours.to_string(),
            update_network_mode: normalize_network_mode(&s.update.network_mode),
            update_proxy_url: s.update.proxy_url.clone(),
            update_dismissed_version: s.update.dismissed_version.clone(),
            bootstrap_network_mode: normalize_network_mode(&s.bootstrap.network_mode),
            bootstrap_proxy_url: s.bootstrap.proxy_url.clone(),

            status_interval_ms: s.monitor.status_interval_ms.to_string(),
            metrics_interval_ms: s.monitor.metrics_interval_ms.to_string(),
            connect_timeout_ms: s.monitor.connect_timeout_ms.to_string(),
            request_timeout_ms: s.monitor.request_timeout_ms.to_string(),
            probe_url: s.monitor.probe_url.clone(),
            probe_connect_timeout_ms: s.monitor.probe_connect_timeout_ms.to_string(),
            probe_timeout_ms: s.monitor.probe_timeout_ms.to_string(),

            langpack_enabled: s.langpack.enabled,
            langpack_directory: to_project_relative(&s.langpack.directory, root),
            langpack_http_timeout_ms: s.langpack.http_timeout_ms.to_string(),
            langpack_command_timeout_ms: s.langpack.command_timeout_ms.to_string(),
            langpack_connect_timeout_ms: s.langpack.connect_timeout_ms.to_string(),
            langpack_poll_interval_ms: s.langpack.poll_interval_ms.to_string(),
            langpack_heartbeat_timeout_ms: s.langpack.heartbeat_timeout_ms.to_string(),
            langpack_failure_limit: s.langpack.failure_limit.to_string(),
            langpack_stop_timeout_ms: s.langpack.stop_timeout_ms.to_string(),

            integrity_routes: s.integrity.routes,
            integrity_components: s.integrity.components,
            integrity_auto_sync: s.integrity.auto_sync,

            firefox_new_profiles_dir: to_project_relative(&s.firefox.new_profiles_dir, root),

            hotspot_mode: if s.hotspot.mode == "normal" {
                "normal".into()
            } else {
                "proxy".into()
            },
            hotspot_normal_dns: s.hotspot.normal_dns.clone(),
            hotspot_ssid: s.hotspot.ssid.clone(),
            hotspot_passphrase: String::new(),
            hotspot_band: match s.hotspot.band.as_str() {
                "2.4ghz" => "2.4ghz".into(),
                "5ghz" => "5ghz".into(),
                _ => "auto".into(),
            },
            hotspot_enable_fallback_proxy: s.hotspot.enable_fallback_proxy,
            hotspot_fallback_mixed_port: s.hotspot.fallback_mixed_port.to_string(),
            hotspot_controller_port: s.hotspot.controller_port.to_string(),
            hotspot_tun_device: s.hotspot.tun_device.clone(),
        }
    }

    pub fn set_field(&mut self, key: &str, value: String) {
        match key {
            "lifecycle.start_timeout_ms" => self.start_timeout_ms = value,
            "lifecycle.stop_timeout_ms" => self.stop_timeout_ms = value,
            "lifecycle.retry_interval_ms" => self.retry_interval_ms = value,
            "lifecycle.retries" => self.retries = value,
            "lifecycle.lock_timeout_ms" => self.lock_timeout_ms = value,
            "lifecycle.control_timeout_ms" => self.control_timeout_ms = value,
            "proxy.firefox_port" => self.firefox_port = value,
            "proxy.app_port" => self.app_port = value,
            "proxy.controller_port" => self.controller_port = value,
            "proxy.profiles_dir" => self.proxy_profiles_dir = value,
            "paths.mihomo" => self.path_mihomo = value,
            "paths.firefox" => self.path_firefox = value,
            "paths.app" => self.path_app = value,
            "paths.cli" => self.path_cli = value,
            "paths.node" => self.path_node = value,
            "paths.runtime" => self.path_runtime = value,
            "paths.state" => self.path_state = value,
            "paths.logs" => self.path_logs = value,
            "portable.home_dir" => self.portable_home_dir = value,
            "portable.host_dir_links" => self.portable_host_dir_links = value,
            "update.check_interval_hours" => self.update_check_interval_hours = value,
            "update.proxy_url" => self.update_proxy_url = value,
            "update.dismissed_version" => self.update_dismissed_version = value,
            "bootstrap.proxy_url" => self.bootstrap_proxy_url = value,
            "monitor.status_interval_ms" => self.status_interval_ms = value,
            "monitor.metrics_interval_ms" => self.metrics_interval_ms = value,
            "monitor.connect_timeout_ms" => self.connect_timeout_ms = value,
            "monitor.request_timeout_ms" => self.request_timeout_ms = value,
            "monitor.probe_url" => self.probe_url = value,
            "monitor.probe_connect_timeout_ms" => self.probe_connect_timeout_ms = value,
            "monitor.probe_timeout_ms" => self.probe_timeout_ms = value,
            "langpack.directory" => self.langpack_directory = value,
            "langpack.http_timeout_ms" => self.langpack_http_timeout_ms = value,
            "langpack.command_timeout_ms" => self.langpack_command_timeout_ms = value,
            "langpack.connect_timeout_ms" => self.langpack_connect_timeout_ms = value,
            "langpack.poll_interval_ms" => self.langpack_poll_interval_ms = value,
            "langpack.heartbeat_timeout_ms" => self.langpack_heartbeat_timeout_ms = value,
            "langpack.failure_limit" => self.langpack_failure_limit = value,
            "langpack.stop_timeout_ms" => self.langpack_stop_timeout_ms = value,
            "firefox.new_profiles_dir" => self.firefox_new_profiles_dir = value,
            "hotspot.normal_dns" => self.hotspot_normal_dns = value,
            "hotspot.ssid" => self.hotspot_ssid = value,
            "hotspot.passphrase" => self.hotspot_passphrase = value,
            "hotspot.fallback_mixed_port" => self.hotspot_fallback_mixed_port = value,
            "hotspot.controller_port" => self.hotspot_controller_port = value,
            "hotspot.tun_device" => self.hotspot_tun_device = value,
            _ => {}
        }
    }

    pub fn get_field(&self, key: &str) -> &str {
        match key {
            "lifecycle.start_timeout_ms" => &self.start_timeout_ms,
            "lifecycle.stop_timeout_ms" => &self.stop_timeout_ms,
            "lifecycle.retry_interval_ms" => &self.retry_interval_ms,
            "lifecycle.retries" => &self.retries,
            "lifecycle.lock_timeout_ms" => &self.lock_timeout_ms,
            "lifecycle.control_timeout_ms" => &self.control_timeout_ms,
            "proxy.firefox_port" => &self.firefox_port,
            "proxy.app_port" => &self.app_port,
            "proxy.controller_port" => &self.controller_port,
            "proxy.profiles_dir" => &self.proxy_profiles_dir,
            "paths.mihomo" => &self.path_mihomo,
            "paths.firefox" => &self.path_firefox,
            "paths.app" => &self.path_app,
            "paths.cli" => &self.path_cli,
            "paths.node" => &self.path_node,
            "paths.runtime" => &self.path_runtime,
            "paths.state" => &self.path_state,
            "paths.logs" => &self.path_logs,
            "portable.home_dir" => &self.portable_home_dir,
            "portable.host_dir_links" => &self.portable_host_dir_links,
            "update.check_interval_hours" => &self.update_check_interval_hours,
            "update.proxy_url" => &self.update_proxy_url,
            "update.dismissed_version" => &self.update_dismissed_version,
            "bootstrap.proxy_url" => &self.bootstrap_proxy_url,
            "monitor.status_interval_ms" => &self.status_interval_ms,
            "monitor.metrics_interval_ms" => &self.metrics_interval_ms,
            "monitor.connect_timeout_ms" => &self.connect_timeout_ms,
            "monitor.request_timeout_ms" => &self.request_timeout_ms,
            "monitor.probe_url" => &self.probe_url,
            "monitor.probe_connect_timeout_ms" => &self.probe_connect_timeout_ms,
            "monitor.probe_timeout_ms" => &self.probe_timeout_ms,
            "langpack.directory" => &self.langpack_directory,
            "langpack.http_timeout_ms" => &self.langpack_http_timeout_ms,
            "langpack.command_timeout_ms" => &self.langpack_command_timeout_ms,
            "langpack.connect_timeout_ms" => &self.langpack_connect_timeout_ms,
            "langpack.poll_interval_ms" => &self.langpack_poll_interval_ms,
            "langpack.heartbeat_timeout_ms" => &self.langpack_heartbeat_timeout_ms,
            "langpack.failure_limit" => &self.langpack_failure_limit,
            "langpack.stop_timeout_ms" => &self.langpack_stop_timeout_ms,
            "firefox.new_profiles_dir" => &self.firefox_new_profiles_dir,
            "hotspot.normal_dns" => &self.hotspot_normal_dns,
            "hotspot.ssid" => &self.hotspot_ssid,
            "hotspot.passphrase" => &self.hotspot_passphrase,
            "hotspot.fallback_mixed_port" => &self.hotspot_fallback_mixed_port,
            "hotspot.controller_port" => &self.hotspot_controller_port,
            "hotspot.tun_device" => &self.hotspot_tun_device,
            _ => "",
        }
    }

    /// Reconcile a newly fetched baseline while keeping any keys explicitly retained
    /// (for instance, failed edits after a partial sequential save).
    pub fn apply_fresh_baseline(&mut self, fresh: &SettingsDraft, keep_keys: &[String]) {
        let preserved_scalars: Vec<(String, String)> = keep_keys
            .iter()
            .map(|k| (k.clone(), self.get_field(k).to_string()))
            .collect();
        let keep_targets = keep_keys.iter().any(|k| k == "lifecycle.default_targets");
        let keep_lp_enabled = keep_keys.iter().any(|k| k == "langpack.enabled");
        let keep_int_routes = keep_keys.iter().any(|k| k == "integrity.routes");
        let keep_int_comp = keep_keys.iter().any(|k| k == "integrity.components");
        let keep_int_auto = keep_keys.iter().any(|k| k == "integrity.auto_sync");
        let keep_hs_mode = keep_keys.iter().any(|k| k == "hotspot.mode");
        let keep_hs_band = keep_keys.iter().any(|k| k == "hotspot.band");
        let keep_hs_fb = keep_keys
            .iter()
            .any(|k| k == "hotspot.enable_fallback_proxy");
        let keep_mod_app = keep_keys.iter().any(|k| k == "modules.app");
        let keep_mod_hs = keep_keys.iter().any(|k| k == "modules.hotspot");
        let keep_mod_ff = keep_keys.iter().any(|k| k == "modules.firefox");
        let keep_mod_lp = keep_keys.iter().any(|k| k == "modules.langpack");
        let keep_mod_usage = keep_keys.iter().any(|k| k == "modules.usage");
        let keep_pt_en = keep_keys.iter().any(|k| k == "portable.enabled");
        let keep_pt_tok = keep_keys
            .iter()
            .any(|k| k == "portable.force_file_token_storage");
        let keep_pt_dev = keep_keys
            .iter()
            .any(|k| k == "portable.preserve_dev_toolchains");
        let keep_pt_git = keep_keys.iter().any(|k| k == "portable.inherit_git_config");
        let keep_pt_auth = keep_keys
            .iter()
            .any(|k| k == "portable.cli_force_auth_code");
        let keep_upd_auto = keep_keys.iter().any(|k| k == "update.auto_check");
        let keep_upd_mode = keep_keys.iter().any(|k| k == "update.network_mode");
        let keep_boot_mode = keep_keys.iter().any(|k| k == "bootstrap.network_mode");

        let old_targets = self.default_targets;
        let old_lp_enabled = self.langpack_enabled;
        let old_int_routes = self.integrity_routes;
        let old_int_comp = self.integrity_components;
        let old_int_auto = self.integrity_auto_sync;
        let old_hs_mode = self.hotspot_mode.clone();
        let old_hs_band = self.hotspot_band.clone();
        let old_hs_fb = self.hotspot_enable_fallback_proxy;
        let old_mod_app = self.module_app;
        let old_mod_hs = self.module_hotspot;
        let old_mod_ff = self.module_firefox;
        let old_mod_lp = self.module_langpack;
        let old_mod_usage = self.module_usage;
        let old_pt_en = self.portable_enabled;
        let old_pt_tok = self.portable_force_file_token_storage;
        let old_pt_dev = self.portable_preserve_dev_toolchains;
        let old_pt_git = self.portable_inherit_git_config;
        let old_pt_auth = self.portable_cli_force_auth_code;
        let old_pt_restore = self.portable_restore_shell_host_home;
        let old_upd_auto = self.update_auto_check;
        let old_upd_mode = self.update_network_mode.clone();
        let old_boot_mode = self.bootstrap_network_mode.clone();

        *self = fresh.clone();

        for (k, v) in preserved_scalars {
            if !v.is_empty() || keep_keys.contains(&k) {
                self.set_field(&k, v);
            }
        }
        if keep_targets {
            self.default_targets = old_targets;
        }
        if keep_lp_enabled {
            self.langpack_enabled = old_lp_enabled;
        }
        if keep_int_routes {
            self.integrity_routes = old_int_routes;
        }
        if keep_int_comp {
            self.integrity_components = old_int_comp;
        }
        if keep_int_auto {
            self.integrity_auto_sync = old_int_auto;
        }
        if keep_hs_mode {
            self.hotspot_mode = old_hs_mode;
        }
        if keep_hs_band {
            self.hotspot_band = old_hs_band;
        }
        if keep_hs_fb {
            self.hotspot_enable_fallback_proxy = old_hs_fb;
        }
        if keep_mod_app {
            self.module_app = old_mod_app;
        }
        if keep_mod_hs {
            self.module_hotspot = old_mod_hs;
        }
        if keep_mod_ff {
            self.module_firefox = old_mod_ff;
        }
        if keep_mod_lp {
            self.module_langpack = old_mod_lp;
        }
        if keep_mod_usage {
            self.module_usage = old_mod_usage;
        }
        if keep_pt_en {
            self.portable_enabled = old_pt_en;
        }
        if keep_pt_tok {
            self.portable_force_file_token_storage = old_pt_tok;
        }
        if keep_pt_dev {
            self.portable_preserve_dev_toolchains = old_pt_dev;
        }
        if keep_pt_git {
            self.portable_inherit_git_config = old_pt_git;
        }
        if keep_pt_auth {
            self.portable_cli_force_auth_code = old_pt_auth;
        }
        if keep_keys
            .iter()
            .any(|k| k == "portable.restore_shell_host_home")
        {
            self.portable_restore_shell_host_home = old_pt_restore;
        }
        if keep_upd_auto {
            self.update_auto_check = old_upd_auto;
        }
        if keep_upd_mode {
            self.update_network_mode = old_upd_mode;
        }
        if keep_boot_mode {
            self.bootstrap_network_mode = old_boot_mode;
        }
        if keep_mod_app || keep_mod_ff {
            self.reconcile_default_targets_for_modules();
        }
    }

    pub fn modules(&self) -> ag_settings::Modules {
        ag_settings::Modules {
            app: self.module_app,
            hotspot: self.module_hotspot,
            firefox: self.module_firefox,
            langpack: self.module_langpack,
            usage: self.module_usage,
        }
    }

    pub fn reconcile_default_targets_for_modules(&mut self) {
        let modules = self.modules();
        self.default_targets = self.default_targets.reconcile_for(&modules);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PendingEdit {
    pub key: String,
    pub value: Result<Value, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveItemResult {
    pub key: String,
    pub value_preview: String,
    pub ok: bool,
    pub error: Option<SettingsErrorDetail>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavingProgress {
    pub total: usize,
    pub completed: usize,
    pub current_key: String,
    pub results: Vec<SaveItemResult>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsBanner {
    pub tone: SemanticTone,
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub enum SettingsModal {
    CreateProfile {
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    RegisterProfile {
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    RenameProfile {
        profile_id: String,
        profile_path: String,
        was_selected: bool,
        draft_name: String,
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    DeleteProfile {
        profile_id: String,
        profile_name: String,
        profile_path: String,
        is_healthy: bool,
        delete_files: bool,
        confirm_input: String,
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    RelocateProfile {
        profile_id: String,
        profile_path: String,
        issue_message: String,
        draft_path: String,
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    RegisterProxyProfile {
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    RenameProxyProfile {
        profile_id: String,
        current_name: String,
        draft_name: String,
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    DeleteProxyProfile {
        profile_id: String,
        profile_name: String,
        profile_config: String,
        delete_file: bool,
        confirm_input: String,
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    InspectProxyProfile {
        request_seq: u64,
        profile_id: String,
        profile_name: String,
        loading: bool,
        file: Option<InspectedProxyFile>,
        error: Option<SettingsErrorDetail>,
        explorer_error: Option<String>,
    },
    IntegrityDetail {
        file: IntegrityFileRow,
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
    ImportComponent {
        component_id: String,
        display_name: String,
        target_slot: String,
        entry_rel: String,
        official_page: String,
        submitting: bool,
        error: Option<SettingsErrorDetail>,
    },
}

pub struct SettingsPageState {
    pub active_tab: SettingsTab,
    pub lifecycle_expanded: bool,
    pub langpack_expanded: bool,

    pub loaded: bool,
    pub loading: bool,
    pub validating: bool,
    pub trusting: bool,
    pub profile_busy: bool,
    pub proxy_busy: bool,
    pub saving: Option<SavingProgress>,

    pub revision: String,
    pub requested: Option<Settings>,
    pub effective: Option<Settings>,
    pub config_error: Option<SettingsErrorDetail>,
    pub transport_error: Option<SettingsErrorDetail>,
    pub pending_restart: bool,
    pub hotspot_passphrase_configured: bool,
    pub initial_modules: ag_settings::Modules,
    pub root_path: Option<PathBuf>,

    pub baseline: SettingsDraft,
    pub draft: SettingsDraft,
    pub field_errors: HashMap<String, String>,
    pub last_batch_results: Vec<SaveItemResult>,
    pub banner: Option<SettingsBanner>,

    pub integrity_files: Vec<IntegrityFileRow>,
    pub profiles: Vec<ProfileRow>,
    pub proxy_profiles: Vec<ProxyProfileSummary>,
    pub unregistered_proxy_files: Vec<String>,
    pub inspect_request_seq: u64,
    pub modal: Option<SettingsModal>,
}

impl Default for SettingsPageState {
    fn default() -> Self {
        let draft = SettingsDraft::default();
        Self {
            active_tab: SettingsTab::General,
            lifecycle_expanded: false,
            langpack_expanded: false,
            loaded: false,
            loading: false,
            validating: false,
            trusting: false,
            profile_busy: false,
            proxy_busy: false,
            saving: None,
            revision: String::new(),
            requested: None,
            effective: None,
            config_error: None,
            transport_error: None,
            pending_restart: false,
            hotspot_passphrase_configured: false,
            initial_modules: ag_settings::Modules::default(),
            root_path: None,
            baseline: draft.clone(),
            draft,
            field_errors: HashMap::new(),
            last_batch_results: Vec::new(),
            banner: None,
            integrity_files: Vec::new(),
            profiles: Vec::new(),
            proxy_profiles: Vec::new(),
            unregistered_proxy_files: Vec::new(),
            inspect_request_seq: 0,
            modal: None,
        }
    }
}

impl SettingsPageState {
    pub fn active_modules(&self) -> ag_settings::Modules {
        self.requested
            .as_ref()
            .or(self.effective.as_ref())
            .map(|s| s.modules.clone())
            .unwrap_or_else(|| self.initial_modules.clone())
    }

    pub fn ensure_active_tab_visible(&mut self) {
        let visible = SettingsTab::visible_for(&self.active_modules());
        if !visible.contains(&self.active_tab) {
            self.active_tab = SettingsTab::General;
        }
    }

    pub fn is_busy(&self) -> bool {
        self.loading
            || self.validating
            || self.trusting
            || self.profile_busy
            || self.proxy_busy
            || self.saving.is_some()
    }

    pub fn is_corrupted(&self) -> bool {
        self.config_error.is_some()
            || (self.loaded && self.requested.is_none() && self.transport_error.is_none())
    }

    pub fn is_read_blocked(&self) -> bool {
        self.is_corrupted() || self.transport_error.is_some()
    }

    pub fn pending_edits(&self) -> Vec<PendingEdit> {
        if self.is_read_blocked() || !self.loaded {
            return Vec::new();
        }
        diff_draft(&self.baseline, &self.draft)
    }

    pub fn dirty_keys(&self) -> Vec<String> {
        self.pending_edits().into_iter().map(|e| e.key).collect()
    }

    pub fn is_dirty(&self) -> bool {
        !self.pending_edits().is_empty()
    }

    pub fn is_field_dirty(&self, key: &str) -> bool {
        self.pending_edits().iter().any(|e| e.key == key)
    }

    pub fn can_save(&self) -> bool {
        self.loaded && !self.is_busy() && !self.is_read_blocked() && self.is_dirty()
    }

    pub fn can_reload(&self) -> bool {
        !self.is_busy()
    }

    pub fn can_validate(&self) -> bool {
        !self.is_busy()
    }

    pub fn can_trust(&self) -> bool {
        self.loaded && !self.is_busy() && !self.is_read_blocked()
    }

    pub fn firefox_in_use(&self, status: &CoreStatus) -> bool {
        status.firefox_running
            || status.unrecorded_firefox
            || self.profiles.iter().any(|p| p.running)
    }

    pub fn can_select_profile(&self, status: &CoreStatus, profile_id: &str) -> bool {
        if !self.loaded || self.is_busy() || self.is_read_blocked() || self.firefox_in_use(status) {
            return false;
        }
        self.profiles
            .iter()
            .any(|p| p.id == profile_id && !p.selected && p.is_healthy())
    }

    pub fn can_manage_profiles(&self, status: &CoreStatus) -> bool {
        self.loaded && !self.is_busy() && !self.is_read_blocked() && !self.firefox_in_use(status)
    }

    pub fn can_rename_profile(&self, status: &CoreStatus, profile: &ProfileRow) -> bool {
        self.can_manage_profiles(status) && profile.is_healthy()
    }

    pub fn can_delete_profile(&self, status: &CoreStatus, _profile: &ProfileRow) -> bool {
        self.can_manage_profiles(status)
    }

    pub fn can_relocate_profile(&self, status: &CoreStatus, _profile: &ProfileRow) -> bool {
        self.can_manage_profiles(status)
    }

    pub fn can_manage_proxy_profiles(&self) -> bool {
        self.loaded && !self.is_busy() && !self.is_read_blocked()
    }

    pub fn can_select_proxy_profile(
        &self,
        status: &CoreStatus,
        profile: &ProxyProfileSummary,
    ) -> bool {
        let proxy_hotspot_blocking = status.hotspot_mode != "normal"
            && (status.hotspot_session_active
                || status.hotspot_running
                || status.hotspot_state == "in_transition"
                || status.hotspot_core_pid > 0);
        self.can_manage_proxy_profiles()
            && profile.valid
            && !profile.selected
            && !status.app_running
            && !status.firefox_running
            && !proxy_hotspot_blocking
    }

    pub fn can_delete_proxy_profile(&self, profile: &ProxyProfileSummary) -> bool {
        self.can_manage_proxy_profiles() && !profile.active
    }

    pub fn can_inspect_proxy_profile(&self, profile: &ProxyProfileSummary) -> bool {
        self.can_manage_proxy_profiles() && profile.exists
    }

    /// Applies an async `InspectProxyProfile` response only when the currently open inspect modal
    /// still matches both `expected_seq` and `expected_id`, preventing stale out-of-order overwrites.
    pub fn apply_inspect_proxy_response(
        &mut self,
        expected_seq: u64,
        expected_id: &str,
        res: Result<Value, String>,
    ) -> bool {
        let Some(SettingsModal::InspectProxyProfile {
            request_seq,
            profile_id: open_id,
            loading,
            file,
            error,
            ..
        }) = self.modal.as_mut()
        else {
            return false;
        };
        if *request_seq != expected_seq || open_id != expected_id {
            return false;
        }
        *loading = false;
        match parse_envelope(res) {
            ParsedEnvelope::Ok { data, .. } => {
                match serde_json::from_value::<InspectedProxyFile>(data) {
                    Ok(parsed) => {
                        *file = Some(parsed);
                        *error = None;
                    }
                    Err(_) => {
                        *error = Some(SettingsErrorDetail {
                            code: "INSPECT_PARSE".into(),
                            field: "data".into(),
                            message: "无法解析脱敏预览响应。".into(),
                            suggestion: "请刷新列表后重试。".into(),
                            is_transport: false,
                        });
                    }
                }
            }
            ParsedEnvelope::BusinessError { error: err, .. } => {
                *error = Some(err);
            }
            ParsedEnvelope::TransportError(msg) => {
                *error = Some(SettingsErrorDetail::transport(msg));
            }
        }
        true
    }

    pub fn changed_integrity_count(&self) -> usize {
        self.integrity_files
            .iter()
            .filter(|f| f.changed || f.missing)
            .count()
    }

    pub fn has_nonblocking_integrity_warning(&self) -> bool {
        self.integrity_files
            .iter()
            .any(|f| (f.changed || f.missing) && matches!(f.mode, IntegrityMode::Warn))
    }

    pub fn has_strict_integrity_block(&self) -> bool {
        self.integrity_files
            .iter()
            .any(|f| (f.changed || f.missing) && matches!(f.mode, IntegrityMode::Strict))
    }

    pub fn effective_pending_restart(&self, status: &CoreStatus) -> bool {
        if self.loaded {
            self.pending_restart
        } else {
            status.settings_pending_restart
        }
    }

    pub fn has_redacted_proxy_credentials(&self, key: &str) -> bool {
        match key {
            "update.proxy_url" => is_redacted_proxy_url(&self.baseline.update_proxy_url),
            "bootstrap.proxy_url" => is_redacted_proxy_url(&self.baseline.bootstrap_proxy_url),
            _ => false,
        }
    }

    pub fn header_badge(&self, status: &CoreStatus) -> (SemanticTone, String) {
        if self.loading {
            return (SemanticTone::Neutral, "正在读取配置…".into());
        }
        if let Some(progress) = &self.saving {
            return (
                SemanticTone::Info,
                format!("保存中 ({}/{})…", progress.completed, progress.total),
            );
        }
        if self.transport_error.is_some() {
            return (SemanticTone::Danger, "读取失败 · 通信异常".into());
        }
        if self.is_corrupted() {
            let code = self
                .config_error
                .as_ref()
                .map(|e| e.code.as_str())
                .filter(|c| !c.is_empty())
                .unwrap_or("CONFIG_PARSE");
            return (SemanticTone::Danger, format!("配置损坏 · {code}"));
        }
        if !self.field_errors.is_empty() {
            return (
                SemanticTone::Danger,
                format!("{} 项字段错误", self.field_errors.len()),
            );
        }
        let dirty_count = self.pending_edits().len();
        let pending_restart = self.effective_pending_restart(status);
        if pending_restart && dirty_count > 0 {
            return (
                SemanticTone::Warning,
                format!("待重启生效 · {dirty_count} 项未保存"),
            );
        }
        if pending_restart {
            return (SemanticTone::Warning, "存在待重启生效项".into());
        }
        if dirty_count > 0 {
            return (SemanticTone::Warning, format!("{dirty_count} 项未保存"));
        }
        if self.has_strict_integrity_block() {
            return (SemanticTone::Danger, "严格校验需处理".into());
        }
        if self.has_nonblocking_integrity_warning() {
            return (
                SemanticTone::Warning,
                format!("{} 份文件待核对", self.changed_integrity_count()),
            );
        }
        if self.loaded {
            let short_rev = short_hash(&self.revision);
            if short_rev.is_empty() {
                (SemanticTone::Success, "配置正常".into())
            } else {
                (SemanticTone::Success, format!("配置正常 · {short_rev}"))
            }
        } else {
            (SemanticTone::Neutral, "等待加载".into())
        }
    }

    pub fn live_banner_announcement(&self) -> Option<(bool, String)> {
        if let Some(err) = &self.config_error {
            let headline = if err.code.is_empty() {
                "配置损坏".to_string()
            } else {
                format!("配置损坏 · {}", err.code)
            };
            return Some((true, format!("{headline}：{}", err.display_body())));
        }
        if let Some(banner) = &self.banner {
            let assertive = matches!(banner.tone, SemanticTone::Danger);
            let summary = if banner.detail.is_empty() {
                banner.title.clone()
            } else {
                format!("{}：{}", banner.title, banner.detail)
            };
            return Some((assertive, summary));
        }
        None
    }

    pub fn reset_draft(&mut self) {
        self.draft = self.baseline.clone();
        self.field_errors.clear();
        self.last_batch_results.clear();
        self.banner = Some(SettingsBanner {
            tone: SemanticTone::Info,
            title: "已还原草稿".into(),
            detail: "所有未保存更改已恢复为当前已保存值。".into(),
        });
    }

    pub fn apply_get_settings_reply(
        &mut self,
        reply: Result<Value, String>,
        preserve_keys: &[String],
        root: Option<&Path>,
    ) {
        self.loading = false;
        self.loaded = true;
        if let Some(r) = root {
            self.root_path = Some(r.to_path_buf());
        }
        let root_ref = self.root_path.as_deref();
        match parse_envelope(reply) {
            ParsedEnvelope::Ok { data, .. } => {
                self.transport_error = None;
                self.pending_restart = data["pending_restart"].as_bool().unwrap_or(false);
                self.config_error = parse_optional_error(&data["error"]);
                if preserve_keys.is_empty() && self.config_error.is_none() {
                    self.banner = None;
                }
                let (eff_settings, eff_pass_configured) =
                    parse_redacted_settings(&data["effective"]);
                self.effective = eff_settings;
                if let Some(configured) = eff_pass_configured {
                    self.hotspot_passphrase_configured = configured;
                }

                if let Some(req_obj) = data.get("requested").filter(|v| v.is_object()) {
                    self.revision = req_obj["revision"].as_str().unwrap_or_default().to_string();
                    let (req_settings, req_pass_configured) =
                        parse_redacted_settings(&req_obj["settings"]);
                    if let Some(configured) = req_pass_configured {
                        self.hotspot_passphrase_configured = configured;
                    }
                    if let Some(settings) = req_settings {
                        self.requested = Some(settings.clone());
                        let fresh = SettingsDraft::from_settings(&settings, root_ref);
                        self.baseline = fresh.clone();
                        if preserve_keys.is_empty() {
                            self.draft = fresh;
                        } else {
                            self.draft.apply_fresh_baseline(&fresh, preserve_keys);
                        }
                    } else {
                        self.requested = None;
                    }
                } else {
                    self.requested = None;
                    if let Some(eff) = &self.effective {
                        let eff_draft = SettingsDraft::from_settings(eff, root_ref);
                        self.baseline = eff_draft.clone();
                        if preserve_keys.is_empty() {
                            self.draft = eff_draft;
                        }
                    }
                }
            }
            ParsedEnvelope::BusinessError { error, .. } => {
                self.transport_error = None;
                self.config_error = Some(error.clone());
                self.banner = Some(SettingsBanner {
                    tone: SemanticTone::Danger,
                    title: error.display_headline(),
                    detail: error.display_body(),
                });
            }
            ParsedEnvelope::TransportError(msg) => {
                let err = SettingsErrorDetail::transport(msg);
                self.transport_error = Some(err.clone());
                self.banner = Some(SettingsBanner {
                    tone: SemanticTone::Danger,
                    title: "读取设置失败（控制内核调用异常）".into(),
                    detail: err.display_body(),
                });
            }
        }
        self.initial_modules = self.active_modules();
        self.ensure_active_tab_visible();
    }

    pub fn apply_integrity_reply(&mut self, reply: Result<Value, String>) {
        if let ParsedEnvelope::Ok { data, .. } = parse_envelope(reply) {
            let root = self.root_path.as_deref();
            self.integrity_files = parse_integrity_rows(&data, root);
        }
    }

    pub fn apply_profiles_reply(&mut self, reply: Result<Value, String>) {
        if let ParsedEnvelope::Ok { data, .. } = parse_envelope(reply) {
            let root = self.root_path.as_deref();
            self.profiles = parse_profile_rows(&data, root);
        }
    }

    pub fn apply_proxy_profiles_reply(&mut self, reply: Result<Value, String>) {
        if let ParsedEnvelope::Ok { data, .. } = parse_envelope(reply) {
            let root = self.root_path.as_deref();
            if let Some(arr) = data.get("profiles").and_then(Value::as_array) {
                self.proxy_profiles = arr
                    .iter()
                    .filter_map(|item| {
                        let mut row =
                            serde_json::from_value::<ProxyProfileSummary>(item.clone()).ok()?;
                        row.config = to_project_relative(&row.config, root);
                        Some(row)
                    })
                    .collect();
            }
            if let Some(arr) = data.get("unregistered_files").and_then(Value::as_array) {
                self.unregistered_proxy_files = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| to_project_relative(s, root)))
                    .collect();
            }
        }
    }

    pub fn effective_port_str(&self, key: &str) -> Option<String> {
        let eff = self.effective.as_ref()?;
        match key {
            "proxy.firefox_port" => Some(eff.proxy.firefox_port.to_string()),
            "proxy.app_port" => Some(eff.proxy.app_port.to_string()),
            "proxy.controller_port" => Some(eff.proxy.controller_port.to_string()),
            "hotspot.controller_port" => Some(eff.hotspot.controller_port.to_string()),
            "hotspot.fallback_mixed_port" => Some(eff.hotspot.fallback_mixed_port.to_string()),
            _ => None,
        }
    }

    pub fn effective_path_str(&self, key: &str) -> Option<String> {
        let eff = self.effective.as_ref()?;
        let root = self.root_path.as_deref();
        let raw = match key {
            "paths.mihomo" => &eff.paths.mihomo,
            "paths.firefox" => &eff.paths.firefox,
            "paths.app" => &eff.paths.app,
            "paths.cli" => &eff.paths.cli,
            "paths.node" => &eff.paths.node,
            "paths.runtime" => &eff.paths.runtime,
            "paths.state" => &eff.paths.state,
            "paths.logs" => &eff.paths.logs,
            "portable.home_dir" => &eff.portable.home_dir,
            "langpack.directory" => &eff.langpack.directory,
            "proxy.profiles_dir" => &eff.proxy.profiles_dir,
            _ => return None,
        };
        Some(to_project_relative(raw, root))
    }
}

/// Parses `Settings` JSON after stripping backend-injected redaction fields such as
/// `hotspot.passphrase_configured` (which `ag_settings::Hotspot` rejects via `deny_unknown_fields`).
pub fn parse_redacted_settings(raw: &Value) -> (Option<Settings>, Option<bool>) {
    if !raw.is_object() {
        return (None, None);
    }
    let mut cleaned = raw.clone();
    let mut passphrase_configured = None;
    if let Some(hotspot) = cleaned.get_mut("hotspot").and_then(Value::as_object_mut)
        && let Some(val) = hotspot.remove("passphrase_configured")
    {
        passphrase_configured = val.as_bool();
    }
    let parsed = serde_json::from_value::<Settings>(cleaned).ok();
    (parsed, passphrase_configured)
}

pub enum ParsedEnvelope {
    Ok {
        message: String,
        data: Value,
        status: Option<CoreStatus>,
    },
    BusinessError {
        error: SettingsErrorDetail,
        status: Option<CoreStatus>,
    },
    TransportError(String),
}

pub fn parse_envelope(reply: Result<Value, String>) -> ParsedEnvelope {
    match reply {
        Err(err) => ParsedEnvelope::TransportError(err),
        Ok(val) => {
            let status = val
                .get("status")
                .filter(|v| v.is_object())
                .and_then(|v| serde_json::from_value::<CoreStatus>(v.clone()).ok());
            if val["ok"].as_bool() == Some(true) {
                ParsedEnvelope::Ok {
                    message: val["message"].as_str().unwrap_or_default().to_string(),
                    data: val["data"].clone(),
                    status,
                }
            } else {
                let mut detail =
                    parse_optional_error(&val["error"]).unwrap_or(SettingsErrorDetail {
                        code: "SETTINGS_ERROR".into(),
                        field: String::new(),
                        message: val["message"]
                            .as_str()
                            .unwrap_or("设置操作未完成。")
                            .to_string(),
                        suggestion: String::new(),
                        is_transport: false,
                    });
                if detail.message.is_empty() {
                    detail.message = val["message"]
                        .as_str()
                        .unwrap_or("设置操作未完成。")
                        .to_string();
                }
                ParsedEnvelope::BusinessError {
                    error: detail,
                    status,
                }
            }
        }
    }
}

fn parse_optional_error(val: &Value) -> Option<SettingsErrorDetail> {
    if !val.is_object() {
        return None;
    }
    let code = val["code"].as_str().unwrap_or_default().to_string();
    let field = val["field"].as_str().unwrap_or_default().to_string();
    let message = val["message"].as_str().unwrap_or_default().to_string();
    let suggestion = val["suggestion"].as_str().unwrap_or_default().to_string();
    if code.is_empty() && message.is_empty() {
        return None;
    }
    Some(SettingsErrorDetail {
        code,
        field,
        message,
        suggestion,
        is_transport: false,
    })
}

fn parse_integrity_rows(data: &Value, root: Option<&Path>) -> Vec<IntegrityFileRow> {
    let items: Vec<Value> = if let Some(arr) = data.as_array() {
        arr.clone()
    } else if data.is_object() {
        vec![data.clone()]
    } else {
        Vec::new()
    };
    items
        .into_iter()
        .filter_map(|item| {
            let mut row = serde_json::from_value::<IntegrityFileRow>(item).ok()?;
            row.display_path = to_project_relative(&row.path, root);
            Some(row)
        })
        .collect()
}

fn parse_profile_rows(data: &Value, root: Option<&Path>) -> Vec<ProfileRow> {
    let items: Vec<Value> = if let Some(arr) = data.as_array() {
        arr.clone()
    } else if data.is_object() {
        vec![data.clone()]
    } else {
        Vec::new()
    };
    items
        .into_iter()
        .filter_map(|item| {
            let mut row = serde_json::from_value::<ProfileRow>(item).ok()?;
            row.path = to_project_relative(&row.path, root);
            Some(row)
        })
        .collect()
}

pub fn to_project_relative(raw: &str, root: Option<&Path>) -> String {
    let clean = raw.replace('\\', "/");
    if let Some(root) = root {
        let root_str = root.to_string_lossy().replace('\\', "/");
        let root_prefix = format!("{}/", root_str.trim_end_matches('/'));
        let prefix_len = root_prefix.len();
        if clean.len() > prefix_len
            && clean.is_char_boundary(prefix_len)
            && clean
                .get(..prefix_len)
                .is_some_and(|head| head.eq_ignore_ascii_case(&root_prefix))
            && let Some(rest) = clean.get(prefix_len..)
        {
            return rest.to_string();
        }
    }
    clean
}

pub fn short_hash(hash: &str) -> String {
    let h = hash.trim();
    if h.is_empty() {
        return String::new();
    }
    let char_count = h.chars().count();
    if char_count <= 14 {
        return h.to_string();
    }
    let head: String = h.chars().take(8).collect();
    let tail: String = h.chars().skip(char_count - 4).collect();
    format!("{head}…{tail}")
}

pub fn delete_confirmation_matches(
    profile_id: &str,
    delete_files: bool,
    confirm_input: &str,
) -> bool {
    if !delete_files {
        return true;
    }
    confirm_input == profile_id
}

pub fn is_windows_reserved_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && (b'1'..=b'9').contains(&upper.as_bytes()[3]))
}

/// Real-time client validation aligned with `ag_settings::id_valid`.
pub fn validate_profile_rename_name(
    old_id: &str,
    candidate: &str,
    profiles: &[ProfileRow],
) -> Result<String, String> {
    if candidate.is_empty() {
        return Err("请输入新目录名（1–64 位 ASCII 字母、数字、-、_）。".into());
    }
    if candidate.chars().any(char::is_whitespace) {
        return Err("目录名不能包含空格或空白字符，仅支持 ASCII 字母、数字、-、_。".into());
    }
    if !candidate
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(
            "仅支持 ASCII 字母、数字、连字符（-）和下划线（_），禁止中文、点号、路径分隔符及其他符号。"
                .into(),
        );
    }
    if candidate.len() > 64 {
        return Err("目录名长度不能超过 64 个字符。".into());
    }
    if is_windows_reserved_device_name(candidate) {
        return Err(format!(
            "「{}」是 Windows 保留设备名（CON/PRN/AUX/NUL/COM1–9/LPT1–9），禁止作为配置目录名。",
            candidate.to_ascii_uppercase()
        ));
    }
    if !ag_settings::id_valid(candidate) {
        return Err(
            "新目录名不符合命名规则（仅支持 1–64 位 ASCII 字母、数字、-、_，且不能是 Windows 保留设备名）。"
                .into(),
        );
    }
    if candidate.eq_ignore_ascii_case(old_id) {
        return Err("新目录名与当前配置 ID 相同（或仅大小写不同），尚未发生变化。".into());
    }
    if profiles
        .iter()
        .any(|p| !p.id.eq_ignore_ascii_case(old_id) && p.id.eq_ignore_ascii_case(candidate))
    {
        return Err(format!(
            "目录名「{candidate}」与已有配置目录重名（忽略大小写），请换一个名称。"
        ));
    }
    Ok(candidate.to_string())
}

pub fn suggest_proxy_profile_id(rel_path: &str, existing: &[ProxyProfileSummary]) -> String {
    let stem = Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("profile");
    let mut base: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    base = base.trim_matches('_').to_string();
    if base.is_empty() || is_windows_reserved_device_name(&base) {
        base = "proxy_profile".to_string();
    }
    base.truncate(56);
    if !existing.iter().any(|p| p.id.eq_ignore_ascii_case(&base)) && ag_settings::id_valid(&base) {
        return base;
    }
    for n in 2..=99 {
        let candidate = format!("{base}_{n}");
        if !existing
            .iter()
            .any(|p| p.id.eq_ignore_ascii_case(&candidate))
            && ag_settings::id_valid(&candidate)
        {
            return candidate;
        }
    }
    "proxy_profile".to_string()
}

pub fn preview_renamed_path(old_path: &str, new_name: &str) -> String {
    let clean = old_path.replace('\\', "/");
    let trimmed = clean.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() => format!("{parent}/{new_name}"),
        _ => new_name.to_string(),
    }
}

pub fn integrity_mode_str(mode: IntegrityMode) -> &'static str {
    match mode {
        IntegrityMode::Off => "off",
        IntegrityMode::Warn => "warn",
        IntegrityMode::Strict => "strict",
    }
}

pub fn normalize_network_mode(raw: &str) -> String {
    match raw.trim() {
        "proxy_only" => "proxy_only".into(),
        "direct" => "direct".into(),
        _ => "auto".into(),
    }
}

pub fn is_redacted_proxy_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let authority_str = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority_end = authority_str
        .find(['/', '?', '#'])
        .unwrap_or(authority_str.len());
    let authority = &authority_str[..authority_end];
    authority
        .rsplit_once('@')
        .is_some_and(|(userinfo, _)| userinfo == "***" || userinfo.ends_with(":***"))
}

pub fn redact_proxy_url_for_preview(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("://") {
        return ag_settings::redact_proxy_url(trimmed);
    }
    let authority_end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
    let authority = &trimmed[..authority_end];
    let suffix = &trimmed[authority_end..];
    if let Some((_, hostport)) = authority.rsplit_once('@') {
        format!("***@{hostport}{suffix}")
    } else {
        trimmed.to_string()
    }
}

pub fn save_value_preview(key: &str, value: &Value) -> String {
    if key == "hotspot.passphrase" {
        return "••••••••".to_string();
    }
    if matches!(key, "update.proxy_url" | "bootstrap.proxy_url")
        && let Some(raw) = value.as_str()
    {
        return redact_proxy_url_for_preview(raw);
    }
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn parse_host_dir_links(raw: &str) -> Result<Vec<String>, String> {
    let names = serde_json::from_str::<Vec<String>>(raw).map_err(|_| {
        r#"请输入目录名的 JSON 数组，例如 [".dev-tools"]；用 [] 清空。"#.to_string()
    })?;
    ag_settings::portable_shell::validate_host_dir_links(&names).map_err(|error| error.message)?;
    if names.iter().any(|name| {
        let stem = name.split('.').next().unwrap_or_default().trim_end();
        name.ends_with('.') || is_windows_reserved_device_name(stem)
    }) {
        return Err("不能使用末尾带点的名称或 Windows 保留设备名。".into());
    }
    Ok(names)
}

pub fn diff_draft(base: &SettingsDraft, draft: &SettingsDraft) -> Vec<PendingEdit> {
    let mut edits = Vec::new();

    if draft.default_targets != base.default_targets {
        edits.push(PendingEdit {
            key: "lifecycle.default_targets".into(),
            value: Ok(json!(draft.default_targets.to_targets())),
        });
    }

    // u64 numeric fields
    let u64_fields = [
        (
            "lifecycle.start_timeout_ms",
            &base.start_timeout_ms,
            &draft.start_timeout_ms,
        ),
        (
            "lifecycle.stop_timeout_ms",
            &base.stop_timeout_ms,
            &draft.stop_timeout_ms,
        ),
        (
            "lifecycle.retry_interval_ms",
            &base.retry_interval_ms,
            &draft.retry_interval_ms,
        ),
        ("lifecycle.retries", &base.retries, &draft.retries),
        (
            "lifecycle.lock_timeout_ms",
            &base.lock_timeout_ms,
            &draft.lock_timeout_ms,
        ),
        (
            "lifecycle.control_timeout_ms",
            &base.control_timeout_ms,
            &draft.control_timeout_ms,
        ),
        (
            "monitor.status_interval_ms",
            &base.status_interval_ms,
            &draft.status_interval_ms,
        ),
        (
            "monitor.metrics_interval_ms",
            &base.metrics_interval_ms,
            &draft.metrics_interval_ms,
        ),
        (
            "monitor.connect_timeout_ms",
            &base.connect_timeout_ms,
            &draft.connect_timeout_ms,
        ),
        (
            "monitor.request_timeout_ms",
            &base.request_timeout_ms,
            &draft.request_timeout_ms,
        ),
        (
            "monitor.probe_connect_timeout_ms",
            &base.probe_connect_timeout_ms,
            &draft.probe_connect_timeout_ms,
        ),
        (
            "monitor.probe_timeout_ms",
            &base.probe_timeout_ms,
            &draft.probe_timeout_ms,
        ),
        (
            "langpack.http_timeout_ms",
            &base.langpack_http_timeout_ms,
            &draft.langpack_http_timeout_ms,
        ),
        (
            "langpack.command_timeout_ms",
            &base.langpack_command_timeout_ms,
            &draft.langpack_command_timeout_ms,
        ),
        (
            "langpack.connect_timeout_ms",
            &base.langpack_connect_timeout_ms,
            &draft.langpack_connect_timeout_ms,
        ),
        (
            "langpack.poll_interval_ms",
            &base.langpack_poll_interval_ms,
            &draft.langpack_poll_interval_ms,
        ),
        (
            "langpack.heartbeat_timeout_ms",
            &base.langpack_heartbeat_timeout_ms,
            &draft.langpack_heartbeat_timeout_ms,
        ),
        (
            "langpack.failure_limit",
            &base.langpack_failure_limit,
            &draft.langpack_failure_limit,
        ),
        (
            "langpack.stop_timeout_ms",
            &base.langpack_stop_timeout_ms,
            &draft.langpack_stop_timeout_ms,
        ),
    ];
    for (key, b, d) in u64_fields {
        if b.trim() != d.trim() {
            let parsed = d
                .trim()
                .parse::<u64>()
                .map(|n| json!(n))
                .map_err(|_| "请输入有效的非负整数。".to_string());
            edits.push(PendingEdit {
                key: key.into(),
                value: parsed,
            });
        }
    }

    // u16 port fields
    let port_fields = [
        (
            "proxy.firefox_port",
            &base.firefox_port,
            &draft.firefox_port,
        ),
        ("proxy.app_port", &base.app_port, &draft.app_port),
        (
            "proxy.controller_port",
            &base.controller_port,
            &draft.controller_port,
        ),
        (
            "hotspot.fallback_mixed_port",
            &base.hotspot_fallback_mixed_port,
            &draft.hotspot_fallback_mixed_port,
        ),
        (
            "hotspot.controller_port",
            &base.hotspot_controller_port,
            &draft.hotspot_controller_port,
        ),
    ];
    for (key, b, d) in port_fields {
        if b.trim() != d.trim() {
            let parsed = d
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|n| *n >= 1024)
                .map(|n| json!(n))
                .ok_or_else(|| "请输入 1024–65535 范围内的整数端口。".to_string());
            edits.push(PendingEdit {
                key: key.into(),
                value: parsed,
            });
        }
    }

    // String fields
    let str_fields = [
        ("paths.mihomo", &base.path_mihomo, &draft.path_mihomo),
        ("paths.firefox", &base.path_firefox, &draft.path_firefox),
        ("paths.app", &base.path_app, &draft.path_app),
        ("paths.cli", &base.path_cli, &draft.path_cli),
        ("paths.node", &base.path_node, &draft.path_node),
        ("paths.runtime", &base.path_runtime, &draft.path_runtime),
        ("paths.state", &base.path_state, &draft.path_state),
        ("paths.logs", &base.path_logs, &draft.path_logs),
        (
            "portable.home_dir",
            &base.portable_home_dir,
            &draft.portable_home_dir,
        ),
        (
            "update.dismissed_version",
            &base.update_dismissed_version,
            &draft.update_dismissed_version,
        ),
        (
            "proxy.profiles_dir",
            &base.proxy_profiles_dir,
            &draft.proxy_profiles_dir,
        ),
        ("monitor.probe_url", &base.probe_url, &draft.probe_url),
        (
            "langpack.directory",
            &base.langpack_directory,
            &draft.langpack_directory,
        ),
        (
            "firefox.new_profiles_dir",
            &base.firefox_new_profiles_dir,
            &draft.firefox_new_profiles_dir,
        ),
        ("hotspot.ssid", &base.hotspot_ssid, &draft.hotspot_ssid),
        (
            "hotspot.tun_device",
            &base.hotspot_tun_device,
            &draft.hotspot_tun_device,
        ),
    ];
    for (key, b, d) in str_fields {
        if b.trim() != d.trim() {
            edits.push(PendingEdit {
                key: key.into(),
                value: Ok(json!(d.trim())),
            });
        }
    }

    // Normal hotspot upstream DNS: validate non-empty, no whitespace/control chars, no '@'.
    let dns_raw = &draft.hotspot_normal_dns;
    let dns_trimmed = dns_raw.trim();
    if base.hotspot_normal_dns.trim() != dns_trimmed || dns_raw.chars().any(char::is_control) {
        let value = if dns_trimmed.is_empty() {
            Err(
                "正常热点上游 DNS 不能为空，请填写 IP（可带端口）、system 或受支持的 DNS URI。"
                    .to_string(),
            )
        } else if dns_raw.chars().any(char::is_control)
            || dns_trimmed.chars().any(char::is_whitespace)
            || dns_trimmed.contains('@')
        {
            Err("正常热点上游 DNS 不能包含空白字符、控制字符或 @。".to_string())
        } else {
            Ok(json!(dns_trimmed))
        };
        edits.push(PendingEdit {
            key: "hotspot.normal_dns".into(),
            value,
        });
    }

    // Write-only hotspot passphrase: only submitted when user explicitly enters a new value.
    if !draft.hotspot_passphrase.is_empty() {
        let p = &draft.hotspot_passphrase;
        let value = if !(8..=63).contains(&p.len()) || !p.bytes().all(|b| (32..=126).contains(&b)) {
            Err("热点口令须为 8–63 位可见 ASCII 字符。".to_string())
        } else {
            Ok(json!(p))
        };
        edits.push(PendingEdit {
            key: "hotspot.passphrase".into(),
            value,
        });
    }

    if draft.hotspot_mode != base.hotspot_mode {
        edits.push(PendingEdit {
            key: "hotspot.mode".into(),
            value: Ok(json!(draft.hotspot_mode)),
        });
    }
    if draft.hotspot_band != base.hotspot_band {
        edits.push(PendingEdit {
            key: "hotspot.band".into(),
            value: Ok(json!(draft.hotspot_band)),
        });
    }
    if draft.hotspot_enable_fallback_proxy != base.hotspot_enable_fallback_proxy {
        edits.push(PendingEdit {
            key: "hotspot.enable_fallback_proxy".into(),
            value: Ok(json!(draft.hotspot_enable_fallback_proxy)),
        });
    }

    if draft.langpack_enabled != base.langpack_enabled {
        edits.push(PendingEdit {
            key: "langpack.enabled".into(),
            value: Ok(json!(draft.langpack_enabled)),
        });
    }
    if draft.integrity_routes != base.integrity_routes {
        edits.push(PendingEdit {
            key: "integrity.routes".into(),
            value: Ok(json!(integrity_mode_str(draft.integrity_routes))),
        });
    }
    if draft.integrity_components != base.integrity_components {
        edits.push(PendingEdit {
            key: "integrity.components".into(),
            value: Ok(json!(integrity_mode_str(draft.integrity_components))),
        });
    }
    if draft.integrity_auto_sync != base.integrity_auto_sync {
        edits.push(PendingEdit {
            key: "integrity.auto_sync".into(),
            value: Ok(json!(draft.integrity_auto_sync)),
        });
    }

    for (key, b, d) in [
        ("modules.app", base.module_app, draft.module_app),
        ("modules.hotspot", base.module_hotspot, draft.module_hotspot),
        ("modules.firefox", base.module_firefox, draft.module_firefox),
        (
            "modules.langpack",
            base.module_langpack,
            draft.module_langpack,
        ),
        ("modules.usage", base.module_usage, draft.module_usage),
        (
            "portable.restore_shell_host_home",
            base.portable_restore_shell_host_home,
            draft.portable_restore_shell_host_home,
        ),
        (
            "portable.enabled",
            base.portable_enabled,
            draft.portable_enabled,
        ),
        (
            "portable.force_file_token_storage",
            base.portable_force_file_token_storage,
            draft.portable_force_file_token_storage,
        ),
        (
            "portable.preserve_dev_toolchains",
            base.portable_preserve_dev_toolchains,
            draft.portable_preserve_dev_toolchains,
        ),
        (
            "portable.inherit_git_config",
            base.portable_inherit_git_config,
            draft.portable_inherit_git_config,
        ),
        (
            "portable.cli_force_auth_code",
            base.portable_cli_force_auth_code,
            draft.portable_cli_force_auth_code,
        ),
        (
            "update.auto_check",
            base.update_auto_check,
            draft.update_auto_check,
        ),
    ] {
        if d != b {
            edits.push(PendingEdit {
                key: key.into(),
                value: Ok(json!(d)),
            });
        }
    }

    if base.portable_host_dir_links != draft.portable_host_dir_links {
        let value = parse_host_dir_links(&draft.portable_host_dir_links);
        if value.is_err() || value != parse_host_dir_links(&base.portable_host_dir_links) {
            edits.push(PendingEdit {
                key: "portable.host_dir_links".into(),
                value: value.map(|links| json!(links)),
            });
        }
    }

    if base.update_check_interval_hours.trim() != draft.update_check_interval_hours.trim() {
        let parsed = draft
            .update_check_interval_hours
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|h| (1..=168).contains(h))
            .map(|h| json!(h))
            .ok_or_else(|| "请输入 1–168 小时之间的整数。".to_string());
        edits.push(PendingEdit {
            key: "update.check_interval_hours".into(),
            value: parsed,
        });
    }

    for (key, b, d) in [
        (
            "update.network_mode",
            &base.update_network_mode,
            &draft.update_network_mode,
        ),
        (
            "bootstrap.network_mode",
            &base.bootstrap_network_mode,
            &draft.bootstrap_network_mode,
        ),
    ] {
        if b.trim() != d.trim() {
            let trimmed = d.trim();
            let value = if matches!(trimmed, "auto" | "proxy_only" | "direct") {
                Ok(json!(trimmed))
            } else {
                Err("网络模式仅支持 auto、proxy_only 或 direct。".to_string())
            };
            edits.push(PendingEdit {
                key: key.into(),
                value,
            });
        }
    }

    for (key, b, d) in [
        (
            "update.proxy_url",
            &base.update_proxy_url,
            &draft.update_proxy_url,
        ),
        (
            "bootstrap.proxy_url",
            &base.bootstrap_proxy_url,
            &draft.bootstrap_proxy_url,
        ),
    ] {
        if b.trim() != d.trim() {
            let trimmed = d.trim();
            let value = if is_redacted_proxy_url(trimmed) {
                Err("检测到已脱敏凭据占位符（***@）；修改含凭据的代理地址请重新输入完整地址，或删除 ***@ 改用无认证代理。".to_string())
            } else if ag_settings::valid_proxy_url(trimmed) {
                Ok(json!(trimmed))
            } else {
                Err("代理地址须为空或合法的 http/https/socks5/socks5h URL。".to_string())
            };
            edits.push(PendingEdit {
                key: key.into(),
                value,
            });
        }
    }

    edits
}

pub fn map_error_field_to_keys(field: &str, attempted_key: &str) -> Vec<String> {
    let mut keys = Vec::new();
    if !field.is_empty() {
        keys.push(field.to_string());
    }
    if !attempted_key.is_empty() && !keys.iter().any(|k| k == attempted_key) {
        keys.push(attempted_key.to_string());
    }
    keys
}

pub fn group_error_summary(results: &[SaveItemResult]) -> BTreeMap<&'static str, usize> {
    let mut map = BTreeMap::new();
    let ok = results.iter().filter(|r| r.ok).count();
    let fail = results.len() - ok;
    map.insert("ok", ok);
    map.insert("fail", fail);
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_detects_single_key_changes_hotspot_and_passphrase_redaction() {
        let base = SettingsDraft::default();
        let mut draft = base.clone();
        draft.firefox_port = "7995".into();
        draft.metrics_interval_ms = "abc".into();
        draft.integrity_routes = IntegrityMode::Strict;
        draft.hotspot_mode = "normal".into();
        draft.hotspot_passphrase = "short".into();

        let edits = diff_draft(&base, &draft);
        assert_eq!(edits.len(), 5);
        assert_eq!(
            edits
                .iter()
                .find(|e| e.key == "proxy.firefox_port")
                .unwrap()
                .value,
            Ok(json!(7995))
        );
        assert!(
            edits
                .iter()
                .find(|e| e.key == "monitor.metrics_interval_ms")
                .unwrap()
                .value
                .is_err()
        );
        assert!(
            edits
                .iter()
                .find(|e| e.key == "hotspot.passphrase")
                .unwrap()
                .value
                .is_err()
        );
        assert_eq!(
            edits
                .iter()
                .find(|e| e.key == "hotspot.mode")
                .unwrap()
                .value,
            Ok(json!("normal"))
        );

        // Valid passphrase produces masked preview so secrets never leak to UI results/logs.
        draft.hotspot_passphrase = "ValidPass123!".into();
        let edits2 = diff_draft(&base, &draft);
        let pass = edits2
            .iter()
            .find(|e| e.key == "hotspot.passphrase")
            .unwrap();
        assert_eq!(pass.value, Ok(json!("ValidPass123!")));
        assert_eq!(
            save_value_preview("hotspot.passphrase", pass.value.as_ref().unwrap()),
            "••••••••"
        );
    }

    #[test]
    fn redacted_get_settings_with_passphrase_configured_parses_cleanly() {
        let mut settings_json = serde_json::to_value(Settings::default()).unwrap();
        let hs = settings_json["hotspot"].as_object_mut().unwrap();
        hs.remove("passphrase");
        hs.insert("passphrase_configured".into(), json!(true));

        let mut st = SettingsPageState::default();
        st.apply_get_settings_reply(
            Ok(json!({
                "ok": true,
                "message": "设置已读取。",
                "data": {
                    "requested": { "settings": settings_json, "revision": "rev_abc" },
                    "effective": settings_json,
                    "error": null,
                    "pending_restart": false
                }
            })),
            &[],
            None,
        );
        assert!(!st.is_corrupted());
        assert!(st.requested.is_some());
        assert!(st.hotspot_passphrase_configured);
        assert!(st.draft.hotspot_passphrase.is_empty());
    }

    #[test]
    fn first_load_transport_error_is_not_misclassified_as_config_corrupted() {
        let mut st = SettingsPageState::default();
        st.apply_get_settings_reply(Err("ipc timeout".into()), &[], None);
        assert!(!st.is_corrupted());
        assert!(st.is_read_blocked());
        assert!(st.transport_error.is_some());
        let (_, badge) = st.header_badge(&CoreStatus::default());
        assert!(badge.contains("通信异常"));
    }

    #[test]
    fn parse_envelope_distinguishes_business_and_transport_errors() {
        let biz = parse_envelope(Ok(json!({
            "ok": false,
            "message": "port conflict",
            "error": {
                "code": "CONFIG_INVALID",
                "field": "proxy.app_port",
                "suggestion": "pick distinct port"
            }
        })));
        match biz {
            ParsedEnvelope::BusinessError { error, .. } => {
                assert_eq!(error.code, "CONFIG_INVALID");
                assert_eq!(error.field, "proxy.app_port");
                assert!(!error.is_transport);
            }
            _ => panic!("expected BusinessError"),
        }

        let transport = parse_envelope(Err("ipc timeout".into()));
        assert!(matches!(transport, ParsedEnvelope::TransportError(m) if m == "ipc timeout"));
    }

    #[test]
    fn corrupted_config_preserves_effective_snapshot_and_blocks_save() {
        let mut st = SettingsPageState::default();
        let eff = Settings::default();
        st.apply_get_settings_reply(
            Ok(json!({
                "ok": true,
                "message": "ok",
                "data": {
                    "requested": null,
                    "effective": eff,
                    "error": {
                        "code": "CONFIG_PARSE",
                        "field": "config.toml",
                        "message": "TOML syntax error line 14",
                        "suggestion": "fix config.toml"
                    },
                    "pending_restart": false
                }
            })),
            &[],
            None,
        );
        assert!(st.is_corrupted());
        assert!(!st.can_save());
        assert!(st.can_reload());
        assert!(st.effective.is_some());
    }

    #[test]
    fn partial_save_reload_preserves_failed_draft_input() {
        let mut st = SettingsPageState::default();
        let mut settings = Settings::default();
        st.apply_get_settings_reply(
            Ok(json!({
                "ok": true,
                "data": {
                    "requested": {"settings": settings, "revision": "rev1"},
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            &[],
            None,
        );
        st.draft.metrics_interval_ms = "2000".into();
        st.draft.app_port = "7990".into();

        settings.monitor.metrics_interval_ms = 2000;
        st.apply_get_settings_reply(
            Ok(json!({
                "ok": true,
                "data": {
                    "requested": {"settings": settings, "revision": "rev2"},
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            &["proxy.app_port".into()],
            None,
        );
        assert_eq!(st.draft.metrics_interval_ms, "2000");
        assert_eq!(st.baseline.metrics_interval_ms, "2000");
        assert_eq!(st.draft.app_port, "7990");
        assert_eq!(st.baseline.app_port, "7991");
        assert_eq!(st.dirty_keys(), vec!["proxy.app_port".to_string()]);
    }

    #[test]
    fn utf8_paths_and_non_ascii_hashes_never_panic() {
        let root = Path::new("C:/Tools/antigravity-launcher");
        let mid_utf8 = format!("{}中文路径.yaml", "a".repeat(18));
        assert!(!mid_utf8.is_char_boundary(19));
        assert_eq!(to_project_relative(&mid_utf8, Some(root)), mid_utf8);

        let cn_root = Path::new(r"E:\项目\工作区");
        assert_eq!(
            to_project_relative(r"E:\项目\工作区\proxy\主线配置.yaml", Some(cn_root)),
            "proxy/主线配置.yaml"
        );

        let cn_hash = "校验摘要一二三四五六七八九十甲乙丙丁";
        assert_eq!(short_hash(cn_hash), "校验摘要一二三四…甲乙丙丁");
        assert_eq!(
            short_hash("0123456789abcdef0123456789abcdef"),
            "01234567…cdef"
        );
        assert_eq!(short_hash("短标签"), "短标签");
    }

    #[test]
    fn profile_rename_and_proxy_id_suggestion_rules() {
        let profiles = vec![
            ProfileRow {
                id: "default".into(),
                name: "默认配置".into(),
                path: "data/firefox-profiles/default".into(),
                selected: true,
                running: false,
                exists: true,
                owner_valid: true,
                issue_code: String::new(),
                issue_message: String::new(),
            },
            ProfileRow {
                id: "work-b".into(),
                name: "work-b".into(),
                path: "data/firefox-profiles/work-b".into(),
                selected: false,
                running: false,
                exists: true,
                owner_valid: true,
                issue_code: String::new(),
                issue_message: String::new(),
            },
        ];
        assert_eq!(
            validate_profile_rename_name("work-b", "work_us-01", &profiles),
            Ok("work_us-01".into())
        );
        assert!(validate_profile_rename_name("work-b", "CON", &profiles).is_err());
        assert!(validate_profile_rename_name("work-b", "中文", &profiles).is_err());
        assert!(delete_confirmation_matches("backup_node", false, ""));
        assert!(delete_confirmation_matches(
            "backup_node",
            true,
            "backup_node"
        ));
        assert!(!delete_confirmation_matches(
            "backup_node",
            true,
            "BACKUP_NODE"
        ));

        let existing = vec![ProxyProfileSummary {
            id: "tokyo-lab".into(),
            ..Default::default()
        }];
        assert_eq!(
            suggest_proxy_profile_id("proxy/tokyo-lab.yaml", &existing),
            "tokyo-lab_2"
        );
        assert_eq!(
            suggest_proxy_profile_id("proxy/CON.yaml", &existing),
            "proxy_profile"
        );
    }

    #[test]
    fn port_draft_validation_enforces_1024_to_65535_bounds() {
        let base = SettingsDraft::default();
        let mut draft = base.clone();
        draft.firefox_port = "80".into();
        draft.app_port = "1023".into();
        draft.controller_port = "0".into();
        draft.hotspot_fallback_mixed_port = "1024".into();
        draft.hotspot_controller_port = "65535".into();

        let edits = diff_draft(&base, &draft);
        let find = |k: &str| {
            edits
                .iter()
                .find(|e| e.key == k)
                .expect("expected pending edit")
                .value
                .clone()
        };
        assert!(find("proxy.firefox_port").is_err());
        assert!(find("proxy.app_port").is_err());
        assert!(find("proxy.controller_port").is_err());
        assert_eq!(find("hotspot.fallback_mixed_port"), Ok(json!(1024)));
        assert_eq!(find("hotspot.controller_port"), Ok(json!(65535)));
    }

    #[test]
    fn can_select_proxy_profile_blocked_by_residual_hotspot_session() {
        let st = SettingsPageState {
            loaded: true,
            requested: Some(ag_settings::Settings::default()),
            ..Default::default()
        };
        let profile = ProxyProfileSummary {
            id: "backup_node".into(),
            valid: true,
            selected: false,
            ..Default::default()
        };
        let mut status = CoreStatus {
            hotspot_mode: "proxy".into(),
            hotspot_session_active: true,
            hotspot_running: false,
            hotspot_core_pid: 0,
            hotspot_state: "unavailable".into(),
            ..Default::default()
        };
        assert!(!st.can_select_proxy_profile(&status, &profile));

        status.hotspot_mode = "normal".into();
        assert!(st.can_select_proxy_profile(&status, &profile));
    }

    #[test]
    fn apply_inspect_proxy_response_ignores_stale_profile_and_sequence() {
        let mut st = SettingsPageState {
            modal: Some(SettingsModal::InspectProxyProfile {
                request_seq: 2,
                profile_id: "backup_node".into(),
                profile_name: "备用节点配置".into(),
                loading: true,
                file: None,
                error: None,
                explorer_error: None,
            }),
            ..Default::default()
        };

        let fresh_reply = Ok(json!({
            "ok": true,
            "data": {
                "id": "backup_node",
                "name": "备用节点配置",
                "config": "data/proxy/backup.yaml",
                "abs_path": "C:/Tools/antigravity-launcher/data/proxy/backup.yaml",
                "bytes": 34,
                "sha256": "bbbb",
                "redacted_content": "backup-fresh"
            }
        }));
        assert!(st.apply_inspect_proxy_response(2, "backup_node", fresh_reply));

        // Stale response from an earlier modal for another profile must be ignored.
        let stale_other = Ok(json!({
            "ok": true,
            "data": {
                "id": "main_exit",
                "name": "主线代理配置",
                "config": "data/proxy/main.yaml",
                "abs_path": "C:/Tools/antigravity-launcher/data/proxy/main.yaml",
                "bytes": 32,
                "sha256": "aaaa",
                "redacted_content": "main-stale"
            }
        }));
        assert!(!st.apply_inspect_proxy_response(1, "main_exit", stale_other));

        // Stale earlier sequence for the SAME profile_id must also be ignored.
        let stale_same = Err("late transport failure".into());
        assert!(!st.apply_inspect_proxy_response(1, "backup_node", stale_same));

        match &st.modal {
            Some(SettingsModal::InspectProxyProfile {
                profile_id,
                loading,
                file: Some(file),
                error,
                ..
            }) => {
                assert_eq!(profile_id, "backup_node");
                assert!(!loading);
                assert_eq!(file.redacted_content, "backup-fresh");
                assert!(error.is_none());
            }
            other => panic!("expected untouched backup_node inspect modal, got {other:?}"),
        }
    }

    #[test]
    fn hotspot_normal_dns_diff_draft_validates_and_previews_unmasked() {
        let mut st = SettingsPageState {
            loaded: true,
            requested: Some(Settings::default()),
            ..Default::default()
        };
        assert_eq!(st.baseline.hotspot_normal_dns, "223.5.5.5");
        assert!(!st.is_dirty());

        // Valid router IP:53 (trimmed) and unmasked preview.
        st.draft.hotspot_normal_dns = "  192.168.1.1:53  ".into();
        assert!(st.is_dirty());
        let edits = st.pending_edits();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].key, "hotspot.normal_dns");
        assert_eq!(edits[0].value, Ok(json!("192.168.1.1:53")));
        assert_eq!(
            save_value_preview("hotspot.normal_dns", edits[0].value.as_ref().unwrap()),
            "192.168.1.1:53"
        );

        // Invalid cases: empty, whitespace-only, embedded space, control char, '@'.
        for invalid in [
            "",
            "   ",
            "223.5.5.5 119.29.29.29",
            "223.5.5.5\n",
            "user@223.5.5.5",
        ] {
            st.draft.hotspot_normal_dns = invalid.into();
            assert!(st.is_dirty(), "invalid input `{invalid:?}` must be dirty");
            let edits = st.pending_edits();
            assert_eq!(edits.len(), 1);
            assert_eq!(edits[0].key, "hotspot.normal_dns");
            assert!(
                edits[0].value.is_err(),
                "invalid input `{invalid:?}` must fail frontend validation"
            );
        }
    }

    #[test]
    fn tab_and_preset_accessibility_ids_and_live_banner_summary() {
        for tab in SettingsTab::ALL {
            assert!(tab.accessibility_id().starts_with("settings.tab."));
        }
        for preset in TargetPreset::ALL {
            assert!(preset.accessibility_id().starts_with("settings.preset."));
        }

        let mut st = SettingsPageState::default();
        assert!(st.live_banner_announcement().is_none());

        st.banner = Some(SettingsBanner {
            tone: SemanticTone::Success,
            title: "已保存 2 项设置更改".into(),
            detail: "已写入本地配置。".into(),
        });
        assert_eq!(
            st.live_banner_announcement(),
            Some((false, "已保存 2 项设置更改：已写入本地配置。".into()))
        );

        st.config_error = Some(SettingsErrorDetail {
            code: "CONFIG_PARSE".into(),
            field: String::new(),
            message: "第 14 行语法错误".into(),
            suggestion: "请修复后重新加载".into(),
            is_transport: false,
        });
        let (assertive, text) = st
            .live_banner_announcement()
            .expect("corrupted live banner");
        assert!(assertive);
        assert!(text.contains("CONFIG_PARSE"));
    }

    #[test]
    fn v08_modules_portable_update_bootstrap_and_cli_round_trip_and_redaction() {
        let defaults = ag_settings::Modules::default();
        let default_tabs = SettingsTab::visible_for(&defaults);
        assert!(!default_tabs.contains(&SettingsTab::Hotspot));
        assert!(!default_tabs.contains(&SettingsTab::FirefoxProfiles));
        assert!(default_tabs.contains(&SettingsTab::Components));

        let all_on = ag_settings::Modules {
            app: true,
            hotspot: true,
            firefox: true,
            langpack: true,
            usage: true,
        };
        let all_tabs = SettingsTab::visible_for(&all_on);
        assert!(all_tabs.contains(&SettingsTab::Hotspot));
        assert!(all_tabs.contains(&SettingsTab::FirefoxProfiles));
        assert!(all_tabs.contains(&SettingsTab::Langpack));
        assert_eq!(all_tabs.len(), SettingsTab::ALL.len());

        let pure_cli = ag_settings::Modules {
            app: false,
            hotspot: false,
            firefox: false,
            langpack: true,
            usage: true,
        };
        let cli_tabs = SettingsTab::visible_for(&pure_cli);
        assert!(!cli_tabs.contains(&SettingsTab::Langpack));
        assert!(cli_tabs.contains(&SettingsTab::Components));

        let base = SettingsDraft::default();
        assert_eq!(base.path_cli, "runtime/cli/agy.exe");
        assert_eq!(base.portable_home_dir, "data/antigravity-home");
        assert!(base.portable_cli_force_auth_code);
        assert_eq!(base.update_check_interval_hours, "6");

        let mut draft = base.clone();
        draft.path_cli = "runtime/cli/custom-agy.exe".into();
        draft.module_hotspot = true;
        draft.module_firefox = true;
        draft.portable_enabled = true;
        draft.portable_inherit_git_config = true;
        draft.portable_cli_force_auth_code = false;
        draft.update_auto_check = false;
        draft.update_check_interval_hours = "200".into();
        draft.update_network_mode = "proxy_only".into();
        draft.update_proxy_url = "socks5h://user:secret@127.0.0.1:7890".into();
        draft.bootstrap_network_mode = "direct".into();
        draft.bootstrap_proxy_url = "ftp://invalid".into();

        let edits = diff_draft(&base, &draft);
        let find = |k: &str| {
            edits
                .iter()
                .find(|e| e.key == k)
                .unwrap_or_else(|| panic!("missing edit for {k}"))
        };
        assert_eq!(
            find("paths.cli").value,
            Ok(json!("runtime/cli/custom-agy.exe"))
        );
        assert_eq!(find("modules.hotspot").value, Ok(json!(true)));
        assert_eq!(find("modules.firefox").value, Ok(json!(true)));
        assert_eq!(find("portable.enabled").value, Ok(json!(true)));
        assert_eq!(find("portable.inherit_git_config").value, Ok(json!(true)));
        assert_eq!(find("portable.cli_force_auth_code").value, Ok(json!(false)));
        assert_eq!(find("update.auto_check").value, Ok(json!(false)));
        assert!(find("update.check_interval_hours").value.is_err());
        assert_eq!(find("update.network_mode").value, Ok(json!("proxy_only")));
        assert_eq!(find("bootstrap.network_mode").value, Ok(json!("direct")));
        assert!(find("bootstrap.proxy_url").value.is_err());
        assert_eq!(
            save_value_preview(
                "update.proxy_url",
                find("update.proxy_url").value.as_ref().unwrap()
            ),
            "socks5h://***@127.0.0.1:7890"
        );

        let mut st = SettingsPageState {
            active_tab: SettingsTab::Hotspot,
            initial_modules: defaults,
            ..Default::default()
        };
        st.ensure_active_tab_visible();
        assert_eq!(st.active_tab, SettingsTab::General);
    }

    #[test]
    fn proxy_url_redaction_covers_malformed_schemes_embedded_at_and_schemeless() {
        assert_eq!(
            save_value_preview(
                "update.proxy_url",
                &json!("socks4://user:MySecret@127.0.0.1:7890")
            ),
            "socks4://***@127.0.0.1:7890"
        );
        assert_eq!(
            save_value_preview(
                "bootstrap.proxy_url",
                &json!("http://user:p@ssword@127.0.0.1:99999/path")
            ),
            "http://***@127.0.0.1:99999/path"
        );
        assert_eq!(
            save_value_preview("update.proxy_url", &json!("user:MySecret@127.0.0.1:7890")),
            "***@127.0.0.1:7890"
        );
        assert_eq!(
            save_value_preview("bootstrap.proxy_url", &json!("http://127.0.0.1:7890")),
            "http://127.0.0.1:7890"
        );
    }

    #[test]
    fn redacted_proxy_url_prevents_port_only_overwrite_while_allowing_unchanged_clear_or_full_replace()
     {
        assert!(is_redacted_proxy_url("http://***@127.0.0.1:7890"));
        assert!(is_redacted_proxy_url("socks5h://alice:***@127.0.0.1:7890"));
        assert!(!is_redacted_proxy_url("http://alice:pass@127.0.0.1:7890"));
        assert!(!is_redacted_proxy_url("http://127.0.0.1:7890"));

        let base = SettingsDraft {
            update_proxy_url: "http://***@127.0.0.1:7890".into(),
            bootstrap_proxy_url: "socks5h://***@127.0.0.1:7890".into(),
            ..Default::default()
        };

        // Untouched redacted values emit zero edits (stored credentials preserved).
        assert!(diff_draft(&base, &base).is_empty());

        // Changing only the port while leaving ***@ must be rejected locally.
        let mut port_only = base.clone();
        port_only.update_proxy_url = "http://***@127.0.0.1:7891".into();
        let edits = diff_draft(&base, &port_only);
        assert_eq!(edits.len(), 1);
        assert!(edits[0].value.is_err());

        // Clearing to empty or replacing with full credentials works.
        let mut cleared = base.clone();
        cleared.update_proxy_url = String::new();
        cleared.bootstrap_proxy_url = "socks5h://alice:newpass@127.0.0.1:7892".into();
        let edits2 = diff_draft(&base, &cleared);
        assert_eq!(edits2.len(), 2);
        assert_eq!(edits2[0].value, Ok(json!("")));
        assert_eq!(
            edits2[1].value,
            Ok(json!("socks5h://alice:newpass@127.0.0.1:7892"))
        );
    }

    #[test]
    fn target_preset_visible_for_hides_firefox_presets_when_module_disabled() {
        let off = ag_settings::Modules::default();
        assert_eq!(
            TargetPreset::visible_for(&off),
            vec![TargetPreset::AppOnly, TargetPreset::CoreOnly]
        );
        let on = ag_settings::Modules {
            firefox: true,
            ..Default::default()
        };
        assert_eq!(TargetPreset::visible_for(&on), TargetPreset::ALL.to_vec());
        let pure_cli = ag_settings::Modules {
            app: false,
            firefox: false,
            ..Default::default()
        };
        assert_eq!(
            TargetPreset::visible_for(&pure_cli),
            vec![TargetPreset::CoreOnly]
        );
        let ff_only = ag_settings::Modules {
            app: false,
            firefox: true,
            ..Default::default()
        };
        assert_eq!(
            TargetPreset::visible_for(&ff_only),
            vec![TargetPreset::FirefoxOnly, TargetPreset::CoreOnly]
        );
    }

    #[test]
    fn target_preset_reconcile_for_modules_and_diff() {
        let app_and_ff = ag_settings::Modules {
            app: true,
            firefox: true,
            ..Default::default()
        };
        let app_off_ff_on = ag_settings::Modules {
            app: false,
            firefox: true,
            ..Default::default()
        };
        let pure_cli = ag_settings::Modules {
            app: false,
            firefox: false,
            ..Default::default()
        };
        assert_eq!(
            TargetPreset::AppAndFirefox.reconcile_for(&app_and_ff),
            TargetPreset::AppAndFirefox
        );
        assert_eq!(
            TargetPreset::AppAndFirefox.reconcile_for(&app_off_ff_on),
            TargetPreset::FirefoxOnly
        );
        assert_eq!(
            TargetPreset::AppOnly.reconcile_for(&pure_cli),
            TargetPreset::CoreOnly
        );

        let base = SettingsDraft {
            module_app: true,
            module_firefox: false,
            default_targets: TargetPreset::AppOnly,
            ..Default::default()
        };
        let mut draft = base.clone();
        draft.module_app = false;
        draft.reconcile_default_targets_for_modules();
        assert_eq!(draft.default_targets, TargetPreset::CoreOnly);

        let edits = diff_draft(&base, &draft);
        assert!(
            edits
                .iter()
                .any(|e| { e.key == "lifecycle.default_targets" && e.value == Ok(json!([])) })
        );
    }

    #[test]
    fn r04_n02_apply_fresh_baseline_reconciles_preserved_module_targets() {
        let mut draft = SettingsDraft {
            module_app: false,
            module_firefox: false,
            default_targets: TargetPreset::AppOnly,
            ..Default::default()
        };
        let fresh = SettingsDraft {
            module_app: true,
            module_firefox: false,
            default_targets: TargetPreset::AppOnly,
            ..Default::default()
        };
        draft.apply_fresh_baseline(&fresh, &["modules.app".to_string()]);
        assert!(!draft.module_app);
        assert_eq!(draft.default_targets, TargetPreset::CoreOnly);

        let mut draft_ff = SettingsDraft {
            module_app: false,
            module_firefox: true,
            default_targets: TargetPreset::AppAndFirefox,
            ..Default::default()
        };
        let fresh_ff = SettingsDraft {
            module_app: true,
            module_firefox: true,
            default_targets: TargetPreset::AppAndFirefox,
            ..Default::default()
        };
        draft_ff.apply_fresh_baseline(&fresh_ff, &["modules.app".to_string()]);
        assert_eq!(draft_ff.default_targets, TargetPreset::FirefoxOnly);
    }
}
