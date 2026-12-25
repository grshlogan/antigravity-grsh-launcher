use serde::{Deserialize, Serialize};
use std::time::Instant;

pub use ag_settings::{
    SoloAnomalyAlert, UsageAutoProbeStatus, UsageFamilyShare, UsagePriceOverride,
    UsageQuotaSnapshot, UsageSoloWindow,
};

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct UsageAccount {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub is_family_pool: bool,
    #[serde(default)]
    pub share_budget_pct: f64,
    #[serde(default)]
    pub manual_weekly_pool_usd: Option<f64>,
    #[serde(default)]
    pub auto_match_fingerprint: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UnclaimedFingerprint {
    #[serde(default)]
    pub fp_hash: String,
    #[serde(default)]
    pub short_code: String,
    #[serde(default)]
    pub draft_id: String,
    #[serde(default)]
    pub steps_count: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub first_seen_ms: i64,
    #[serde(default)]
    pub last_seen_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct UsageCalibrationEstimate {
    #[serde(default)]
    pub formula_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub window: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub pool_capacity_usd_est: f64,
    #[serde(default)]
    pub sample_count: usize,
    #[serde(default)]
    pub contamination_warning: bool,
    #[serde(default)]
    pub pool_used_delta_pct: f64,
    #[serde(default)]
    pub my_est_pct: f64,
    #[serde(default)]
    pub others_est_pct: f64,
    #[serde(default)]
    pub budget_pct: f64,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub precision: String,
    #[serde(default)]
    pub effective_delta_pool_pct: f64,
    #[serde(default)]
    pub uncertainty_pct_est: f64,
    #[serde(default)]
    pub snr_level: String,
    #[serde(default)]
    pub r_squared: Option<f64>,
    #[serde(default)]
    pub truncated_by_pool_cap: bool,
    #[serde(default)]
    pub calibration_method: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct UsageAccountSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub is_family_pool: bool,
    #[serde(default)]
    pub share_budget_pct: f64,
    #[serde(default)]
    pub auto_match_fingerprint: String,
    #[serde(default)]
    pub attributed_tokens_total: u64,
    #[serde(default)]
    pub attributed_cost_usd_est: f64,
    #[serde(default)]
    pub latest_quota_5h: Option<UsageQuotaSnapshot>,
    #[serde(default)]
    pub latest_quota_weekly: Option<UsageQuotaSnapshot>,
    #[serde(default)]
    pub family_share: Option<UsageFamilyShare>,
    #[serde(default)]
    pub latest_quota_gemini_5h: Option<UsageQuotaSnapshot>,
    #[serde(default)]
    pub latest_quota_gemini_weekly: Option<UsageQuotaSnapshot>,
    #[serde(default)]
    pub latest_quota_3p_5h: Option<UsageQuotaSnapshot>,
    #[serde(default)]
    pub latest_quota_3p_weekly: Option<UsageQuotaSnapshot>,
    #[serde(default)]
    pub family_share_5h: Option<UsageFamilyShare>,
    #[serde(default)]
    pub family_share_weekly: Option<UsageFamilyShare>,
    #[serde(default)]
    pub family_share_5h_bucket: Option<String>,
    #[serde(default)]
    pub family_share_weekly_bucket: Option<String>,
    #[serde(default)]
    pub family_share_models: Vec<UsageCalibrationEstimate>,
    #[serde(default)]
    pub manual_weekly_pool_usd: Option<f64>,
    #[serde(default)]
    pub effective_manual_weekly_pool_usd: f64,
    #[serde(default)]
    pub is_currently_solo: bool,
    #[serde(default)]
    pub active_solo_window_id: Option<String>,
    #[serde(default)]
    pub solo_anomalies: Vec<SoloAnomalyAlert>,
}

impl UsageAccountSummary {
    /// Resolves a dual-pool (`"gemini"` | `"3p"`) and window (`"5h"` | `"weekly"`) quota snapshot,
    /// gracefully falling back to legacy `latest_quota_5h` / `latest_quota_weekly` when only
    /// pre-v1.2 fields are populated.
    pub fn resolved_quota(&self, bucket: &str, window: &str) -> Option<&UsageQuotaSnapshot> {
        let is_3p = bucket.eq_ignore_ascii_case("3p");
        let is_weekly = window.eq_ignore_ascii_case("weekly");
        match (is_3p, is_weekly) {
            (false, false) => self.latest_quota_gemini_5h.as_ref().or_else(|| {
                self.latest_quota_5h
                    .as_ref()
                    .filter(|s| !s.bucket.eq_ignore_ascii_case("3p"))
            }),
            (false, true) => self.latest_quota_gemini_weekly.as_ref().or_else(|| {
                self.latest_quota_weekly
                    .as_ref()
                    .filter(|s| !s.bucket.eq_ignore_ascii_case("3p"))
            }),
            (true, false) => self.latest_quota_3p_5h.as_ref().or_else(|| {
                self.latest_quota_5h
                    .as_ref()
                    .filter(|s| s.bucket.eq_ignore_ascii_case("3p"))
            }),
            (true, true) => self.latest_quota_3p_weekly.as_ref().or_else(|| {
                self.latest_quota_weekly
                    .as_ref()
                    .filter(|s| s.bucket.eq_ignore_ascii_case("3p"))
            }),
        }
    }

    /// Resolves all available family-share windows (`5h` and/or `weekly`) alongside their
    /// optional pool bucket (`"gemini"` | `"3p"`), preserving legacy `family_share` fallback.
    pub fn resolved_family_shares(&self) -> Vec<(&'static str, Option<&str>, &UsageFamilyShare)> {
        let mut out = Vec::with_capacity(2);
        if let Some(share) = self.family_share_5h.as_ref() {
            let bucket = self
                .family_share_5h_bucket
                .as_deref()
                .filter(|b| !b.trim().is_empty());
            out.push(("5h", bucket, share));
        }
        if let Some(share) = self.family_share_weekly.as_ref() {
            let bucket = self
                .family_share_weekly_bucket
                .as_deref()
                .filter(|b| !b.trim().is_empty());
            out.push(("weekly", bucket, share));
        }
        if out.is_empty()
            && let Some(share) = self.family_share.as_ref()
        {
            let is_weekly = share.window.eq_ignore_ascii_case("weekly");
            let win_key = if is_weekly { "weekly" } else { "5h" };
            let bucket = if is_weekly {
                self.family_share_weekly_bucket
                    .as_deref()
                    .filter(|b| !b.trim().is_empty())
                    .or_else(|| {
                        self.latest_quota_weekly
                            .as_ref()
                            .map(|s| s.bucket.as_str())
                            .filter(|b| !b.trim().is_empty())
                    })
            } else {
                self.family_share_5h_bucket
                    .as_deref()
                    .filter(|b| !b.trim().is_empty())
                    .or_else(|| {
                        self.latest_quota_5h
                            .as_ref()
                            .map(|s| s.bucket.as_str())
                            .filter(|b| !b.trim().is_empty())
                    })
            };
            out.push((win_key, bucket, share));
        }
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct UsageLedger {
    #[serde(default)]
    pub active_account_id: String,
    #[serde(default)]
    pub quota_auto_cli: bool,
    #[serde(default)]
    pub usd_cny_rate: f64,
    #[serde(default)]
    pub pricing_overrides: Vec<UsagePriceOverride>,
    #[serde(default)]
    pub accounts: Vec<UsageAccountSummary>,
    #[serde(default)]
    pub unattributed_sessions: usize,
    #[serde(default)]
    pub unattributed_tokens: u64,
    #[serde(default)]
    pub quota_snapshots: Vec<UsageQuotaSnapshot>,
    #[serde(default)]
    pub detected_fingerprint: Option<String>,
    #[serde(default)]
    pub detected_account_id: Option<String>,
    #[serde(default)]
    pub unclaimed_fingerprints: Vec<UnclaimedFingerprint>,
    #[serde(default)]
    pub solo_claimed_snapshot_ids: Vec<String>,
    #[serde(default)]
    pub solo_windows: Vec<UsageSoloWindow>,
    #[serde(default)]
    pub auto_probe_status: Option<UsageAutoProbeStatus>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ProxyPorts {
    #[serde(default)]
    pub firefox_port: u16,
    #[serde(default)]
    pub app_port: u16,
    #[serde(default)]
    pub controller_port: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ProfileIssue {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ProxyProfileSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub config: String,
    #[serde(default)]
    pub target_group: String,
    #[serde(default = "default_true")]
    pub exists: bool,
    #[serde(default = "default_true")]
    pub valid: bool,
    #[serde(default)]
    pub issue_code: String,
    #[serde(default)]
    pub issue_message: String,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub source_sha256: String,
}

impl Default for ProxyProfileSummary {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            config: String::new(),
            target_group: String::new(),
            exists: true,
            valid: true,
            issue_code: String::new(),
            issue_message: String::new(),
            selected: false,
            active: false,
            source_sha256: String::new(),
        }
    }
}

impl ProxyProfileSummary {
    pub fn display_label(&self) -> String {
        if self.name.is_empty() {
            self.id.clone()
        } else if self.name == self.id {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.id)
        }
    }

    pub fn selector_label(&self) -> String {
        let base = self.display_label();
        if !self.valid {
            format!("{base} · 配置异常")
        } else if !self.config.is_empty() {
            format!("{base} · {}", self.config)
        } else {
            base
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct HotspotError {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub field: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub suggestion: String,
}

fn default_true() -> bool {
    true
}

fn default_hotspot_mode() -> String {
    "proxy".to_string()
}

fn default_hotspot_state() -> String {
    "off".to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct CliIntegrationInfo {
    #[serde(default)]
    pub shim_path: String,
    #[serde(default)]
    pub shim_present: bool,
    #[serde(default)]
    pub cli_path: String,
    #[serde(default)]
    pub cli_present: bool,
    #[serde(default)]
    pub portable_enabled: bool,
    #[serde(default)]
    pub portable_home_dir: Option<String>,
    #[serde(default)]
    pub force_file_token_storage: bool,
    #[serde(default = "default_true")]
    pub cli_force_auth_code: bool,
    #[serde(default = "default_true")]
    pub app_module_enabled: bool,
    #[serde(default)]
    pub proxy_running: bool,
    #[serde(default)]
    pub cli_auth_state: String,
    #[serde(default)]
    pub cli_token_file_present: bool,
    #[serde(default)]
    pub login_command: String,
    #[serde(default)]
    pub pebrel_command: String,
}

impl CliIntegrationInfo {
    pub fn cli_auth_badge(&self) -> (crate::state::SemanticTone, &'static str) {
        match self.cli_auth_state.as_str() {
            "signed_in" => (crate::state::SemanticTone::Success, "CLI 已授权"),
            "not_signed_in" => (crate::state::SemanticTone::Warning, "CLI 待授权"),
            "unavailable" => (crate::state::SemanticTone::Danger, "CLI 未安装"),
            _ => (crate::state::SemanticTone::Neutral, "授权状态未知"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct CoreStatus {
    #[serde(default)]
    pub proxy_running: bool,
    #[serde(default)]
    pub firefox_running: bool,
    #[serde(default)]
    pub unrecorded_firefox: bool,
    #[serde(default)]
    pub proxy_pid: u32,
    #[serde(default)]
    pub firefox_pid: u32,
    #[serde(default)]
    pub listeners_ready: bool,
    #[serde(default)]
    pub api_ready: bool,
    #[serde(default)]
    pub ports_occupied: bool,
    #[serde(default)]
    pub unrecorded_proxy: bool,
    #[serde(default)]
    pub app_running: bool,
    #[serde(default)]
    pub unrecorded_app: bool,
    #[serde(default)]
    pub app_pid: u32,
    #[serde(default)]
    pub hook_loaded: bool,
    #[serde(default)]
    pub app_components_ready: bool,
    #[serde(default = "default_true")]
    pub app_module_enabled: bool,
    #[serde(default)]
    pub cli_ready: bool,
    #[serde(default)]
    pub langpack_running: bool,
    #[serde(default)]
    pub langpack_ready: bool,
    #[serde(default)]
    pub langpack_targets: u32,

    // Single-selector proxy profile fields (v0.6.0)
    #[serde(default)]
    pub saved_proxy_profile_id: String,
    #[serde(default)]
    pub saved_proxy_profile_name: String,
    #[serde(default)]
    pub active_proxy_profile_id: String,
    #[serde(default)]
    pub active_proxy_profile_name: String,
    #[serde(default)]
    pub proxy_profile_valid: bool,
    #[serde(default)]
    pub proxy_profile_matches_selection: bool,
    #[serde(default)]
    pub active_route_known: bool,
    #[serde(default)]
    pub proxy_profiles: Vec<ProxyProfileSummary>,

    // Admin & dual-mode controlled hotspot fields (v0.6.0 + v0.7.0 Decision 007)
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub hotspot_running: bool,
    #[serde(default)]
    pub hotspot_session_active: bool,
    #[serde(default = "default_hotspot_mode")]
    pub hotspot_mode: String,
    #[serde(default = "default_hotspot_state")]
    pub hotspot_state: String,
    #[serde(default)]
    pub hotspot_gateway_ready: bool,
    #[serde(default)]
    pub hotspot_gateway_ip: String,
    #[serde(default)]
    pub hotspot_ssid: String,
    #[serde(default)]
    pub hotspot_band: String,
    #[serde(default)]
    pub hotspot_clients: u32,
    #[serde(default)]
    pub hotspot_max_clients: u32,
    #[serde(default)]
    pub hotspot_tun_ready: bool,
    #[serde(default)]
    pub hotspot_core_pid: u32,
    #[serde(default)]
    pub hotspot_fallback_enabled: bool,
    #[serde(default)]
    pub hotspot_fallback_port: u16,
    #[serde(default)]
    pub hotspot_passphrase_configured: bool,
    #[serde(default, rename = "link_speed_mbps")]
    pub hotspot_link_speed_mbps: Option<u64>,
    #[serde(default, rename = "active_band")]
    pub hotspot_active_band: Option<String>,
    #[serde(default, rename = "band_5ghz_supported")]
    pub hotspot_band_5ghz_supported: Option<bool>,
    #[serde(default, rename = "recent_11004_count")]
    pub hotspot_recent_11004_count: Option<u32>,
    #[serde(default)]
    pub hotspot_error: Option<HotspotError>,

    // Settings & Firefox profile health
    #[serde(default)]
    pub settings_valid: Option<bool>,
    #[serde(default)]
    pub settings_pending_restart: bool,
    #[serde(default)]
    pub firefox_selected_profile: String,
    #[serde(default)]
    pub firefox_selected_path: String,
    #[serde(default)]
    pub firefox_running_profile: String,
    #[serde(default)]
    pub firefox_running_path: String,
    #[serde(default = "default_true")]
    pub firefox_selected_profile_valid: bool,
    #[serde(default)]
    pub firefox_profile_issues: Vec<ProfileIssue>,
    #[serde(default)]
    pub proxy_ports: Option<ProxyPorts>,
    #[serde(default)]
    pub warnings: Vec<serde_json::Value>,
}

impl Default for CoreStatus {
    fn default() -> Self {
        Self {
            proxy_running: false,
            firefox_running: false,
            unrecorded_firefox: false,
            proxy_pid: 0,
            firefox_pid: 0,
            listeners_ready: false,
            api_ready: false,
            ports_occupied: false,
            unrecorded_proxy: false,
            app_running: false,
            unrecorded_app: false,
            app_pid: 0,
            hook_loaded: false,
            app_components_ready: false,
            app_module_enabled: true,
            cli_ready: false,
            langpack_running: false,
            langpack_ready: false,
            langpack_targets: 0,

            saved_proxy_profile_id: String::new(),
            saved_proxy_profile_name: String::new(),
            active_proxy_profile_id: String::new(),
            active_proxy_profile_name: String::new(),
            proxy_profile_valid: false,
            proxy_profile_matches_selection: false,
            active_route_known: false,
            proxy_profiles: Vec::new(),

            is_admin: false,
            hotspot_running: false,
            hotspot_session_active: false,
            hotspot_mode: default_hotspot_mode(),
            hotspot_state: default_hotspot_state(),
            hotspot_gateway_ready: false,
            hotspot_gateway_ip: String::new(),
            hotspot_ssid: "Antigravity-AP".to_string(),
            hotspot_band: "auto".to_string(),
            hotspot_clients: 0,
            hotspot_max_clients: 0,
            hotspot_tun_ready: false,
            hotspot_core_pid: 0,
            hotspot_fallback_enabled: true,
            hotspot_fallback_port: 17995,
            hotspot_passphrase_configured: false,
            hotspot_link_speed_mbps: None,
            hotspot_active_band: None,
            hotspot_band_5ghz_supported: None,
            hotspot_recent_11004_count: None,
            hotspot_error: None,

            settings_valid: None,
            settings_pending_restart: false,
            firefox_selected_profile: String::new(),
            firefox_selected_path: String::new(),
            firefox_running_profile: String::new(),
            firefox_running_path: String::new(),
            firefox_selected_profile_valid: true,
            firefox_profile_issues: Vec::new(),
            proxy_ports: None,
            warnings: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
pub struct ControlReply {
    pub ok: bool,
    pub message: String,
    pub status: Option<CoreStatus>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSnapshot {
    #[serde(default)]
    pub download_total: u64,
    #[serde(default)]
    pub upload_total: u64,
    pub memory: Option<u64>,
    pub connections: Option<Vec<Connection>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    #[serde(default)]
    pub metadata: Metadata,
    #[serde(default)]
    pub upload: u64,
    #[serde(default)]
    pub download: u64,
    #[serde(default)]
    pub rule: String,
    #[serde(default)]
    pub chains: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Metadata {
    #[serde(default)]
    pub network: String,
    #[serde(default)]
    pub host: String,
    #[serde(default, rename = "destinationIP")]
    pub destination_ip: String,
    #[serde(default, rename = "destinationPort")]
    pub destination_port: String,
}

impl Connection {
    pub fn destination(&self) -> String {
        let host = if self.metadata.host.is_empty() {
            &self.metadata.destination_ip
        } else {
            &self.metadata.host
        };
        if host.contains(':') {
            format!("[{host}]:{}", self.metadata.destination_port)
        } else {
            format!("{host}:{}", self.metadata.destination_port)
        }
    }
}

#[derive(Default)]
pub struct RateTracker {
    previous: Option<(u32, u64, u64, Instant)>,
}

impl RateTracker {
    pub fn sample(
        &mut self,
        pid: u32,
        upload: u64,
        download: u64,
        now: Instant,
    ) -> (f64, f64, bool) {
        let previous = self.previous.replace((pid, upload, download, now));
        if let Some((old_pid, old_up, old_down, then)) = previous {
            let elapsed = now.saturating_duration_since(then).as_secs_f64();
            if old_pid == pid && upload >= old_up && download >= old_down && elapsed > 0.0 {
                return (
                    (upload - old_up) as f64 / elapsed,
                    (download - old_down) as f64 / elapsed,
                    false,
                );
            }
        }
        (0.0, 0.0, true)
    }
}

pub fn format_bytes(bytes: f64) -> String {
    let mut value = bytes.max(0.0);
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut index = 0;
    while value >= 1024.0 && index < units.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    if index == 0 {
        format!("{value:.0} {}", units[index])
    } else {
        format!("{value:.1} {}", units[index])
    }
}

// ============================================================================
// Decision 008 (v0.7.0) Usage Telemetry Shared Contract Models (§4.1 – §4.4)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UsageSubView {
    #[default]
    Overview,
    Sessions,
    Accounts,
}

fn default_speed_mode() -> String {
    "e2e".to_string()
}

fn default_range() -> String {
    "7d".to_string()
}

fn default_precision_exact() -> String {
    "exact".to_string()
}

fn default_precision_estimated() -> String {
    "estimated".to_string()
}

fn default_effective_limit() -> u64 {
    256_000
}

fn default_auto_compact_limit() -> u64 {
    512_000
}

fn default_model_window_limit() -> u64 {
    1_000_000
}

fn default_unattributed() -> String {
    "unattributed".to_string()
}

fn default_lifecycle_all() -> String {
    "all".to_string()
}

fn default_lifecycle_idle() -> String {
    "idle".to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct UsageFilters {
    #[serde(default = "default_range")]
    pub range: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub search: String,
    #[serde(default = "default_lifecycle_all")]
    pub lifecycle_state: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub include_excluded: bool,
}

impl Default for UsageFilters {
    fn default() -> Self {
        Self {
            range: default_range(),
            model: String::new(),
            account_id: String::new(),
            workspace: String::new(),
            search: String::new(),
            lifecycle_state: default_lifecycle_all(),
            tag: String::new(),
            include_excluded: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UsageProjectOption {
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct SessionAnnotation {
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub exclude_from_totals: bool,
    #[serde(default)]
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct AccountSegment {
    #[serde(default)]
    pub segment_index: u32,
    #[serde(default = "default_unattributed")]
    pub account_id: String,
    #[serde(default)]
    pub account_label: String,
    #[serde(default)]
    pub fp_short: Option<String>,
    #[serde(default)]
    pub start_step_idx: i64,
    #[serde(default)]
    pub end_step_idx: i64,
    #[serde(default)]
    pub start_ts_ms: i64,
    #[serde(default)]
    pub end_ts_ms: i64,
    #[serde(default)]
    pub steps_count: u32,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cost_usd_est: f64,
}

fn format_lifecycle_account_token(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unattributed") {
        return "未归属".to_string();
    }
    if let Some(code) = trimmed
        .strip_prefix("draft:")
        .or_else(|| trimmed.strip_prefix("DRAFT:"))
    {
        let short: String = code.chars().take(8).collect();
        return if short.is_empty() {
            "未认领草稿".to_string()
        } else {
            format!("待认领 · {}", short.to_ascii_lowercase())
        };
    }
    trimmed.to_string()
}

fn format_lifecycle_detail_object(map: &serde_json::Map<String, serde_json::Value>) -> String {
    if map.is_empty() {
        return String::new();
    }
    if let (Some(before), Some(after)) = (
        map.get("before_tokens").and_then(|v| v.as_u64()),
        map.get("after_tokens").and_then(|v| v.as_u64()),
    ) {
        let mut s = format!(
            "{} → {}",
            fmt_tokens_compact(before),
            fmt_tokens_compact(after)
        );
        if let Some(pct) = map
            .get("freed_pct")
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite())
        {
            s.push_str(&format!(" · 释放 {pct:.1}%"));
        }
        return s;
    }
    if let (Some(from_acc), Some(to_acc)) = (
        map.get("from_account_id").and_then(|v| v.as_str()),
        map.get("to_account_id").and_then(|v| v.as_str()),
    ) {
        return format!(
            "{} → {}",
            format_lifecycle_account_token(from_acc),
            format_lifecycle_account_token(to_acc)
        );
    }
    if let (Some(from_m), Some(to_m)) = (
        map.get("from_model").and_then(|v| v.as_str()),
        map.get("to_display")
            .or_else(|| map.get("to_model"))
            .and_then(|v| v.as_str()),
    ) {
        return format!("{} → {}", from_m.trim(), to_m.trim());
    }
    let mut parts: Vec<String> = map
        .iter()
        .filter_map(|(k, v)| match v {
            serde_json::Value::Null => None,
            serde_json::Value::String(s) if s.trim().is_empty() => None,
            serde_json::Value::String(s) => Some(format!("{k}: {}", s.trim())),
            serde_json::Value::Number(n) => Some(format!("{k}: {n}")),
            serde_json::Value::Bool(b) => Some(format!("{k}: {b}")),
            _ => None,
        })
        .collect();
    parts.sort();
    let joined = parts.join(" · ");
    let chars: Vec<char> = joined.chars().collect();
    if chars.len() > 120 {
        format!("{}…", chars[..119].iter().collect::<String>())
    } else {
        joined
    }
}

fn deserialize_lifecycle_detail<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    Ok(match val {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s,
        serde_json::Value::Object(map) => format_lifecycle_detail_object(&map),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Array(_) => String::new(),
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct LifecycleEvent {
    #[serde(default)]
    pub event_type: String,
    #[serde(default)]
    pub step_idx: Option<i64>,
    #[serde(default)]
    pub ts_ms: i64,
    #[serde(default)]
    pub event_key: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, deserialize_with = "deserialize_lifecycle_detail")]
    pub detail: String,
    #[serde(default)]
    pub from_value: Option<String>,
    #[serde(default)]
    pub to_value: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub tokens: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct StepSeriesPoint {
    #[serde(default)]
    pub step_idx: i64,
    #[serde(default)]
    pub turn_number: u32,
    #[serde(default)]
    pub ts_ms: i64,
    #[serde(default = "default_unattributed")]
    pub account_id: String,
    #[serde(default)]
    pub model_display: String,
    #[serde(default)]
    pub context_tokens: Option<u64>,
    #[serde(default)]
    pub cache_hit_rate: Option<f64>,
    #[serde(default)]
    pub ttft_ms: Option<f64>,
    #[serde(default)]
    pub tps_e2e: Option<f64>,
    #[serde(default)]
    pub tps_decode: Option<f64>,
    #[serde(default)]
    pub compacted: bool,
    #[serde(default)]
    pub cache_bust: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageKpis {
    #[serde(default = "default_precision_exact")]
    pub precision_tokens: String,
    #[serde(default = "default_precision_estimated")]
    pub precision_cost: String,
    #[serde(default)]
    pub sessions_count: u64,
    #[serde(default)]
    pub requests_count: u64,
    #[serde(default)]
    pub fresh_input_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub visible_output_tokens: u64,
    #[serde(default)]
    pub thinking_tokens: u64,
    #[serde(default)]
    pub billed_output_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cache_hit_rate: f64,
    #[serde(default)]
    pub cache_saved_tokens: u64,
    #[serde(default)]
    pub ttft_latest_ms: Option<f64>,
    #[serde(default)]
    pub ttft_p50_ms: Option<f64>,
    #[serde(default)]
    pub ttft_p95_ms: Option<f64>,
    #[serde(default)]
    pub latency_p50_ms: Option<f64>,
    #[serde(default)]
    pub tps_e2e_weighted: Option<f64>,
    #[serde(default)]
    pub tps_decode_weighted: Option<f64>,
    #[serde(default)]
    pub recent_15m_tps_e2e: Option<f64>,
    #[serde(default)]
    pub recent_15m_tps_decode: Option<f64>,
    #[serde(default)]
    pub recent_15m_samples: u64,
    #[serde(default)]
    pub recent_fallback_used: bool,
    #[serde(default)]
    pub cost_usd_est: f64,
    #[serde(default)]
    pub cost_cny_est: f64,
    #[serde(default)]
    pub cache_saved_usd_est: f64,
    #[serde(default)]
    pub cache_wasted_tokens_est: u64,
    #[serde(default)]
    pub filtered_speed_samples: u64,
}

impl Default for UsageKpis {
    fn default() -> Self {
        Self {
            precision_tokens: default_precision_exact(),
            precision_cost: default_precision_estimated(),
            sessions_count: 0,
            requests_count: 0,
            fresh_input_tokens: 0,
            cache_write_tokens: 0,
            cache_read_tokens: 0,
            visible_output_tokens: 0,
            thinking_tokens: 0,
            billed_output_tokens: 0,
            total_tokens: 0,
            cache_hit_rate: 0.0,
            cache_saved_tokens: 0,
            ttft_latest_ms: None,
            ttft_p50_ms: None,
            ttft_p95_ms: None,
            latency_p50_ms: None,
            tps_e2e_weighted: None,
            tps_decode_weighted: None,
            recent_15m_tps_e2e: None,
            recent_15m_tps_decode: None,
            recent_15m_samples: 0,
            recent_fallback_used: false,
            cost_usd_est: 0.0,
            cost_cny_est: 0.0,
            cache_saved_usd_est: 0.0,
            cache_wasted_tokens_est: 0,
            filtered_speed_samples: 0,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageContextCategories {
    #[serde(default)]
    pub system_prompt: u64,
    #[serde(default)]
    pub mcp_tools: u64,
    #[serde(default)]
    pub skills: u64,
    #[serde(default)]
    pub user_messages: u64,
    #[serde(default)]
    pub assistant: u64,
    #[serde(default)]
    pub thinking: u64,
    #[serde(default)]
    pub files: u64,
    #[serde(default)]
    pub terminal: u64,
    #[serde(default)]
    pub web: u64,
    #[serde(default)]
    pub summary: u64,
    #[serde(default)]
    pub unexposed_baseline: u64,
}

impl UsageContextCategories {
    pub fn ordered_segments(&self) -> [(&'static str, u64, bool); 11] {
        [
            ("系统指令", self.system_prompt, false),
            ("MCP 定义", self.mcp_tools, false),
            ("技能注入", self.skills, false),
            ("用户消息", self.user_messages, false),
            ("模型回复", self.assistant, false),
            ("思维链", self.thinking, false),
            ("文件读取", self.files, false),
            ("终端输出", self.terminal, false),
            ("检索结果", self.web, false),
            ("历史摘要", self.summary, false),
            ("未暴露基线", self.unexposed_baseline, true),
        ]
    }

    pub fn sum(&self) -> u64 {
        self.ordered_segments()
            .iter()
            .fold(0u64, |acc, (_, v, _)| acc.saturating_add(*v))
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageToolOutputSubsplit {
    #[serde(default)]
    pub command: u64,
    #[serde(default)]
    pub file_read: u64,
    #[serde(default)]
    pub search: u64,
    #[serde(default)]
    pub mcp: u64,
    #[serde(default)]
    pub other: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageContextHog {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub tokens_est: u64,
    #[serde(default)]
    pub turn: u32,
    #[serde(default)]
    pub step_index: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageCompactionRoi {
    #[serde(default)]
    pub events_count: u64,
    #[serde(default)]
    pub avg_freed_pct: f64,
    #[serde(default)]
    pub growth_per_turn: f64,
    #[serde(default)]
    pub est_turns_left: Option<u64>,
    #[serde(default)]
    pub recommend_compact: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageActiveContext {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub model_display: String,
    #[serde(default)]
    pub current_tokens: u64,
    #[serde(default = "default_effective_limit")]
    pub effective_limit: u64,
    #[serde(default = "default_auto_compact_limit")]
    pub auto_compact_limit: u64,
    #[serde(default = "default_model_window_limit")]
    pub model_window_limit: u64,
    #[serde(default)]
    pub limit_source: String,
    #[serde(default)]
    pub fill_pct: f64,
    #[serde(default = "default_precision_exact")]
    pub precision_total: String,
    #[serde(default = "default_precision_estimated")]
    pub precision_breakdown: String,
    #[serde(default)]
    pub categories: UsageContextCategories,
    #[serde(default)]
    pub tool_output_subsplit: UsageToolOutputSubsplit,
    #[serde(default)]
    pub top_hogs: Vec<UsageContextHog>,
    #[serde(default)]
    pub ttl_remaining_sec: Option<u64>,
    #[serde(default)]
    pub ttl_source: String,
    #[serde(default)]
    pub compact_roi: UsageCompactionRoi,
}

impl Default for UsageActiveContext {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            model_id: String::new(),
            model_display: String::new(),
            current_tokens: 0,
            effective_limit: default_effective_limit(),
            auto_compact_limit: default_auto_compact_limit(),
            model_window_limit: default_model_window_limit(),
            limit_source: "default".to_string(),
            fill_pct: 0.0,
            precision_total: default_precision_exact(),
            precision_breakdown: default_precision_estimated(),
            categories: UsageContextCategories::default(),
            tool_output_subsplit: UsageToolOutputSubsplit::default(),
            top_hogs: Vec::new(),
            ttl_remaining_sec: None,
            ttl_source: "prior".to_string(),
            compact_roi: UsageCompactionRoi::default(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageSurvivalBin {
    #[serde(default)]
    pub bin: String,
    #[serde(default)]
    pub hit_rate: f64,
    #[serde(default)]
    pub samples: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageCacheDiagnostics {
    #[serde(default)]
    pub ttl_expired: u64,
    #[serde(default)]
    pub likely_ttl_expired: u64,
    #[serde(default)]
    pub evicted: u64,
    #[serde(default)]
    pub prefix_mutated: u64,
    #[serde(default)]
    pub unknown: u64,
    #[serde(default)]
    pub wasted_tokens_est: u64,
    #[serde(default)]
    pub survival_curve: Vec<UsageSurvivalBin>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UsageEffortBreakdown {
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub total_tokens: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct UsageSessionModelUsed {
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub model_display: String,
    #[serde(default)]
    pub steps_count: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cost_usd_est: f64,
    #[serde(default)]
    pub share_pct: f64,
    #[serde(default)]
    pub efforts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UsageOrchestratorRoles {
    #[serde(default)]
    pub planner_model_id: String,
    #[serde(default)]
    pub planner_model_display: String,
    #[serde(default)]
    pub executor_model_id: String,
    #[serde(default)]
    pub executor_model_display: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageModelRow {
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub model_display: String,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cache_hit_rate: f64,
    #[serde(default)]
    pub ttft_p50_ms: Option<f64>,
    #[serde(default)]
    pub ttft_p95_ms: Option<f64>,
    #[serde(default)]
    pub tps_e2e: Option<f64>,
    #[serde(default)]
    pub tps_decode: Option<f64>,
    #[serde(default)]
    pub cost_usd_est: f64,
    #[serde(default)]
    pub efforts_breakdown: Vec<UsageEffortBreakdown>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageSeriesBucket {
    #[serde(default)]
    pub bucket_ts_ms: i64,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub fresh_input: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub thinking: u64,
    #[serde(default)]
    pub ttft_p50_ms: Option<f64>,
    #[serde(default)]
    pub tps_e2e: Option<f64>,
    #[serde(default)]
    pub tps_decode: Option<f64>,
    #[serde(default)]
    pub requests: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageCongestionCell {
    #[serde(default)]
    pub hour: u8,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub ttft_p50_ms: Option<f64>,
    #[serde(default)]
    pub tps_e2e: Option<f64>,
    #[serde(default)]
    pub samples: u64,
    #[serde(default)]
    pub level: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageHeatmapDay {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub level: u8,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageSessionSummary {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub project_label: String,
    #[serde(default)]
    pub short_code: String,
    #[serde(default = "default_lifecycle_idle")]
    pub lifecycle_state: String,
    #[serde(default = "default_true")]
    pub source_present: bool,
    #[serde(default = "default_unattributed")]
    pub account_id: String,
    #[serde(default)]
    pub account_ids: Vec<String>,
    #[serde(default)]
    pub account_segments: Vec<AccountSegment>,
    #[serde(default)]
    pub annotation: SessionAnnotation,
    #[serde(default)]
    pub model_display: String,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub subagent_count: u32,
    #[serde(default)]
    pub disk_bytes: u64,
    #[serde(default)]
    pub last_modified_ms: i64,
    #[serde(default)]
    pub turns_count: u32,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cache_hit_rate: f64,
    #[serde(default)]
    pub avg_ttft_ms: Option<f64>,
    #[serde(default)]
    pub tps_e2e: Option<f64>,
    #[serde(default)]
    pub tps_decode: Option<f64>,
    #[serde(default)]
    pub current_context: u64,
    #[serde(default)]
    pub cost_usd_est: f64,
    #[serde(default)]
    pub rollup_total_tokens: u64,
    #[serde(default)]
    pub rollup_cost_usd_est: f64,
    #[serde(default)]
    pub is_fork_deduped: bool,
    #[serde(default)]
    pub distinct_model_count: usize,
    #[serde(default)]
    pub models_used: Vec<UsageSessionModelUsed>,
    #[serde(default)]
    pub is_orchestrator: bool,
    #[serde(default)]
    pub orchestrator_roles: Option<UsageOrchestratorRoles>,
}

impl Default for UsageSessionSummary {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            title: String::new(),
            workspace: String::new(),
            project_id: String::new(),
            project_label: String::new(),
            short_code: String::new(),
            lifecycle_state: default_lifecycle_idle(),
            source_present: true,
            account_id: default_unattributed(),
            account_ids: Vec::new(),
            account_segments: Vec::new(),
            annotation: SessionAnnotation::default(),
            model_display: String::new(),
            parent_session_id: None,
            subagent_count: 0,
            disk_bytes: 0,
            last_modified_ms: 0,
            turns_count: 0,
            total_tokens: 0,
            cache_hit_rate: 0.0,
            avg_ttft_ms: None,
            tps_e2e: None,
            tps_decode: None,
            current_context: 0,
            cost_usd_est: 0.0,
            rollup_total_tokens: 0,
            rollup_cost_usd_est: 0.0,
            is_fork_deduped: false,
            distinct_model_count: 0,
            models_used: Vec::new(),
            is_orchestrator: false,
            orchestrator_roles: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageDashboard {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub generated_at_ms: u64,
    #[serde(default)]
    pub index_stale: bool,
    #[serde(default = "default_speed_mode")]
    pub speed_mode: String,
    #[serde(default)]
    pub filters: UsageFilters,
    #[serde(default)]
    pub kpis: UsageKpis,
    #[serde(default)]
    pub active_context: UsageActiveContext,
    #[serde(default)]
    pub cache_diagnostics: UsageCacheDiagnostics,
    #[serde(default)]
    pub models: Vec<UsageModelRow>,
    #[serde(default)]
    pub series: Vec<UsageSeriesBucket>,
    #[serde(default)]
    pub congestion_radar: Vec<UsageCongestionCell>,
    #[serde(default)]
    pub heatmap_52w: Vec<UsageHeatmapDay>,
    #[serde(default)]
    pub sessions: Vec<UsageSessionSummary>,
    #[serde(default)]
    pub available_models: Vec<String>,
    #[serde(default)]
    pub available_workspaces: Vec<String>,
    #[serde(default)]
    pub available_tags: Vec<String>,
    #[serde(default)]
    pub available_projects: Vec<UsageProjectOption>,
    #[serde(default)]
    pub ledger: Option<UsageLedger>,
}

impl Default for UsageDashboard {
    fn default() -> Self {
        Self {
            schema_version: 2,
            generated_at_ms: 0,
            index_stale: false,
            speed_mode: default_speed_mode(),
            filters: UsageFilters::default(),
            kpis: UsageKpis::default(),
            active_context: UsageActiveContext::default(),
            cache_diagnostics: UsageCacheDiagnostics::default(),
            models: Vec::new(),
            series: Vec::new(),
            congestion_radar: Vec::new(),
            heatmap_52w: Vec::new(),
            sessions: Vec::new(),
            available_models: Vec::new(),
            available_workspaces: Vec::new(),
            available_tags: Vec::new(),
            available_projects: Vec::new(),
            ledger: None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageCompactionEvent {
    #[serde(default)]
    pub step_index: u32,
    #[serde(default)]
    pub ts_ms: i64,
    #[serde(default)]
    pub before_tokens: u64,
    #[serde(default)]
    pub after_tokens: u64,
    #[serde(default)]
    pub freed_tokens: u64,
    #[serde(default)]
    pub freed_pct: f64,
    #[serde(default)]
    pub summary_tokens: u64,
    #[serde(default)]
    pub recovery_turns: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageSubagentRow {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub model_display: String,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub turns_count: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageStepRow {
    #[serde(default)]
    pub step_index: u32,
    #[serde(default)]
    pub ts_ms: i64,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub model_display: String,
    #[serde(default)]
    pub fresh_input: Option<u64>,
    #[serde(default)]
    pub cache_write: Option<u64>,
    #[serde(default)]
    pub cache_read: Option<u64>,
    #[serde(default)]
    pub visible_output: Option<u64>,
    #[serde(default)]
    pub thinking: Option<u64>,
    #[serde(default)]
    pub billed_output: Option<u64>,
    #[serde(default)]
    pub total_tokens: Option<u64>,
    #[serde(default)]
    pub context_tokens: Option<u64>,
    #[serde(default)]
    pub delta_context: Option<i64>,
    #[serde(default)]
    pub ttft_ms: Option<f64>,
    #[serde(default)]
    pub decode_ms: Option<f64>,
    #[serde(default)]
    pub latency_ms: Option<f64>,
    #[serde(default)]
    pub tps_e2e: Option<f64>,
    #[serde(default)]
    pub tps_decode: Option<f64>,
    #[serde(default)]
    pub speed_regime_used: String,
    #[serde(default)]
    pub filter_reason: Option<String>,
    #[serde(default)]
    pub cache_event: Option<String>,
    #[serde(default)]
    pub cache_cause_label: Option<String>,
    #[serde(default)]
    pub wasted_tokens_est: Option<u64>,
    #[serde(default = "default_unattributed")]
    pub account_id: String,
    #[serde(default)]
    pub fp_short: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct UsageTurnRow {
    #[serde(default)]
    pub turn_number: u32,
    #[serde(default)]
    pub prompt_title: String,
    #[serde(default)]
    pub ts_ms: i64,
    #[serde(default)]
    pub steps: Vec<UsageStepRow>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UsageSessionDetail {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub project_label: String,
    #[serde(default)]
    pub short_code: String,
    #[serde(default = "default_lifecycle_idle")]
    pub lifecycle_state: String,
    #[serde(default = "default_true")]
    pub source_present: bool,
    #[serde(default = "default_unattributed")]
    pub account_id: String,
    #[serde(default)]
    pub account_segments: Vec<AccountSegment>,
    #[serde(default)]
    pub annotation: SessionAnnotation,
    #[serde(default)]
    pub lifecycle_events: Vec<LifecycleEvent>,
    #[serde(default)]
    pub step_series: Vec<StepSeriesPoint>,
    #[serde(default)]
    pub model_display: String,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub subagent_count: u32,
    #[serde(default)]
    pub turns_count: u32,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cache_hit_rate: f64,
    #[serde(default)]
    pub avg_ttft_ms: Option<f64>,
    #[serde(default)]
    pub tps_e2e: Option<f64>,
    #[serde(default)]
    pub tps_decode: Option<f64>,
    #[serde(default)]
    pub current_context: u64,
    #[serde(default)]
    pub cost_usd_est: f64,
    #[serde(default)]
    pub rollup_total_tokens: u64,
    #[serde(default)]
    pub rollup_cost_usd_est: f64,
    #[serde(default)]
    pub context_breakdown: Option<UsageActiveContext>,
    #[serde(default)]
    pub compactions: Vec<UsageCompactionEvent>,
    #[serde(default)]
    pub subagents: Vec<UsageSubagentRow>,
    #[serde(default)]
    pub turns: Vec<UsageTurnRow>,
    #[serde(default)]
    pub distinct_model_count: usize,
    #[serde(default)]
    pub models_used: Vec<UsageSessionModelUsed>,
    #[serde(default)]
    pub is_orchestrator: bool,
    #[serde(default)]
    pub orchestrator_roles: Option<UsageOrchestratorRoles>,
}

impl Default for UsageSessionDetail {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            title: String::new(),
            workspace: String::new(),
            project_id: String::new(),
            project_label: String::new(),
            short_code: String::new(),
            lifecycle_state: default_lifecycle_idle(),
            source_present: true,
            account_id: default_unattributed(),
            account_segments: Vec::new(),
            annotation: SessionAnnotation::default(),
            lifecycle_events: Vec::new(),
            step_series: Vec::new(),
            model_display: String::new(),
            parent_session_id: None,
            subagent_count: 0,
            turns_count: 0,
            total_tokens: 0,
            cache_hit_rate: 0.0,
            avg_ttft_ms: None,
            tps_e2e: None,
            tps_decode: None,
            current_context: 0,
            cost_usd_est: 0.0,
            rollup_total_tokens: 0,
            rollup_cost_usd_est: 0.0,
            context_breakdown: None,
            compactions: Vec::new(),
            subagents: Vec::new(),
            turns: Vec::new(),
            distinct_model_count: 0,
            models_used: Vec::new(),
            is_orchestrator: false,
            orchestrator_roles: None,
        }
    }
}

// Canonical contract formatting helpers:
// - exact vs estimated explicit badge text
// - null / missing -> "—" (NEVER 0!)
// - "unattributed" / "" -> "未归属"

pub fn precision_badge_text(precision: &str) -> &'static str {
    if precision.eq_ignore_ascii_case("exact_solo") {
        "独享直信"
    } else if precision.eq_ignore_ascii_case("exact") {
        "精确"
    } else {
        "估算"
    }
}

pub fn fmt_tokens_compact(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.2}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

pub fn fmt_opt_tokens(tokens: Option<u64>) -> String {
    match tokens {
        Some(v) => fmt_tokens_compact(v),
        None => "—".to_string(),
    }
}

pub fn fmt_opt_ms_sec(ms: Option<f64>) -> String {
    match ms.filter(|v| v.is_finite() && *v >= 0.0) {
        Some(v) if v >= 1000.0 => format!("{:.2}s", v / 1000.0),
        Some(v) => format!("{:.0}ms", v),
        None => "—".to_string(),
    }
}

pub fn fmt_opt_tps(tps: Option<f64>) -> String {
    match tps.filter(|v| v.is_finite() && *v >= 0.0) {
        Some(v) => format!("{v:.1} t/s"),
        None => "—".to_string(),
    }
}

pub fn fmt_opt_pct(pct: Option<f64>) -> String {
    match pct.filter(|v| v.is_finite()) {
        Some(v) => format!("{v:.1}%"),
        None => "—".to_string(),
    }
}

pub fn fmt_account_display(account_id: &str, accounts: &[UsageAccountSummary]) -> String {
    let trimmed = account_id.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unattributed") {
        return "未归属".to_string();
    }
    if let Some(found) = accounts.iter().find(|a| a.id == trimmed)
        && !found.label.trim().is_empty()
    {
        return found.label.clone();
    }
    if let Some(code) = trimmed
        .strip_prefix("draft:")
        .or_else(|| trimmed.strip_prefix("DRAFT:"))
    {
        let short: String = code.chars().take(8).collect();
        return if short.is_empty() {
            "未认领草稿".to_string()
        } else {
            format!("待认领 · {}", short.to_ascii_lowercase())
        };
    }
    trimmed.to_string()
}

pub fn session_short_code(short_code: &str, session_id: &str) -> String {
    let candidate = if !short_code.trim().is_empty() {
        short_code.trim()
    } else {
        session_id.trim()
    };
    let clean: String = candidate
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    if clean.is_empty() {
        "—".to_string()
    } else {
        clean
    }
}

/// Strips a redundant leading `[project]` bracket prefix (case-insensitive) from a session title
/// so formatted headings never repeat `[antigravity] [antigravity]...`.
pub fn strip_leading_project_prefix<'a>(project: &str, title: &'a str) -> &'a str {
    let proj = project.trim();
    let trimmed = title.trim();
    if proj.is_empty() || trimmed.is_empty() {
        return trimmed;
    }
    let Some(after_open) = trimmed.strip_prefix('[') else {
        return trimmed;
    };
    let Some(close_idx) = after_open.find(']') else {
        return trimmed;
    };
    let bracket_content = after_open[..close_idx].trim();
    if bracket_content.eq_ignore_ascii_case(proj) {
        let rest = after_open[close_idx + 1..].trim_start();
        if rest.is_empty() { trimmed } else { rest }
    } else {
        trimmed
    }
}

pub fn format_native_session_heading(
    project_label: &str,
    workspace: &str,
    title: &str,
    short_code: &str,
    session_id: &str,
) -> String {
    let project = if !project_label.trim().is_empty() {
        project_label.trim()
    } else if !workspace.trim().is_empty() {
        workspace
            .trim()
            .rsplit(['/', '\\'])
            .find(|s| !s.trim().is_empty())
            .unwrap_or(workspace.trim())
    } else {
        "未归类项目"
    };
    let raw_title = if title.trim().is_empty() {
        "未命名对话"
    } else {
        title.trim()
    };
    let clean_title = strip_leading_project_prefix(project, raw_title);
    let code = session_short_code(short_code, session_id);
    format!("[{project}] {clean_title} · {code}")
}

pub fn lifecycle_state_label(lifecycle_state: &str, source_present: bool) -> &'static str {
    if !source_present || lifecycle_state.eq_ignore_ascii_case("deleted_by_host") {
        return "源库已删 · 账本保留";
    }
    match lifecycle_state.trim().to_ascii_lowercase().as_str() {
        "active" => "运行中",
        "idle" => "静止",
        "killed" => "已中断",
        "archived_by_host" => "反重力已归档",
        _ => "静止",
    }
}

pub fn lifecycle_event_label(event_type: &str) -> &'static str {
    match event_type.trim().to_ascii_lowercase().as_str() {
        "created" => "创建对话",
        "account_switched" => "账号切换",
        "compacted" => "上下文压缩",
        "model_switched" => "切换模型",
        "forked" => "分支分叉",
        "killed" => "会话中断",
        "archived_by_host" => "反重力已归档",
        "restored_by_host" => "反重力已恢复",
        "deleted_by_host" => "源库已删 · 账本保留",
        _ => "状态变更",
    }
}

/// Formats an account's 16-hex SHA-256 fingerprint prefix into a safe 8-hex badge.
/// Never displays raw emails or non-hex strings.
pub fn fingerprint_short_display(fp: &str) -> String {
    let trimmed = fp.trim();
    if trimmed.is_empty() {
        return "未绑定".to_string();
    }
    if trimmed.contains('@') || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return "格式无效".to_string();
    }
    trimmed
        .chars()
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn core_status_defaults_and_proxy_profile_deserialization() {
        let status: CoreStatus = serde_json::from_str(
            r#"{
                "saved_proxy_profile_id": "main_exit",
                "saved_proxy_profile_name": "主线代理配置",
                "active_proxy_profile_id": "main_exit",
                "active_proxy_profile_name": "主线代理配置",
                "proxy_profile_valid": true,
                "proxy_profile_matches_selection": true,
                "is_admin": false,
                "hotspot_running": true,
                "hotspot_mode": "proxy",
                "hotspot_state": "on",
                "hotspot_gateway_ready": false,
                "hotspot_gateway_ip": "169.254.10.2",
                "hotspot_ssid": "Antigravity-AP",
                "hotspot_clients": 0,
                "hotspot_max_clients": 8,
                "proxy_profiles": [
                    {
                        "id": "main_exit",
                        "name": "主线代理配置",
                        "config": "proxy/main.yaml",
                        "target_group": "PROXY",
                        "exists": true,
                        "valid": true,
                        "selected": true,
                        "active": true
                    }
                ]
            }"#,
        )
        .expect("deserialize v0.7 CoreStatus");
        assert!(status.firefox_selected_profile_valid);
        assert_eq!(status.saved_proxy_profile_id, "main_exit");
        assert!(!status.hotspot_gateway_ready);
        assert_eq!(status.hotspot_gateway_ip, "169.254.10.2");
        assert_eq!(status.proxy_profiles.len(), 1);
        assert_eq!(
            status.proxy_profiles[0].selector_label(),
            "主线代理配置 (main_exit) · proxy/main.yaml"
        );
    }

    #[test]
    fn speed_uses_elapsed_time_and_core_restart_resets_baseline() {
        let mut tracker = RateTracker::default();
        let now = Instant::now();
        assert_eq!(tracker.sample(1, 100, 200, now), (0.0, 0.0, true));
        assert_eq!(
            tracker.sample(1, 500, 1400, now + Duration::from_secs(2)),
            (200.0, 600.0, false)
        );
        assert_eq!(
            tracker.sample(2, 10, 20, now + Duration::from_secs(3)),
            (0.0, 0.0, true)
        );
        assert_eq!(
            tracker.sample(2, 5, 10, now + Duration::from_secs(4)),
            (0.0, 0.0, true)
        );
    }

    #[test]
    fn null_connection_list_and_empty_host_are_supported() {
        let empty: ConnectionSnapshot =
            serde_json::from_str(r#"{"uploadTotal":10,"downloadTotal":20,"connections":null}"#)
                .unwrap();
        assert!(empty.connections.is_none());
        let item: Connection = serde_json::from_str(r#"{"metadata":{"network":"tcp","destinationIP":"2001:db8::1","destinationPort":"443"},"download":100}"#).unwrap();
        assert_eq!(item.destination(), "[2001:db8::1]:443");
    }

    #[test]
    fn units_do_not_confuse_bytes_and_bits() {
        assert_eq!(format_bytes(0.0), "0 B");
        assert_eq!(format_bytes(1536.0), "1.5 KB");
        assert_eq!(format_bytes(1048576.0), "1.0 MB");
    }

    #[test]
    fn strip_leading_project_prefix_deduplicates_safely() {
        assert_eq!(
            strip_leading_project_prefix("antigravity", "[antigravity]A002-Gui"),
            "A002-Gui"
        );
        assert_eq!(
            strip_leading_project_prefix("antigravity", "[ANTIGRAVITY]  优化树状栏"),
            "优化树状栏"
        );
        assert_eq!(
            strip_leading_project_prefix("antigravity", "[Skill OPS] 复盘"),
            "[Skill OPS] 复盘"
        );
        assert_eq!(
            strip_leading_project_prefix("antigravity", "[antigravity]"),
            "[antigravity]"
        );
        assert_eq!(strip_leading_project_prefix("antigravity", ""), "");
        assert_eq!(
            format_native_session_heading(
                "antigravity",
                "C:/Tools/antigravity-launcher",
                "[antigravity]A002-GUI Coding-01",
                "196ccea2",
                "196ccea2-xxxx",
            ),
            "[antigravity] A002-GUI Coding-01 · 196ccea2"
        );
    }
}
