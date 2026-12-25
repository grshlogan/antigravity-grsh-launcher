//! Local zero-credential usage account ledger, quota snapshots, family-share delta math,
//! and comment-preserving `[usage]` TOML document editors.
use crate::{
    ConfigError, Result, Usage, UsageAccount, UsagePriceOverride, atomic_write, owned_path, parse,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

const LEDGER_LIMIT_BYTES: u64 = 16 * 1024 * 1024;
const ACCOUNT_STATS_LIMIT_BYTES: u64 = 1024 * 1024;
const APP_STATE_FILE_LIMIT_BYTES: u64 = 1024 * 1024;
const AUTO_PROBE_STATUS_LIMIT_BYTES: u64 = 16 * 1024;
pub(crate) const ACCOUNT_STATS_FILENAME: &str = "account-stats.json";
pub(crate) const LEDGER_LOCK_FILENAME: &str = "usage-ledger.lock";
pub(crate) const LEDGER_LOCK_TIMEOUT_MS: u64 = 3_000;
pub(crate) const AUTO_PROBE_STATUS_FILENAME: &str = "quota-probe-status.json";
const MAX_SNAPSHOTS: usize = 20_000;
const FIVE_HOUR_MS: u64 = 5 * 3_600_000;
const WEEKLY_MS: u64 = 7 * 86_400_000;
const SAME_RESET_TOLERANCE_MS: u64 = 15 * 60_000;
const SOLO_WINDOW_LEAD_IN_MS: u64 = 10 * 60_000;
const THIRTY_DAYS_MS: f64 = 30.0 * 86_400_000.0;
const DERIVED_WEEKLY_DEFAULT_RATIO: f64 = 4.0;
pub(crate) const EPOCH_SENTINEL_MS: u64 = 86_400_000; // 1970-01-02T00:00:00Z

/// Classifies a model ID into `"gemini"` or `"3p"` quota pool (aligned with `script/usage/models.mjs`).
pub fn classify_quota_bucket(model_id: &str) -> &'static str {
    let lower = model_id.trim().to_ascii_lowercase();
    if [
        "gemini", "neon", "carbon", "helium", "hydrogen", "argon", "flash",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
    {
        "gemini"
    } else {
        "3p"
    }
}

pub(crate) struct DeletedQuotaSnapshot {
    pub snapshot: UsageQuotaSnapshot,
    pub baseline_removed: bool,
    pub solo_claim_removed: bool,
}

pub(crate) fn delete_quota_snapshot(
    ledger: &mut UsageLedgerFile,
    snapshot_id: &str,
) -> Option<DeletedQuotaSnapshot> {
    let pos = ledger
        .quota_snapshots
        .iter()
        .position(|s| s.id == snapshot_id)?;
    let snapshot = ledger.quota_snapshots.remove(pos);
    let baseline_removed = ledger.snapshot_baselines.remove(snapshot_id).is_some();
    let claims_before = ledger.solo_claimed_snapshot_ids.len();
    ledger
        .solo_claimed_snapshot_ids
        .retain(|id| id != snapshot_id);
    let solo_claim_removed = ledger.solo_claimed_snapshot_ids.len() != claims_before;
    Some(DeletedQuotaSnapshot {
        snapshot,
        baseline_removed,
        solo_claim_removed,
    })
}

fn default_ledger_schema() -> u32 {
    1
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SnapshotBaseline {
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub third_party_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub third_party_cost_usd: Option<f64>,
}

impl SnapshotBaseline {
    pub(crate) fn from_account_stats(stats: &AccountStatsCache) -> Self {
        Self {
            tokens: stats.attributed_tokens_total,
            cost_usd: clean_nonneg_f64(stats.attributed_cost_usd_est),
            gemini_tokens: stats.gemini_tokens_total,
            gemini_cost_usd: stats.gemini_cost_usd_est.map(clean_nonneg_f64),
            third_party_tokens: stats.third_party_tokens_total,
            third_party_cost_usd: stats.third_party_cost_usd_est.map(clean_nonneg_f64),
        }
    }

    pub(crate) fn pool_cost_and_tokens(&self, bucket: &str) -> (f64, u64) {
        if bucket == "3p" {
            let cost = self
                .third_party_cost_usd
                .map(clean_nonneg_f64)
                .unwrap_or(0.0);
            let tokens = self.third_party_tokens.unwrap_or(0);
            (cost, tokens)
        } else {
            let cost = self
                .gemini_cost_usd
                .map(clean_nonneg_f64)
                .unwrap_or_else(|| clean_nonneg_f64(self.cost_usd));
            let tokens = self.gemini_tokens.unwrap_or(self.tokens);
            (cost, tokens)
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AccountStatsCache {
    #[serde(default)]
    pub attributed_tokens_total: u64,
    #[serde(default)]
    pub attributed_cost_usd_est: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_tokens_total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_cost_usd_est: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub third_party_tokens_total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub third_party_cost_usd_est: Option<f64>,
}

impl AccountStatsCache {
    pub(crate) fn pool_cost_and_tokens(&self, bucket: &str) -> (f64, u64) {
        if bucket == "3p" {
            let cost = self
                .third_party_cost_usd_est
                .map(clean_nonneg_f64)
                .unwrap_or(0.0);
            let tokens = self.third_party_tokens_total.unwrap_or(0);
            (cost, tokens)
        } else {
            let cost = self
                .gemini_cost_usd_est
                .map(clean_nonneg_f64)
                .unwrap_or_else(|| clean_nonneg_f64(self.attributed_cost_usd_est));
            let tokens = self
                .gemini_tokens_total
                .unwrap_or(self.attributed_tokens_total);
            (cost, tokens)
        }
    }
}

fn clean_nonneg_f64(value: f64) -> f64 {
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        0.0
    }
}

fn default_solo_start_mode() -> String {
    "exact".into()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageSoloWindow {
    pub id: String,
    pub account_id: String,
    pub start_ms: u64,
    #[serde(default = "default_solo_start_mode")]
    pub start_mode: String,
    #[serde(default)]
    pub end_ms: Option<u64>,
    #[serde(default)]
    pub note: String,
    pub created_at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SoloAnomalyAlert {
    pub window_id: String,
    pub bucket: String,
    pub window: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub quota_drop_pct: f64,
    pub local_tokens: u64,
    pub local_cost_usd: f64,
    pub message: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageAutoProbeStatus {
    #[serde(default)]
    pub last_attempt_ms: u64,
    #[serde(default)]
    pub last_success_ms: Option<u64>,
    #[serde(default)]
    pub next_due_ms: Option<u64>,
    #[serde(default)]
    pub last_result: String,
    #[serde(default)]
    pub last_error_code: Option<String>,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default)]
    pub interval_min: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct UnclaimedFingerprint {
    pub fp_hash: String,
    pub short_code: String,
    pub draft_id: String,
    #[serde(default)]
    pub steps_count: usize,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub first_seen_ms: u64,
    #[serde(default)]
    pub last_seen_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct AccountStatsSidecar {
    #[serde(default = "default_ledger_schema")]
    pub schema_version: u32,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default)]
    pub account_totals: BTreeMap<String, AccountStatsCache>,
    #[serde(default)]
    pub unattributed_sessions: usize,
    #[serde(default)]
    pub unattributed_tokens: u64,
    #[serde(default)]
    pub unclaimed_fingerprints: Vec<UnclaimedFingerprint>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UsageQuotaSnapshot {
    pub id: String,
    pub account_id: String,
    pub bucket: String,
    pub window: String,
    pub remaining_pct: f64,
    pub reset_time_iso: Option<String>,
    pub recorded_at_ms: u64,
    pub source: String,
    #[serde(default)]
    pub last_seen_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UsageFamilyShare {
    pub window: String,
    pub pool_used_delta_pct: f64,
    pub my_est_pct: f64,
    pub others_est_pct: f64,
    pub budget_pct: f64,
    pub level: String,
    pub precision: String,
    #[serde(default)]
    pub formula_id: String,
    #[serde(default)]
    pub truncated_by_pool_cap: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UsageCalibrationEstimate {
    pub formula_id: String,
    pub label: String,
    pub window: String,
    pub bucket: String,
    pub pool_capacity_usd_est: f64,
    pub sample_count: usize,
    pub contamination_warning: bool,
    pub pool_used_delta_pct: f64,
    pub my_est_pct: f64,
    pub others_est_pct: f64,
    pub budget_pct: f64,
    pub level: String,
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UsageAccountSummary {
    pub id: String,
    pub label: String,
    pub tier: String,
    pub is_family_pool: bool,
    pub share_budget_pct: f64,
    #[serde(default)]
    pub auto_match_fingerprint: String,
    pub attributed_tokens_total: u64,
    pub attributed_cost_usd_est: f64,
    pub latest_quota_5h: Option<UsageQuotaSnapshot>,
    pub latest_quota_weekly: Option<UsageQuotaSnapshot>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_weekly_pool_usd: Option<f64>,
    #[serde(default)]
    pub effective_manual_weekly_pool_usd: f64,
    #[serde(default)]
    pub is_currently_solo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_solo_window_id: Option<String>,
    #[serde(default)]
    pub solo_anomalies: Vec<SoloAnomalyAlert>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UsageLedger {
    pub active_account_id: String,
    pub quota_auto_cli: bool,
    pub usd_cny_rate: f64,
    pub pricing_overrides: Vec<UsagePriceOverride>,
    pub accounts: Vec<UsageAccountSummary>,
    pub unattributed_sessions: usize,
    pub unattributed_tokens: u64,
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UsageLedgerFile {
    #[serde(default = "default_ledger_schema")]
    pub schema_version: u32,
    #[serde(default)]
    pub quota_snapshots: Vec<UsageQuotaSnapshot>,
    #[serde(default)]
    pub snapshot_baselines: BTreeMap<String, SnapshotBaseline>,
    #[serde(default)]
    pub session_accounts: BTreeMap<String, String>,
    #[serde(default)]
    pub account_stats_cache: BTreeMap<String, AccountStatsCache>,
    #[serde(default)]
    pub unattributed_sessions: usize,
    #[serde(default)]
    pub unattributed_tokens: u64,
    #[serde(default)]
    pub unclaimed_fingerprints: Vec<UnclaimedFingerprint>,
    #[serde(default)]
    pub solo_claimed_snapshot_ids: Vec<String>,
    #[serde(default)]
    pub solo_windows: Vec<UsageSoloWindow>,
    #[serde(default)]
    pub account_fingerprint_anchors: BTreeMap<String, u64>,
}

impl Default for UsageLedgerFile {
    fn default() -> Self {
        Self {
            schema_version: 1,
            quota_snapshots: Vec::new(),
            snapshot_baselines: BTreeMap::new(),
            session_accounts: BTreeMap::new(),
            account_stats_cache: BTreeMap::new(),
            unattributed_sessions: 0,
            unattributed_tokens: 0,
            unclaimed_fingerprints: Vec::new(),
            solo_claimed_snapshot_ids: Vec::new(),
            solo_windows: Vec::new(),
            account_fingerprint_anchors: BTreeMap::new(),
        }
    }
}

/// Exclusive cross-process lock guard for `<data_dir>/usage-ledger.lock` (Contract v1.6 §2).
/// Stale orphan lock files left by crashed processes are naturally reclaimed on open+lock.
pub(crate) struct UsageLedgerLock {
    file: Option<File>,
    path: PathBuf,
}

impl Drop for UsageLedgerLock {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) fn acquire_usage_ledger_lock(
    root: &Path,
    state_dir: &Path,
    timeout_ms: u64,
) -> Result<UsageLedgerLock> {
    let dir = owned_path(root, &state_dir.to_string_lossy())?;
    crate::profile::reject_reparse(root, &dir)?;
    fs::create_dir_all(&dir).map_err(|_| {
        ConfigError::new(
            "CONTROL_BUSY",
            LEDGER_LOCK_FILENAME,
            "无法访问本机用量账本锁目录。",
        )
    })?;
    crate::profile::reject_reparse(root, &dir)?;
    let lock_path = owned_path(root, &dir.join(LEDGER_LOCK_FILENAME).to_string_lossy())?;
    crate::profile::reject_reparse(root, &lock_path)?;

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut backoff_ms = 25_u64;
    loop {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        if let Ok(mut file) = options.open(&lock_path)
            && file.try_lock().is_ok()
        {
            let _ = file.set_len(0);
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let meta = format!(
                "{{\"pid\":{},\"acquired_at_ms\":{now_ms}}}",
                std::process::id()
            );
            let _ = file.write_all(meta.as_bytes());
            let _ = file.flush();
            return Ok(UsageLedgerLock {
                file: Some(file),
                path: lock_path,
            });
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(ConfigError::new(
                "CONTROL_BUSY",
                LEDGER_LOCK_FILENAME,
                "本机用量账本正在被另一操作写入，请稍后重试。",
            ));
        }
        let remain = deadline.saturating_duration_since(now);
        thread::sleep(Duration::from_millis(backoff_ms).min(remain));
        backoff_ms = (backoff_ms * 2).min(100);
    }
}

pub(crate) fn load_auto_probe_status(
    root: &Path,
    state_dir: &Path,
) -> Option<UsageAutoProbeStatus> {
    let path = state_dir.join(AUTO_PROBE_STATUS_FILENAME);
    if crate::profile::reject_reparse(root, &path).is_err()
        || owned_path(root, &path.to_string_lossy()).is_err()
    {
        return None;
    }
    let text = read_bounded_utf8(&path, AUTO_PROBE_STATUS_LIMIT_BYTES)?;
    serde_json::from_str::<UsageAutoProbeStatus>(text.trim_start_matches('\u{feff}')).ok()
}

pub(crate) fn save_auto_probe_status(
    root: &Path,
    state_dir: &Path,
    status: &UsageAutoProbeStatus,
) -> Result<()> {
    let dir = owned_path(root, &state_dir.to_string_lossy())?;
    crate::profile::reject_reparse(root, &dir)?;
    fs::create_dir_all(&dir).map_err(|_| {
        ConfigError::new(
            "FILE_WRITE",
            AUTO_PROBE_STATUS_FILENAME,
            "无法建立用量状态目录。",
        )
    })?;
    let path = owned_path(
        root,
        &dir.join(AUTO_PROBE_STATUS_FILENAME).to_string_lossy(),
    )?;
    crate::profile::reject_reparse(root, &path)?;
    let bytes = serde_json::to_vec_pretty(status).map_err(|_| {
        ConfigError::new(
            "SERIALIZE",
            AUTO_PROBE_STATUS_FILENAME,
            "无法序列化自动探测状态。",
        )
    })?;
    atomic_write(&path, &bytes)
}

/// Appends a new official `cli` quota snapshot while folding flat runs (`>= 2` identical tail reads
/// in the same reset cycle with pool delta cost `< $0.01`) in place (Contract v1.6 §2).
pub(crate) fn append_cli_quota_snapshot_with_folding(
    ledger: &mut UsageLedgerFile,
    snap: UsageQuotaSnapshot,
    baseline: SnapshotBaseline,
) {
    let mut matching_indices = ledger
        .quota_snapshots
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.account_id == snap.account_id && s.bucket == snap.bucket && s.window == snap.window
        })
        .collect::<Vec<_>>();
    matching_indices.sort_by_key(|(idx, s)| (s.recorded_at_ms, *idx));

    let can_fold = if matching_indices.len() >= 2 && snap.source == "cli" {
        let prev = matching_indices[matching_indices.len() - 2].1;
        let tail_idx = matching_indices[matching_indices.len() - 1].0;
        let tail = &ledger.quota_snapshots[tail_idx];
        let prev_bl = ledger.snapshot_baselines.get(&prev.id);
        let tail_bl = ledger.snapshot_baselines.get(&tail.id);
        let cost_flat = match (prev_bl, tail_bl) {
            (Some(p_bl), Some(t_bl)) => {
                let (p_cost, _) = p_bl.pool_cost_and_tokens(&snap.bucket);
                let (t_cost, _) = t_bl.pool_cost_and_tokens(&snap.bucket);
                let (n_cost, _) = baseline.pool_cost_and_tokens(&snap.bucket);
                (t_cost - p_cost).abs() < 0.01 && (n_cost - t_cost).abs() < 0.01
            }
            _ => false,
        };
        if prev.source == "cli"
            && tail.source == "cli"
            && snap.recorded_at_ms >= tail.recorded_at_ms
            && (tail.remaining_pct - prev.remaining_pct).abs() < 0.01
            && (snap.remaining_pct - tail.remaining_pct).abs() < 0.01
            && same_reset_cycle(
                prev.reset_time_iso.as_deref(),
                tail.reset_time_iso.as_deref(),
            )
            && same_reset_cycle(
                tail.reset_time_iso.as_deref(),
                snap.reset_time_iso.as_deref(),
            )
            && cost_flat
        {
            Some(tail_idx)
        } else {
            None
        }
    } else {
        None
    };

    if let Some(tail_idx) = can_fold {
        let tail_id = ledger.quota_snapshots[tail_idx].id.clone();
        let tail = &mut ledger.quota_snapshots[tail_idx];
        tail.recorded_at_ms = snap.recorded_at_ms;
        tail.last_seen_at_ms = Some(snap.recorded_at_ms);
        if snap.reset_time_iso.is_some() {
            tail.reset_time_iso = snap.reset_time_iso;
        }
        ledger.snapshot_baselines.insert(tail_id, baseline);
    } else {
        ledger.snapshot_baselines.insert(snap.id.clone(), baseline);
        ledger.quota_snapshots.push(snap);
    }
}

#[cfg(test)]
thread_local! {
    static TEST_APP_STATE_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct TestAppStateDirGuard {
    prev: Option<PathBuf>,
}

#[cfg(test)]
impl TestAppStateDirGuard {
    pub(crate) fn new(dir: PathBuf) -> Self {
        let prev = TEST_APP_STATE_DIR.with(|cell| cell.borrow_mut().replace(dir));
        Self { prev }
    }
}

#[cfg(test)]
impl Drop for TestAppStateDirGuard {
    fn drop(&mut self) {
        TEST_APP_STATE_DIR.with(|cell| *cell.borrow_mut() = self.prev.take());
    }
}

/// Computes the canonical 16-hex SHA-256 prefix for Antigravity login fingerprint (Contract §8.2).
/// Plaintext inputs live strictly in memory and are never logged, persisted, or serialized.
pub fn compute_canonical_fingerprint(
    username: Option<&str>,
    scope: Option<&str>,
) -> Option<String> {
    let u = username
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty());
    let s = scope.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let canonical = match (u, s) {
        (Some(u), Some(s)) => format!("v1:u:{u}|s:{s}"),
        (Some(u), None) => format!("v1:u:{u}"),
        (None, Some(s)) => format!("v1:s:{s}"),
        (None, None) => return None,
    };
    Some(crate::hash_bytes(canonical.as_bytes())[..16].to_owned())
}

fn read_bounded_utf8(path: &Path, limit: u64) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    Some(text.trim_start_matches('\u{feff}').to_owned())
}

pub fn detect_fingerprint_in_dir(dir: &Path) -> Option<String> {
    let username = read_bounded_utf8(&dir.join("app_storage.json"), APP_STATE_FILE_LIMIT_BYTES)
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|val| {
            val.get("agy.onboarding.lastLoginUsername")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
    let scope = read_bounded_utf8(
        &dir.join("credential-user-scope"),
        APP_STATE_FILE_LIMIT_BYTES,
    );
    compute_canonical_fingerprint(username.as_deref(), scope.as_deref())
}

pub(crate) fn effective_app_state_dir_override() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_APP_STATE_DIR.with(|cell| cell.borrow().clone()) {
        return Some(dir);
    }
    std::env::var_os("AG_USAGE_APP_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn detect_current_fingerprint_for_dir(override_dir: Option<&Path>) -> Option<String> {
    let dir = effective_app_state_dir_override()
        .or_else(|| override_dir.map(Path::to_path_buf))
        .or_else(|| {
            std::env::var_os("APPDATA")
                .filter(|v| !v.is_empty())
                .map(|v| PathBuf::from(v).join("Antigravity"))
        })?;
    detect_fingerprint_in_dir(&dir)
}

pub fn detect_current_fingerprint() -> Option<String> {
    detect_current_fingerprint_for_dir(None)
}

pub(crate) fn load_ledger_file(root: &Path, path: &Path) -> Result<UsageLedgerFile> {
    crate::profile::reject_reparse(root, path)?;
    owned_path(root, &path.to_string_lossy())?;
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(UsageLedgerFile::default());
        }
        Err(_) => {
            return Err(ConfigError::new(
                "USAGE_LEDGER_READ",
                "usage-ledger.json",
                "无法读取本机用量账本。",
            ));
        }
    };
    let mut bytes = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(LEDGER_LIMIT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            ConfigError::new(
                "USAGE_LEDGER_READ",
                "usage-ledger.json",
                "读取本机用量账本失败。",
            )
        })?;
    if bytes.len() as u64 > LEDGER_LIMIT_BYTES {
        return Err(ConfigError::new(
            "USAGE_LEDGER_SIZE",
            "usage-ledger.json",
            "本机用量账本超过大小上限。",
        ));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        ConfigError::new(
            "USAGE_LEDGER_CORRUPT",
            "usage-ledger.json",
            "本机用量账本不是有效 UTF-8。",
        )
    })?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| {
        ConfigError::new(
            "USAGE_LEDGER_CORRUPT",
            "usage-ledger.json",
            "本机用量账本 JSON 损坏。",
        )
    })
}

pub(crate) fn save_ledger_file(
    root: &Path,
    path: &Path,
    ledger: &mut UsageLedgerFile,
) -> Result<()> {
    crate::profile::reject_reparse(root, path)?;
    owned_path(root, &path.to_string_lossy())?;
    if ledger.quota_snapshots.len() > MAX_SNAPSHOTS {
        let excess = ledger.quota_snapshots.len() - MAX_SNAPSHOTS;
        ledger.quota_snapshots.drain(0..excess);
        let retained: std::collections::HashSet<&str> = ledger
            .quota_snapshots
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        ledger
            .snapshot_baselines
            .retain(|k, _| retained.contains(k.as_str()));
        ledger
            .solo_claimed_snapshot_ids
            .retain(|id| retained.contains(id.as_str()));
    }
    let bytes = serde_json::to_vec_pretty(ledger).map_err(|_| {
        ConfigError::new(
            "USAGE_LEDGER_WRITE",
            "usage-ledger.json",
            "无法序列化本机用量账本。",
        )
    })?;
    atomic_write(path, &bytes)
}

pub(crate) fn load_account_stats_sidecar(
    root: &Path,
    state_dir: &Path,
) -> Result<Option<AccountStatsSidecar>> {
    let path = state_dir.join(ACCOUNT_STATS_FILENAME);
    crate::profile::reject_reparse(root, &path)?;
    owned_path(root, &path.to_string_lossy())?;
    let mut file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let mut bytes = Vec::new();
    if std::io::Read::by_ref(&mut file)
        .take(ACCOUNT_STATS_LIMIT_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > ACCOUNT_STATS_LIMIT_BYTES
    {
        return Ok(None);
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(None);
    };
    Ok(serde_json::from_str::<AccountStatsSidecar>(text.trim_start_matches('\u{feff}')).ok())
}

pub(crate) fn merge_account_stats_sidecar(
    root: &Path,
    state_dir: &Path,
    ledger: &mut UsageLedgerFile,
) -> Result<bool> {
    let Some(sidecar) = load_account_stats_sidecar(root, state_dir)? else {
        return Ok(false);
    };
    let mut cache = BTreeMap::new();
    for (id, entry) in sidecar.account_totals {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            continue;
        }
        cache.insert(
            trimmed.to_owned(),
            AccountStatsCache {
                attributed_tokens_total: entry.attributed_tokens_total,
                attributed_cost_usd_est: clean_nonneg_f64(entry.attributed_cost_usd_est),
                gemini_tokens_total: entry.gemini_tokens_total,
                gemini_cost_usd_est: entry.gemini_cost_usd_est.map(clean_nonneg_f64),
                third_party_tokens_total: entry.third_party_tokens_total,
                third_party_cost_usd_est: entry.third_party_cost_usd_est.map(clean_nonneg_f64),
            },
        );
    }
    ledger.account_stats_cache = cache;
    ledger.unattributed_sessions = sidecar.unattributed_sessions;
    ledger.unattributed_tokens = sidecar.unattributed_tokens;
    ledger.unclaimed_fingerprints = sidecar
        .unclaimed_fingerprints
        .into_iter()
        .filter(|u| crate::valid_usage_fingerprint(&u.fp_hash))
        .collect();
    Ok(true)
}

pub(crate) fn remove_account_from_stats_sidecar(
    root: &Path,
    state_dir: &Path,
    account_id: &str,
    reassigned_sessions: usize,
) -> Result<()> {
    let path = state_dir.join(ACCOUNT_STATS_FILENAME);
    let Some(mut sidecar) = load_account_stats_sidecar(root, state_dir)? else {
        return Ok(());
    };
    let Some(removed) = sidecar.account_totals.remove(account_id) else {
        return Ok(());
    };
    sidecar.unattributed_tokens = sidecar
        .unattributed_tokens
        .saturating_add(removed.attributed_tokens_total);
    if reassigned_sessions > 0 {
        sidecar.unattributed_sessions = sidecar
            .unattributed_sessions
            .saturating_add(reassigned_sessions);
    }
    let bytes = serde_json::to_vec(&sidecar).map_err(|_| {
        ConfigError::new(
            "USAGE_LEDGER_WRITE",
            ACCOUNT_STATS_FILENAME,
            "无法序列化账号汇总缓存。",
        )
    })?;
    atomic_write(&path, &bytes)
}

fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: i64) -> Option<i64> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + day - 1 - 719_468
}

fn parse_exact_digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut val = 0_i64;
    for &b in bytes {
        val = val.checked_mul(10)?.checked_add(i64::from(b - b'0'))?;
    }
    Some(val)
}

fn parse_frac_ms(frac: &str) -> Option<i64> {
    if frac.is_empty() {
        return Some(0);
    }
    if frac.len() > 9 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let b = frac.as_bytes();
    let d0 = i64::from(b[0] - b'0');
    let d1 = b.get(1).map_or(0, |c| i64::from(*c - b'0'));
    let d2 = b.get(2).map_or(0, |c| i64::from(*c - b'0'));
    Some(d0 * 100 + d1 * 10 + d2)
}

/// Returns the local OS timezone offset from UTC in minutes (east positive, e.g. UTC+8 -> `+480`).
pub fn local_timezone_offset_minutes() -> i32 {
    #[cfg(windows)]
    {
        crate::win32::local_timezone_offset_minutes()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Parses compatible RFC 3339 / ISO-8601 / local datetime strings into epoch milliseconds.
///
/// Supported forms (strictly validated; rejects ambiguous or invalid input):
/// - With timezone (`Z`, `z`, `±HH:MM`, `±HHMM`): `2026-12-22T01:00:00+08:00`, `2026-12-21T17:00:00Z`
/// - Local datetime (uses `default_local_offset_min`): `2026-12-22T01:00`, `2026-12-22T01:00:00`,
///   `2026-12-22 01:00`, `2026-12-22 01:00:00`, `2026/12/22 01:00`, `2026-12-22_01:00`
pub fn parse_flexible_datetime_ms(input: &str, default_local_offset_min: i32) -> Option<u64> {
    let s = input.trim_matches(|c: char| c.is_ascii_whitespace());
    if s.is_empty() || !s.is_ascii() || !(-1439..=1439).contains(&default_local_offset_min) {
        return None;
    }
    let bytes = s.as_bytes();
    // Strict YYYY<sep>MM<sep>DD (4-2-2 digits, '-' or '/', no mixing)
    if bytes.len() < 16 {
        return None;
    }
    let year = parse_exact_digits(&bytes[0..4])?;
    let date_sep = bytes[4];
    if date_sep != b'-' && date_sep != b'/' {
        return None;
    }
    let month = parse_exact_digits(&bytes[5..7])?;
    if bytes[7] != date_sep {
        return None;
    }
    let day = parse_exact_digits(&bytes[8..10])?;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month)?;
    if !(1..=max_day).contains(&day) {
        return None;
    }
    let dt_sep = bytes[10];
    if !matches!(dt_sep, b'T' | b't' | b' ' | b'_') {
        return None;
    }
    // Strict HH:MM[:SS][.frac][tz]
    let rest = &s[11..];
    let rb = rest.as_bytes();
    if rb.len() < 5 || rb[2] != b':' {
        return None;
    }
    let hour = parse_exact_digits(&rb[0..2])?;
    let minute = parse_exact_digits(&rb[3..5])?;
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    let mut pos = 5;
    let second = if rb.get(pos) == Some(&b':') {
        if pos + 3 > rb.len() {
            return None;
        }
        let sec = parse_exact_digits(&rb[pos + 1..pos + 3])?;
        if !(0..60).contains(&sec) {
            return None;
        }
        pos += 3;
        sec
    } else {
        0
    };
    let millis = if rb.get(pos) == Some(&b'.') {
        let start = pos + 1;
        let mut end = start;
        while end < rb.len() && rb[end].is_ascii_digit() {
            end += 1;
        }
        if end == start {
            return None;
        }
        let ms = parse_frac_ms(&rest[start..end])?;
        pos = end;
        ms
    } else {
        0
    };
    let tz = &rest[pos..];
    let offset_ms: i64 = if tz.is_empty() {
        i64::from(default_local_offset_min) * 60_000
    } else if tz == "Z" || tz == "z" {
        0
    } else {
        let tb = tz.as_bytes();
        let sign = match tb.first()? {
            b'+' => 1_i64,
            b'-' => -1_i64,
            _ => return None,
        };
        let (oh, om) = if tb.len() == 6 && tb[3] == b':' {
            (
                parse_exact_digits(&tb[1..3])?,
                parse_exact_digits(&tb[4..6])?,
            )
        } else if tb.len() == 5 {
            (
                parse_exact_digits(&tb[1..3])?,
                parse_exact_digits(&tb[3..5])?,
            )
        } else {
            return None;
        };
        if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
            return None;
        }
        sign * (oh * 3600 + om * 60) * 1000
    };
    let days = days_from_civil(year, month, day);
    let local_ms = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?
        .checked_mul(1000)?
        .checked_add(millis)?;
    let utc_ms = local_ms.checked_sub(offset_ms)?;
    u64::try_from(utc_ms).ok()
}

/// Parses ISO-8601 UTC or fixed-offset timestamps (`Z`, `+00:00`, `±HH:MM`) into signed epoch milliseconds.
pub(crate) fn parse_iso_ms(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    let (core, offset_ms): (&str, i64) = if let Some(rest) = trimmed.strip_suffix('Z') {
        (rest, 0)
    } else if let Some(rest) = trimmed.strip_suffix('z') {
        (rest, 0)
    } else if trimmed.len() >= 6 {
        let split = trimmed.len() - 6;
        let suffix = trimmed.get(split..)?;
        let sign = match suffix.as_bytes().first()? {
            b'+' => 1_i64,
            b'-' => -1_i64,
            _ => return None,
        };
        if suffix.as_bytes().get(3) != Some(&b':') {
            return None;
        }
        let oh: i64 = suffix.get(1..3)?.parse().ok()?;
        let om: i64 = suffix.get(4..6)?.parse().ok()?;
        if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
            return None;
        }
        (trimmed.get(..split)?, sign * (oh * 3600 + om * 60) * 1000)
    } else {
        return None;
    };
    let (date, time) = core.split_once('T')?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    if d.next().is_some() || !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month)?;
    if !(1..=max_day).contains(&day) {
        return None;
    }
    let (time, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut t = time.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let minute: i64 = t.next()?.parse().ok()?;
    let second: i64 = t.next()?.parse().ok()?;
    if t.next().is_some()
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
        || !(0..60).contains(&second)
    {
        return None;
    }
    let millis = parse_frac_ms(frac)?;
    let days = days_from_civil(year, month, day);
    let utc_ms = ((days * 24 + hour) * 60 * 60 + minute * 60 + second) * 1000 + millis - offset_ms;
    Some(utc_ms)
}

/// Validates optional `reset_time_iso` and filters epoch sentinel values (`<= 1970-01-02T00:00:00Z`) to `None`.
#[cfg(test)]
pub(crate) fn normalize_reset_time_iso(raw: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let ms = parse_iso_ms(raw).ok_or_else(|| {
        ConfigError::new(
            "CONFIG_INVALID",
            "reset_time_iso",
            "重置时间格式无效，须为 ISO-8601 时间戳。",
        )
    })?;
    if ms <= EPOCH_SENTINEL_MS as i64 {
        Ok(None)
    } else {
        Ok(Some(raw.to_owned()))
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

pub fn default_weekly_pool_usd(tier: &str) -> f64 {
    match tier {
        "ultra" => 2400.0,
        "pro" => 400.0,
        _ => 200.0,
    }
}

pub fn effective_manual_weekly_pool_usd(account: &UsageAccount) -> f64 {
    account
        .manual_weekly_pool_usd
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or_else(|| default_weekly_pool_usd(&account.tier))
}

fn effective_manual_window_capacity_usd(account: &UsageAccount, window: &str) -> f64 {
    let weekly = effective_manual_weekly_pool_usd(account);
    match window {
        "5h" => weekly / DERIVED_WEEKLY_DEFAULT_RATIO,
        _ => weekly,
    }
}

pub(crate) fn same_reset_cycle(a: Option<&str>, b: Option<&str>) -> bool {
    match (a.and_then(parse_iso_ms), b.and_then(parse_iso_ms)) {
        (Some(ta), Some(tb)) => ta.abs_diff(tb) <= SAME_RESET_TOLERANCE_MS,
        _ => true,
    }
}

pub(crate) fn is_refill_jump(
    prev_rem: f64,
    next_rem: f64,
    prev_reset_iso: Option<&str>,
    next_reset_iso: Option<&str>,
) -> bool {
    !same_reset_cycle(prev_reset_iso, next_reset_iso) || (next_rem - prev_rem) >= 10.0
}

fn window_duration_ms(window: &str) -> Option<u64> {
    match window {
        "5h" => Some(FIVE_HOUR_MS),
        "weekly" => Some(WEEKLY_MS),
        _ => None,
    }
}

struct ResolvedWindowPair<'a> {
    window: &'a str,
    bucket: &'static str,
    pool_raw: f64,
    effective_delta_usd: f64,
}

fn resolve_window_pair<'a>(
    account: &UsageAccount,
    ledger: &UsageLedgerFile,
    window: &'a str,
    allow_solo_account: bool,
) -> Option<ResolvedWindowPair<'a>> {
    if !account.is_family_pool && !allow_solo_account {
        return None;
    }
    let window_duration = window_duration_ms(window)?;

    // Pick the bucket ("gemini" or "3p") whose latest valid same-cycle pair is most recent;
    // on equal timestamps (e.g. from `ProbeUsageQuotaCli`), prefer the bucket with larger
    // pool drop so an idle bucket never masks an active bucket, and prefer "gemini" on equal drop.
    let mut best: Option<(
        u64,
        f64,
        &'static str,
        &UsageQuotaSnapshot,
        &UsageQuotaSnapshot,
    )> = None;
    for bucket in ["gemini", "3p"] {
        let mut series: Vec<(usize, &UsageQuotaSnapshot)> = ledger
            .quota_snapshots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.account_id == account.id && s.window == window && s.bucket == bucket)
            .collect();
        if series.len() < 2 {
            continue;
        }
        series.sort_by_key(|(idx, s)| (s.recorded_at_ms, *idx));
        let latest = series[series.len() - 1].1;
        let mut baseline = latest;
        let mut next_snap = latest;
        for (_, candidate) in series[..series.len() - 1].iter().rev() {
            if latest
                .recorded_at_ms
                .saturating_sub(candidate.recorded_at_ms)
                > window_duration
            {
                break;
            }
            if !same_reset_cycle(
                candidate.reset_time_iso.as_deref(),
                latest.reset_time_iso.as_deref(),
            ) {
                break;
            }
            // Only cut the cycle baseline when reset_time advances or remaining jumps >= 10%.
            if is_refill_jump(
                candidate.remaining_pct,
                next_snap.remaining_pct,
                candidate.reset_time_iso.as_deref(),
                next_snap.reset_time_iso.as_deref(),
            ) {
                break;
            }
            baseline = candidate;
            next_snap = candidate;
        }
        if baseline.id == latest.id {
            continue;
        }
        let drop = (baseline.remaining_pct - latest.remaining_pct).clamp(0.0, 100.0);
        let is_better = match best {
            None => true,
            Some((best_ts, best_drop, _, _, _)) => {
                latest.recorded_at_ms > best_ts
                    || (latest.recorded_at_ms == best_ts && drop > best_drop)
            }
        };
        if is_better {
            best = Some((latest.recorded_at_ms, drop, bucket, baseline, latest));
        }
    }

    let (_, _, winning_bucket, baseline, latest) = best?;
    let pool_raw = (baseline.remaining_pct - latest.remaining_pct).clamp(0.0, 100.0);
    let base_stats = ledger
        .snapshot_baselines
        .get(&baseline.id)
        .cloned()
        .unwrap_or_default();
    let (base_cost, base_tokens) = base_stats.pool_cost_and_tokens(winning_bucket);
    let (effective_cost, effective_tokens) =
        if let Some(curr_stats) = ledger.snapshot_baselines.get(&latest.id) {
            curr_stats.pool_cost_and_tokens(winning_bucket)
        } else {
            let live_stats = ledger
                .account_stats_cache
                .get(&account.id)
                .cloned()
                .unwrap_or_default();
            live_stats.pool_cost_and_tokens(winning_bucket)
        };
    let delta_cost = (effective_cost - base_cost).max(0.0);
    let delta_tokens = effective_tokens.saturating_sub(base_tokens);
    let effective_delta_usd = if delta_cost > 0.0 {
        delta_cost
    } else if delta_tokens > 0 {
        (delta_tokens as f64 / 1_000_000.0) * 3.0
    } else {
        0.0
    };
    Some(ResolvedWindowPair {
        window,
        bucket: winning_bucket,
        pool_raw,
        effective_delta_usd,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_calibration_estimate(
    formula_id: &str,
    label: &str,
    pair: &ResolvedWindowPair<'_>,
    capacity_usd: f64,
    sample_count: usize,
    contamination_warning: bool,
    budget_pct: f64,
    median_delta_pool_pct: Option<f64>,
    r_squared: Option<f64>,
    calibration_method: &str,
) -> UsageCalibrationEstimate {
    let my_raw_unclamped = if capacity_usd > 0.0 {
        (pair.effective_delta_usd / capacity_usd) * 100.0
    } else {
        0.0
    };
    let truncated_by_pool_cap = my_raw_unclamped > pair.pool_raw + 0.5;
    let my_raw = my_raw_unclamped.clamp(0.0, pair.pool_raw);
    let pool_used_delta_pct = round1(pair.pool_raw);
    let my_est_pct = round1(my_raw).min(pool_used_delta_pct);
    let others_est_pct = round1((pool_used_delta_pct - my_est_pct).max(0.0));
    let level = if budget_pct <= 0.0 {
        if my_est_pct > 0.0 { "over" } else { "ok" }
    } else if my_est_pct >= budget_pct {
        "over"
    } else if my_est_pct >= budget_pct * 0.8 {
        "warn"
    } else {
        "ok"
    };
    let (effective_delta_pool_pct, uncertainty_pct_est, snr_level) = match median_delta_pool_pct {
        None => (pool_used_delta_pct, 0.0, "reference"),
        Some(med_delta) => {
            let eff = round1(med_delta);
            let uncertainty = if eff > 0.0 {
                round1(100.0 / eff).min(100.0)
            } else {
                100.0
            };
            let snr = if eff >= 10.0 {
                "high"
            } else if eff >= 5.0 {
                "medium"
            } else {
                "low"
            };
            (eff, uncertainty, snr)
        }
    };
    UsageCalibrationEstimate {
        formula_id: formula_id.into(),
        label: label.into(),
        window: pair.window.into(),
        bucket: pair.bucket.into(),
        pool_capacity_usd_est: round2(capacity_usd),
        sample_count,
        contamination_warning,
        pool_used_delta_pct,
        my_est_pct,
        others_est_pct,
        budget_pct,
        level: level.into(),
        precision: "estimated".into(),
        effective_delta_pool_pct,
        uncertainty_pct_est,
        snr_level: snr_level.into(),
        r_squared,
        truncated_by_pool_cap,
        calibration_method: calibration_method.into(),
    }
}

#[derive(Clone, Debug)]
struct CalibrationSample {
    delta_pool_pct: f64,
    delta_usd: f64,
    ts_ms: u64,
}

#[derive(Clone, Debug)]
struct WlsFitResult {
    capacity_usd: f64,
    sample_count: usize,
    contamination_warning: bool,
    median_delta_pool_pct: f64,
    r_squared: Option<f64>,
}

fn eval_calibration_pair(
    prev: &UsageQuotaSnapshot,
    curr: &UsageQuotaSnapshot,
    bucket: &str,
    window_duration: u64,
    min_delta_pool_pct: f64,
    ledger: &UsageLedgerFile,
) -> Option<CalibrationSample> {
    if prev.source != "cli" || curr.source != "cli" {
        return None;
    }
    if curr.recorded_at_ms.saturating_sub(prev.recorded_at_ms) > window_duration {
        return None;
    }
    if !same_reset_cycle(
        prev.reset_time_iso.as_deref(),
        curr.reset_time_iso.as_deref(),
    ) {
        return None;
    }
    if is_refill_jump(
        prev.remaining_pct,
        curr.remaining_pct,
        prev.reset_time_iso.as_deref(),
        curr.reset_time_iso.as_deref(),
    ) {
        return None;
    }
    let delta_pool_pct = prev.remaining_pct - curr.remaining_pct;
    if delta_pool_pct < min_delta_pool_pct {
        return None;
    }
    let (Some(prev_stats), Some(curr_stats)) = (
        ledger.snapshot_baselines.get(&prev.id),
        ledger.snapshot_baselines.get(&curr.id),
    ) else {
        return None;
    };
    let (prev_cost, prev_tokens) = prev_stats.pool_cost_and_tokens(bucket);
    let (curr_cost, curr_tokens) = curr_stats.pool_cost_and_tokens(bucket);
    let delta_cost = (curr_cost - prev_cost).max(0.0);
    let delta_usd = if delta_cost > 0.0 {
        delta_cost
    } else {
        let delta_tokens = curr_tokens.saturating_sub(prev_tokens);
        if delta_tokens > 0 {
            (delta_tokens as f64 / 1_000_000.0) * 3.0
        } else {
            0.0
        }
    };
    if !delta_usd.is_finite() || delta_usd <= 0.0 {
        return None;
    }
    let cap_i = (delta_usd / delta_pool_pct) * 100.0;
    if cap_i.is_finite() && cap_i > 0.0 {
        Some(CalibrationSample {
            delta_pool_pct,
            delta_usd,
            ts_ms: curr.recorded_at_ms,
        })
    } else {
        None
    }
}

fn sorted_cli_series<'a>(
    ledger: &'a UsageLedgerFile,
    account_id: &str,
    window: &str,
    bucket: &str,
) -> Vec<(usize, &'a UsageQuotaSnapshot)> {
    let mut series: Vec<(usize, &UsageQuotaSnapshot)> = ledger
        .quota_snapshots
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.account_id == account_id
                && s.window == window
                && s.bucket == bucket
                && s.source == "cli"
        })
        .collect();
    series.sort_by_key(|(idx, s)| (s.recorded_at_ms, *idx));
    series
}

fn detect_solo_anomalies_and_exclusions(
    target_account_id: &str,
    ledger: &UsageLedgerFile,
) -> (Vec<SoloAnomalyAlert>, HashSet<(String, String)>) {
    let mut alerts = Vec::new();
    let mut excluded_pairs: HashSet<(String, String)> = HashSet::new();
    let mut seen_alert_keys: HashSet<(String, String, String, u64, u64)> = HashSet::new();

    if !ledger
        .solo_windows
        .iter()
        .any(|sw| sw.account_id == target_account_id && sw.start_ms < sw.end_ms.unwrap_or(u64::MAX))
    {
        return (alerts, excluded_pairs);
    }

    let mut cached_series = Vec::new();
    for window in ["5h", "weekly"] {
        let Some(window_duration) = window_duration_ms(window) else {
            continue;
        };
        let threshold = if window == "weekly" { 2.0 } else { 3.0 };
        for bucket in ["gemini", "3p"] {
            let series = sorted_cli_series(ledger, target_account_id, window, bucket);
            if series.len() >= 2 {
                cached_series.push((window, bucket, window_duration, threshold, series));
            }
        }
    }
    if cached_series.is_empty() {
        return (alerts, excluded_pairs);
    }

    for sw in &ledger.solo_windows {
        if sw.account_id != target_account_id {
            continue;
        }
        let sw_end = sw.end_ms.unwrap_or(u64::MAX);
        if sw.start_ms >= sw_end {
            continue;
        }
        for &(window, bucket, window_duration, threshold, ref series) in &cached_series {
            let inside: Vec<&UsageQuotaSnapshot> = series
                .iter()
                .map(|(_, s)| *s)
                .filter(|s| s.recorded_at_ms >= sw.start_ms && s.recorded_at_ms <= sw_end)
                .collect();
            if inside.len() < 2 {
                continue;
            }
            for pair in inside.windows(2) {
                let prev = pair[0];
                let curr = pair[1];
                if curr.recorded_at_ms.saturating_sub(prev.recorded_at_ms) > window_duration {
                    continue;
                }
                if !same_reset_cycle(
                    prev.reset_time_iso.as_deref(),
                    curr.reset_time_iso.as_deref(),
                ) || is_refill_jump(
                    prev.remaining_pct,
                    curr.remaining_pct,
                    prev.reset_time_iso.as_deref(),
                    curr.reset_time_iso.as_deref(),
                ) {
                    continue;
                }
                let drop_pct = prev.remaining_pct - curr.remaining_pct;
                if drop_pct < threshold {
                    continue;
                }
                let (Some(prev_bl), Some(curr_bl)) = (
                    ledger.snapshot_baselines.get(&prev.id),
                    ledger.snapshot_baselines.get(&curr.id),
                ) else {
                    continue;
                };
                let (prev_cost, prev_tokens) = prev_bl.pool_cost_and_tokens(bucket);
                let (curr_cost, curr_tokens) = curr_bl.pool_cost_and_tokens(bucket);
                let delta_cost = (curr_cost - prev_cost).max(0.0);
                let delta_tokens = curr_tokens.saturating_sub(prev_tokens);
                if delta_tokens < 1_000 && delta_cost < 0.01 {
                    excluded_pairs.insert((prev.id.clone(), curr.id.clone()));
                    let key = (
                        sw.id.clone(),
                        bucket.to_owned(),
                        window.to_owned(),
                        prev.recorded_at_ms,
                        curr.recorded_at_ms,
                    );
                    if seen_alert_keys.insert(key) {
                        let rounded_drop = round1(drop_pct);
                        let rounded_cost = round2(delta_cost);
                        alerts.push(SoloAnomalyAlert {
                            window_id: sw.id.clone(),
                            bucket: bucket.to_owned(),
                            window: window.to_owned(),
                            start_ms: prev.recorded_at_ms,
                            end_ms: curr.recorded_at_ms,
                            quota_drop_pct: rounded_drop,
                            local_tokens: delta_tokens,
                            local_cost_usd: rounded_cost,
                            message: format!(
                                "独享时段 ({bucket}/{window}) 官方剩余额度下降 {rounded_drop:.1}%，但本机仅记录 {delta_tokens} tokens / ${rounded_cost:.2}；已疑似存在其他设备/他人消耗并从 WLS 标定中剔除。"
                            ),
                        });
                    }
                }
            }
        }
    }
    alerts.sort_by_key(|a| std::cmp::Reverse(a.end_ms));
    (alerts, excluded_pairs)
}

fn collect_solo_window_samples(
    target_account_id: &str,
    window: &str,
    bucket: &str,
    ledger: &UsageLedgerFile,
    claimed_ids: &HashSet<&str>,
    excluded_pairs: &HashSet<(String, String)>,
) -> Vec<CalibrationSample> {
    let Some(window_duration) = window_duration_ms(window) else {
        return Vec::new();
    };
    let series = sorted_cli_series(ledger, target_account_id, window, bucket);
    if series.len() < 2 {
        return Vec::new();
    }

    let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
    let mut samples = Vec::new();
    let mut push_pair = |start: &UsageQuotaSnapshot, end: &UsageQuotaSnapshot| {
        if start.id == end.id {
            return;
        }
        let key = (start.id.clone(), end.id.clone());
        if seen_pairs.contains(&key) || excluded_pairs.contains(&key) {
            return;
        }
        if let Some(sample) =
            eval_calibration_pair(start, end, bucket, window_duration, 2.0, ledger)
        {
            seen_pairs.insert(key);
            samples.push(sample);
        }
    };

    // Source 1: Explicit solo_windows time ranges (per-account only; supports unbounded end_ms=None,
    // <=10m lead-in snap, cross-reset split, and anomalous zero-usage segment exclusion).
    for sw in &ledger.solo_windows {
        if sw.account_id != target_account_id {
            continue;
        }
        let sw_end = sw.end_ms.unwrap_or(u64::MAX);
        if sw.start_ms >= sw_end {
            continue;
        }
        let lead_in_start = sw.start_ms.saturating_sub(SOLO_WINDOW_LEAD_IN_MS);
        let mut inside: Vec<&UsageQuotaSnapshot> = series
            .iter()
            .map(|(_, s)| *s)
            .filter(|s| s.recorded_at_ms >= sw.start_ms && s.recorded_at_ms <= sw_end)
            .collect();
        if let Some(lead) = series
            .iter()
            .map(|(_, s)| *s)
            .rfind(|s| s.recorded_at_ms >= lead_in_start && s.recorded_at_ms < sw.start_ms)
        {
            inside.insert(0, lead);
        }
        if inside.len() < 2 {
            continue;
        }
        let mut seg_start = inside[0];
        let mut seg_prev = inside[0];
        for &curr in &inside[1..] {
            let pair_excluded = excluded_pairs.contains(&(seg_prev.id.clone(), curr.id.clone()));
            let split = pair_excluded
                || curr.recorded_at_ms.saturating_sub(seg_start.recorded_at_ms) > window_duration
                || !same_reset_cycle(
                    seg_start.reset_time_iso.as_deref(),
                    curr.reset_time_iso.as_deref(),
                )
                || is_refill_jump(
                    seg_prev.remaining_pct,
                    curr.remaining_pct,
                    seg_prev.reset_time_iso.as_deref(),
                    curr.reset_time_iso.as_deref(),
                );
            if split {
                push_pair(seg_start, seg_prev);
                seg_start = curr;
            }
            seg_prev = curr;
        }
        push_pair(seg_start, seg_prev);
    }

    // Source 2: Backward-compatible solo_claimed_snapshot_ids (cli-only, consecutive run merge).
    if !claimed_ids.is_empty() {
        let mut i = 1;
        while i < series.len() {
            let curr = series[i].1;
            if !claimed_ids.contains(curr.id.as_str()) {
                i += 1;
                continue;
            }
            let start = series[i - 1].1;
            if excluded_pairs.contains(&(start.id.clone(), curr.id.clone()))
                || curr.recorded_at_ms.saturating_sub(start.recorded_at_ms) > window_duration
                || !same_reset_cycle(
                    start.reset_time_iso.as_deref(),
                    curr.reset_time_iso.as_deref(),
                )
                || is_refill_jump(
                    start.remaining_pct,
                    curr.remaining_pct,
                    start.reset_time_iso.as_deref(),
                    curr.reset_time_iso.as_deref(),
                )
            {
                i += 1;
                continue;
            }
            let mut end_idx = i;
            while end_idx + 1 < series.len() {
                let prev_in_run = series[end_idx].1;
                let next = series[end_idx + 1].1;
                if !claimed_ids.contains(next.id.as_str())
                    || excluded_pairs.contains(&(prev_in_run.id.clone(), next.id.clone()))
                {
                    break;
                }
                if next.recorded_at_ms.saturating_sub(start.recorded_at_ms) > window_duration
                    || !same_reset_cycle(
                        start.reset_time_iso.as_deref(),
                        next.reset_time_iso.as_deref(),
                    )
                    || is_refill_jump(
                        prev_in_run.remaining_pct,
                        next.remaining_pct,
                        prev_in_run.reset_time_iso.as_deref(),
                        next.reset_time_iso.as_deref(),
                    )
                {
                    break;
                }
                end_idx += 1;
            }
            push_pair(start, series[end_idx].1);
            i = end_idx + 1;
        }
    }

    samples
}

fn fit_wls_origin_capacity(samples: &[CalibrationSample], t_ref_ms: u64) -> Option<WlsFitResult> {
    if samples.is_empty() {
        return None;
    }
    let weights: Vec<f64> = samples
        .iter()
        .map(|s| {
            let age_ms = t_ref_ms.saturating_sub(s.ts_ms) as f64;
            let time_w = 0.5_f64.powf(age_ms / THIRTY_DAYS_MS).max(0.1);
            let x2 = s.delta_pool_pct * s.delta_pool_pct;
            let snr_w = x2 / (x2 + 4.0);
            time_w * snr_w
        })
        .collect();

    let weighted_origin_cap = |items: &[(&CalibrationSample, f64)]| -> Option<f64> {
        let mut num = 0.0_f64;
        let mut den = 0.0_f64;
        for (s, w) in items {
            num += w * s.delta_pool_pct * s.delta_usd;
            den += w * s.delta_pool_pct * s.delta_pool_pct;
        }
        if den <= 0.0 || !num.is_finite() || !den.is_finite() {
            return None;
        }
        let cap = 100.0 * (num / den);
        (cap.is_finite() && cap > 0.0).then_some(cap)
    };

    let all_pairs: Vec<(&CalibrationSample, f64)> =
        samples.iter().zip(weights.iter().copied()).collect();
    let c0 = weighted_origin_cap(&all_pairs)?;

    let mut contamination_warning = false;
    let mut clean_pairs: Vec<(&CalibrationSample, f64)> = Vec::new();
    let mut downweighted_pairs: Vec<(&CalibrationSample, f64)> = Vec::new();
    if samples.len() >= 2 {
        let mut caps: Vec<f64> = all_pairs
            .iter()
            .map(|(s, _)| 100.0 * (s.delta_usd / s.delta_pool_pct))
            .collect();
        caps.sort_by(f64::total_cmp);
        let median_cap = median_sorted(&caps);
        for (s, w) in &all_pairs {
            let cap_i = 100.0 * (s.delta_usd / s.delta_pool_pct);
            if cap_i < 0.65 * median_cap {
                contamination_warning = true;
                downweighted_pairs.push((*s, *w * 0.1));
            } else {
                clean_pairs.push((*s, *w));
                downweighted_pairs.push((*s, *w));
            }
        }
    } else {
        clean_pairs = all_pairs.clone();
        downweighted_pairs = all_pairs.clone();
    }

    let capacity_usd = if contamination_warning {
        if clean_pairs.len() >= 2 {
            weighted_origin_cap(&clean_pairs)?
        } else {
            weighted_origin_cap(&downweighted_pairs)?
        }
    } else {
        c0
    };

    let r_squared = if clean_pairs.len() >= 2 {
        let w_sum: f64 = clean_pairs.iter().map(|(_, w)| *w).sum();
        if w_sum > 0.0 {
            let y_bar = clean_pairs
                .iter()
                .map(|(s, w)| w * s.delta_usd)
                .sum::<f64>()
                / w_sum;
            let ss_res: f64 = clean_pairs
                .iter()
                .map(|(s, w)| {
                    let y_hat = (capacity_usd / 100.0) * s.delta_pool_pct;
                    let diff = s.delta_usd - y_hat;
                    w * diff * diff
                })
                .sum();
            let ss_tot: f64 = clean_pairs
                .iter()
                .map(|(s, w)| {
                    let diff = s.delta_usd - y_bar;
                    w * diff * diff
                })
                .sum();
            let r2 = if ss_tot < 1e-12 {
                if ss_res < 1e-12 { 1.0 } else { 0.0 }
            } else {
                (1.0 - ss_res / ss_tot).clamp(0.0, 1.0)
            };
            Some(round3(r2))
        } else {
            None
        }
    } else {
        None
    };

    let mut deltas: Vec<f64> = samples.iter().map(|s| s.delta_pool_pct).collect();
    deltas.sort_by(f64::total_cmp);
    let median_delta_pool_pct = median_sorted(&deltas);

    Some(WlsFitResult {
        capacity_usd,
        sample_count: samples.len(),
        contamination_warning,
        median_delta_pool_pct,
        r_squared,
    })
}

fn estimate_weekly_to_5h_ratio(account_id: &str, bucket: &str, ledger: &UsageLedgerFile) -> f64 {
    let s5 = sorted_cli_series(ledger, account_id, "5h", bucket);
    let sw = sorted_cli_series(ledger, account_id, "weekly", bucket);
    if s5.len() < 2 || sw.len() < 2 {
        return DERIVED_WEEKLY_DEFAULT_RATIO;
    }
    let mut paired: Vec<(&UsageQuotaSnapshot, &UsageQuotaSnapshot)> = Vec::new();
    let mut w_idx = 0_usize;
    for (_, snap_5h) in &s5 {
        while w_idx + 1 < sw.len()
            && sw[w_idx].1.recorded_at_ms < snap_5h.recorded_at_ms
            && snap_5h
                .recorded_at_ms
                .saturating_sub(sw[w_idx].1.recorded_at_ms)
                > 60_000
        {
            w_idx += 1;
        }
        let mut best: Option<(&UsageQuotaSnapshot, u64)> = None;
        for (_, snap_w) in sw.iter().skip(w_idx) {
            let diff = snap_w.recorded_at_ms.abs_diff(snap_5h.recorded_at_ms);
            if diff <= 60_000 {
                if best.is_none_or(|(_, d)| diff < d) {
                    best = Some((*snap_w, diff));
                }
            } else if snap_w.recorded_at_ms > snap_5h.recorded_at_ms {
                break;
            }
        }
        if let Some((snap_w, _)) = best {
            paired.push((*snap_5h, snap_w));
        }
    }
    let mut ratios = Vec::new();
    for pair in paired.windows(2) {
        let (a5, aw) = pair[0];
        let (b5, bw) = pair[1];
        if b5.recorded_at_ms.saturating_sub(a5.recorded_at_ms) > FIVE_HOUR_MS {
            continue;
        }
        if !same_reset_cycle(a5.reset_time_iso.as_deref(), b5.reset_time_iso.as_deref())
            || !same_reset_cycle(aw.reset_time_iso.as_deref(), bw.reset_time_iso.as_deref())
            || is_refill_jump(
                a5.remaining_pct,
                b5.remaining_pct,
                a5.reset_time_iso.as_deref(),
                b5.reset_time_iso.as_deref(),
            )
            || is_refill_jump(
                aw.remaining_pct,
                bw.remaining_pct,
                aw.reset_time_iso.as_deref(),
                bw.reset_time_iso.as_deref(),
            )
        {
            continue;
        }
        let d5 = a5.remaining_pct - b5.remaining_pct;
        let dw = aw.remaining_pct - bw.remaining_pct;
        if d5 >= 2.0 && dw >= 1.0 {
            let r = d5 / dw;
            if r.is_finite() && (1.0..=20.0).contains(&r) {
                ratios.push(r);
            }
        }
    }
    if ratios.is_empty() {
        DERIVED_WEEKLY_DEFAULT_RATIO
    } else {
        ratios.sort_by(f64::total_cmp);
        median_sorted(&ratios)
    }
}

fn median_sorted(vals: &[f64]) -> f64 {
    let n = vals.len();
    if n & 1 == 1 {
        vals[n / 2]
    } else {
        (vals[n / 2 - 1] + vals[n / 2]) / 2.0
    }
}

fn calibration_priority(formula_id: &str) -> u8 {
    match formula_id {
        "solo_window_calibrated" => 3,
        "solo_5h_derived_weekly" => 1,
        _ => 0,
    }
}

fn estimate_to_family_share(est: &UsageCalibrationEstimate) -> UsageFamilyShare {
    UsageFamilyShare {
        window: est.window.clone(),
        pool_used_delta_pct: est.pool_used_delta_pct,
        my_est_pct: est.my_est_pct,
        others_est_pct: est.others_est_pct,
        budget_pct: est.budget_pct,
        level: est.level.clone(),
        precision: est.precision.clone(),
        formula_id: est.formula_id.clone(),
        truncated_by_pool_cap: est.truncated_by_pool_cap,
    }
}

fn pick_primary_window_share(
    models: &[UsageCalibrationEstimate],
    window: &str,
) -> Option<(UsageFamilyShare, String)> {
    models
        .iter()
        .filter(|m| m.window == window)
        .max_by_key(|m| calibration_priority(&m.formula_id))
        .map(|m| (estimate_to_family_share(m), m.bucket.clone()))
}

fn compute_family_share_models(
    account: &UsageAccount,
    ledger: &UsageLedgerFile,
    excluded_pairs: &HashSet<(String, String)>,
) -> Vec<UsageCalibrationEstimate> {
    let has_account_solo_windows = ledger
        .solo_windows
        .iter()
        .any(|w| w.account_id == account.id);
    if !account.is_family_pool && !has_account_solo_windows {
        return Vec::new();
    }
    let claimed_set: HashSet<&str> = ledger
        .solo_claimed_snapshot_ids
        .iter()
        .map(String::as_str)
        .collect();
    let t_ref_ms = ledger
        .quota_snapshots
        .iter()
        .filter(|s| s.account_id == account.id)
        .map(|s| s.recorded_at_ms)
        .max()
        .unwrap_or(0);

    let mut models = Vec::new();
    let mut fit_5h_by_bucket: BTreeMap<&str, WlsFitResult> = BTreeMap::new();

    for window in ["5h", "weekly"] {
        let Some(pair) = resolve_window_pair(account, ledger, window, has_account_solo_windows)
        else {
            continue;
        };
        // Track A (strictly separated from Track B): manual_reference (if user configured) or
        // builtin_default ($2400/wk Ultra, $400/wk Pro).
        let manual_cap = effective_manual_window_capacity_usd(account, window);
        let (ref_id, ref_label) = if account.manual_weekly_pool_usd.is_some() {
            ("manual_reference", "手动参考池容")
        } else {
            ("builtin_default", "内置默认池容")
        };
        models.push(build_calibration_estimate(
            ref_id,
            ref_label,
            &pair,
            manual_cap,
            0,
            false,
            account.share_budget_pct,
            None,
            None,
            ref_id,
        ));

        // Track B (strictly per-account, zero cross-account borrowing):
        // solo_window_calibrated — this account's own solo_windows + cli solo_claimed_snapshot_ids,
        // with zero-usage anomalous drops excluded from WLS regression.
        let window_samples = collect_solo_window_samples(
            &account.id,
            window,
            pair.bucket,
            ledger,
            &claimed_set,
            excluded_pairs,
        );
        if let Some(fit) = fit_wls_origin_capacity(&window_samples, t_ref_ms) {
            if window == "5h" {
                fit_5h_by_bucket.insert(pair.bucket, fit.clone());
            }
            models.push(build_calibration_estimate(
                "solo_window_calibrated",
                "本号独用窗口标定",
                &pair,
                fit.capacity_usd,
                fit.sample_count,
                fit.contamination_warning,
                account.share_budget_pct,
                Some(fit.median_delta_pool_pct),
                fit.r_squared,
                "wls_linear",
            ));
        } else if window == "weekly" {
            // Also check if (account.id, pair.bucket, "5h") has solo_window_calibrated even without active 5h pair.
            let derived_fit = fit_5h_by_bucket.get(pair.bucket).cloned().or_else(|| {
                let s5 = collect_solo_window_samples(
                    &account.id,
                    "5h",
                    pair.bucket,
                    ledger,
                    &claimed_set,
                    excluded_pairs,
                );
                fit_wls_origin_capacity(&s5, t_ref_ms)
            });
            if let Some(fit_5h) = derived_fit {
                let ratio = estimate_weekly_to_5h_ratio(&account.id, pair.bucket, ledger);
                models.push(build_calibration_estimate(
                    "solo_5h_derived_weekly",
                    "5h 标定派生周池",
                    &pair,
                    fit_5h.capacity_usd * ratio,
                    fit_5h.sample_count,
                    fit_5h.contamination_warning,
                    account.share_budget_pct,
                    Some(fit_5h.median_delta_pool_pct),
                    fit_5h.r_squared,
                    "derived_from_5h",
                ));
            }
        }
    }
    models
}

#[cfg(test)]
pub(crate) fn compute_family_share_for_window(
    account: &UsageAccount,
    ledger: &UsageLedgerFile,
    window: &str,
) -> Option<(UsageFamilyShare, String)> {
    let (_, excluded_pairs) = detect_solo_anomalies_and_exclusions(&account.id, ledger);
    let models = compute_family_share_models(account, ledger, &excluded_pairs);
    pick_primary_window_share(&models, window)
}

#[cfg(test)]
pub(crate) fn compute_family_share(
    account: &UsageAccount,
    ledger: &UsageLedgerFile,
) -> Option<UsageFamilyShare> {
    compute_family_share_for_window(account, ledger, "5h")
        .or_else(|| compute_family_share_for_window(account, ledger, "weekly"))
        .map(|(share, _)| share)
}

#[cfg(test)]
pub(crate) fn build_usage_ledger_with_status(
    usage: &Usage,
    file: &UsageLedgerFile,
    auto_probe_status: Option<UsageAutoProbeStatus>,
) -> UsageLedger {
    build_usage_ledger_with_context(usage, file, auto_probe_status, None)
}

fn apply_exact_solo_share(share: &mut UsageFamilyShare) {
    share.my_est_pct = share.pool_used_delta_pct;
    share.others_est_pct = 0.0;
    share.precision = "exact_solo".into();
    share.truncated_by_pool_cap = false;
    share.level = if share.budget_pct <= 0.0 {
        if share.my_est_pct > 0.0 { "over" } else { "ok" }
    } else if share.my_est_pct >= share.budget_pct {
        "over"
    } else if share.my_est_pct >= share.budget_pct * 0.8 {
        "warn"
    } else {
        "ok"
    }
    .into();
}

pub(crate) fn build_usage_ledger_with_context(
    usage: &Usage,
    file: &UsageLedgerFile,
    auto_probe_status: Option<UsageAutoProbeStatus>,
    app_state_dir: Option<&Path>,
) -> UsageLedger {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    build_usage_ledger_with_context_at(usage, file, auto_probe_status, app_state_dir, now_ms)
}

pub(crate) fn build_usage_ledger_with_context_at(
    usage: &Usage,
    file: &UsageLedgerFile,
    auto_probe_status: Option<UsageAutoProbeStatus>,
    app_state_dir: Option<&Path>,
    now_ms: u64,
) -> UsageLedger {
    let detected_fingerprint = detect_current_fingerprint_for_dir(app_state_dir);
    let detected_account_id = detected_fingerprint.as_ref().and_then(|fp| {
        usage
            .accounts
            .iter()
            .find(|a| a.auto_match_fingerprint == *fp)
            .map(|a| a.id.clone())
    });
    let mut accounts = Vec::with_capacity(usage.accounts.len());
    for account in &usage.accounts {
        let stats = file
            .account_stats_cache
            .get(&account.id)
            .cloned()
            .unwrap_or_default();
        let latest_for_bucket = |bucket: &str, window: &str| {
            file.quota_snapshots
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.account_id == account.id && s.bucket == bucket && s.window == window
                })
                .max_by_key(|(idx, s)| (s.recorded_at_ms, *idx))
                .map(|(_, s)| s.clone())
        };
        let latest_for = |window: &str| {
            file.quota_snapshots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.account_id == account.id && s.window == window)
                .max_by_key(|(idx, s)| {
                    let bucket_priority: u8 = if s.bucket == "gemini" { 1 } else { 0 };
                    (s.recorded_at_ms, bucket_priority, *idx)
                })
                .map(|(_, s)| s.clone())
        };
        let active_solo_window = file
            .solo_windows
            .iter()
            .filter(|w| {
                w.account_id == account.id
                    && w.start_ms <= now_ms
                    && w.end_ms.is_none_or(|end| now_ms < end)
            })
            .max_by_key(|w| w.start_ms);
        let is_currently_solo = active_solo_window.is_some();
        let active_solo_window_id = active_solo_window.map(|w| w.id.clone());

        let (solo_anomalies, excluded_pairs) =
            detect_solo_anomalies_and_exclusions(&account.id, file);
        let family_share_models = compute_family_share_models(account, file, &excluded_pairs);
        let (mut family_share_5h, family_share_5h_bucket) =
            match pick_primary_window_share(&family_share_models, "5h") {
                Some((share, bucket)) => (Some(share), Some(bucket)),
                None => (None, None),
            };
        let (mut family_share_weekly, family_share_weekly_bucket) =
            match pick_primary_window_share(&family_share_models, "weekly") {
                Some((share, bucket)) => (Some(share), Some(bucket)),
                None => (None, None),
            };
        if is_currently_solo {
            if let Some(ref mut s5) = family_share_5h {
                apply_exact_solo_share(s5);
            }
            if let Some(ref mut sw) = family_share_weekly {
                apply_exact_solo_share(sw);
            }
        }
        let family_share = family_share_5h
            .clone()
            .or_else(|| family_share_weekly.clone());
        let manual_weekly_pool_usd = account.manual_weekly_pool_usd;
        let effective_manual_weekly_pool_usd = effective_manual_weekly_pool_usd(account);
        accounts.push(UsageAccountSummary {
            id: account.id.clone(),
            label: account.label.clone(),
            tier: account.tier.clone(),
            is_family_pool: account.is_family_pool,
            share_budget_pct: account.share_budget_pct,
            auto_match_fingerprint: account.auto_match_fingerprint.clone(),
            attributed_tokens_total: stats.attributed_tokens_total,
            attributed_cost_usd_est: stats.attributed_cost_usd_est,
            latest_quota_5h: latest_for("5h"),
            latest_quota_weekly: latest_for("weekly"),
            family_share,
            latest_quota_gemini_5h: latest_for_bucket("gemini", "5h"),
            latest_quota_gemini_weekly: latest_for_bucket("gemini", "weekly"),
            latest_quota_3p_5h: latest_for_bucket("3p", "5h"),
            latest_quota_3p_weekly: latest_for_bucket("3p", "weekly"),
            family_share_5h,
            family_share_weekly,
            family_share_5h_bucket,
            family_share_weekly_bucket,
            family_share_models,
            manual_weekly_pool_usd,
            effective_manual_weekly_pool_usd,
            is_currently_solo,
            active_solo_window_id,
            solo_anomalies,
        });
    }
    let claimed_fps: HashSet<&str> = usage
        .accounts
        .iter()
        .map(|a| a.auto_match_fingerprint.as_str())
        .filter(|fp| !fp.is_empty())
        .collect();
    let unclaimed_fingerprints: Vec<UnclaimedFingerprint> = file
        .unclaimed_fingerprints
        .iter()
        .filter(|u| {
            crate::valid_usage_fingerprint(&u.fp_hash) && !claimed_fps.contains(u.fp_hash.as_str())
        })
        .cloned()
        .collect();
    let valid_snapshot_ids: HashSet<&str> =
        file.quota_snapshots.iter().map(|s| s.id.as_str()).collect();
    let solo_claimed_snapshot_ids: Vec<String> = file
        .solo_claimed_snapshot_ids
        .iter()
        .filter(|id| valid_snapshot_ids.contains(id.as_str()))
        .cloned()
        .collect();
    let mut snapshots = file.quota_snapshots.clone();
    snapshots.sort_by_key(|a| std::cmp::Reverse(a.recorded_at_ms));
    let mut solo_windows = file.solo_windows.clone();
    solo_windows.sort_by_key(|w| std::cmp::Reverse(w.start_ms));
    UsageLedger {
        active_account_id: usage.active_account_id.clone(),
        quota_auto_cli: usage.quota_auto_cli,
        usd_cny_rate: usage.usd_cny_rate,
        pricing_overrides: usage.pricing_overrides.clone(),
        accounts,
        unattributed_sessions: file.unattributed_sessions,
        unattributed_tokens: file.unattributed_tokens,
        quota_snapshots: snapshots,
        detected_fingerprint,
        detected_account_id,
        unclaimed_fingerprints,
        solo_claimed_snapshot_ids,
        solo_windows,
        auto_probe_status,
    }
}

#[cfg(test)]
pub(crate) fn build_usage_ledger(usage: &Usage, file: &UsageLedgerFile) -> UsageLedger {
    build_usage_ledger_with_status(usage, file, None)
}

fn set_bool(table: &mut dyn TableLike, key: &str, replacement: bool) {
    if let Some(value) = table.get_mut(key).and_then(Item::as_value_mut) {
        let decor = value.decor().clone();
        *value = Value::from(replacement);
        *value.decor_mut() = decor;
    } else {
        table.insert(key, Item::Value(Value::from(replacement)));
    }
}

fn set_float(table: &mut dyn TableLike, key: &str, replacement: f64) {
    if let Some(value) = table.get_mut(key).and_then(Item::as_value_mut) {
        let decor = value.decor().clone();
        *value = Value::from(replacement);
        *value.decor_mut() = decor;
    } else {
        table.insert(key, Item::Value(Value::from(replacement)));
    }
}

fn apply_account(table: &mut dyn TableLike, account: &UsageAccount) {
    crate::profile::set_string(table, "id", &account.id);
    crate::profile::set_string(table, "label", &account.label);
    crate::profile::set_string(table, "tier", &account.tier);
    set_bool(table, "is_family_pool", account.is_family_pool);
    set_float(table, "share_budget_pct", account.share_budget_pct);
    if account.auto_match_fingerprint.is_empty() {
        table.remove("auto_match_fingerprint");
    } else {
        crate::profile::set_string(
            table,
            "auto_match_fingerprint",
            &account.auto_match_fingerprint,
        );
    }
    if let Some(weekly_pool) = account.manual_weekly_pool_usd {
        set_float(table, "manual_weekly_pool_usd", weekly_pool);
    } else {
        table.remove("manual_weekly_pool_usd");
    }
}

fn apply_price_override(table: &mut dyn TableLike, price: &UsagePriceOverride) {
    crate::profile::set_string(table, "model_pattern", &price.model_pattern);
    set_float(table, "input_per_m", price.input_per_m);
    set_float(table, "cache_write_per_m", price.cache_write_per_m);
    set_float(table, "cache_read_per_m", price.cache_read_per_m);
    set_float(table, "output_per_m", price.output_per_m);
}

fn open_config_doc(root: &Path) -> Result<DocumentMut> {
    let text = fs::read_to_string(root.join("config.toml"))
        .map_err(|_| ConfigError::new("CONFIG_MISSING", "config.toml", "无法读取配置文件。"))?;
    text.trim_start_matches('\u{feff}')
        .parse::<DocumentMut>()
        .map_err(|_| ConfigError::new("CONFIG_PARSE", "config.toml", "请先修复 TOML 语法。"))
}

fn ensure_usage_table(doc: &mut DocumentMut) -> Result<&mut dyn TableLike> {
    if doc.get("usage").is_none() {
        doc["usage"] = Item::Table(Table::new());
    }
    doc["usage"]
        .as_table_like_mut()
        .ok_or_else(|| ConfigError::new("CONFIG_PARSE", "usage", "usage 必须是表。"))
}

/// Comment-preserving edit of `[usage]` accounts and `active_account_id` in `config.toml`.
pub(crate) fn usage_accounts_document(
    root: &Path,
    accounts: &[UsageAccount],
    active_account_id: &str,
) -> Result<String> {
    let mut doc = open_config_doc(root)?;
    let usage = ensure_usage_table(&mut doc)?;
    let replacement = match usage.get("accounts") {
        Some(Item::ArrayOfTables(old)) => {
            let mut tables = ArrayOfTables::new();
            for account in accounts {
                let mut table = old
                    .iter()
                    .find(|t| t.get("id").and_then(Item::as_str) == Some(account.id.as_str()))
                    .cloned()
                    .unwrap_or_default();
                apply_account(&mut table, account);
                tables.push(table);
            }
            if tables.is_empty() {
                Item::Value(Value::Array(Array::new()))
            } else {
                Item::ArrayOfTables(tables)
            }
        }
        old => {
            let mut array = old.and_then(Item::as_array).cloned().unwrap_or_default();
            let original = array.clone();
            array.clear();
            for account in accounts {
                let mut value = original
                    .iter()
                    .find(|v| {
                        v.as_inline_table()
                            .and_then(|t| t.get("id"))
                            .and_then(Value::as_str)
                            == Some(account.id.as_str())
                    })
                    .cloned()
                    .unwrap_or_else(|| Value::InlineTable(InlineTable::new()));
                let table = value.as_inline_table_mut().ok_or_else(|| {
                    ConfigError::new("CONFIG_INVALID", "usage.accounts", "账号档案格式无效。")
                })?;
                apply_account(table, account);
                array.push_formatted(value);
            }
            Item::Value(Value::Array(array))
        }
    };
    usage.insert("accounts", replacement);
    crate::profile::set_string(usage, "active_account_id", active_account_id);
    let out = doc.to_string();
    parse(&out)?.validate(root)?;
    Ok(out)
}

/// Comment-preserving edit of `[usage]` `usd_cny_rate` and `pricing_overrides` in `config.toml`.
pub(crate) fn usage_pricing_document(
    root: &Path,
    usd_cny_rate: Option<f64>,
    overrides: Option<&[UsagePriceOverride]>,
) -> Result<String> {
    let mut doc = open_config_doc(root)?;
    let usage = ensure_usage_table(&mut doc)?;
    if let Some(rate) = usd_cny_rate {
        set_float(usage, "usd_cny_rate", rate);
    }
    if let Some(items) = overrides {
        let replacement = match usage.get("pricing_overrides") {
            Some(Item::ArrayOfTables(old)) => {
                let mut tables = ArrayOfTables::new();
                for item in items {
                    let mut table = old
                        .iter()
                        .find(|t| {
                            t.get("model_pattern").and_then(Item::as_str)
                                == Some(item.model_pattern.as_str())
                        })
                        .cloned()
                        .unwrap_or_default();
                    apply_price_override(&mut table, item);
                    tables.push(table);
                }
                if tables.is_empty() {
                    Item::Value(Value::Array(Array::new()))
                } else {
                    Item::ArrayOfTables(tables)
                }
            }
            old => {
                let mut array = old.and_then(Item::as_array).cloned().unwrap_or_default();
                let original = array.clone();
                array.clear();
                for item in items {
                    let mut value = original
                        .iter()
                        .find(|v| {
                            v.as_inline_table()
                                .and_then(|t| t.get("model_pattern"))
                                .and_then(Value::as_str)
                                == Some(item.model_pattern.as_str())
                        })
                        .cloned()
                        .unwrap_or_else(|| Value::InlineTable(InlineTable::new()));
                    let table = value.as_inline_table_mut().ok_or_else(|| {
                        ConfigError::new(
                            "CONFIG_INVALID",
                            "usage.pricing_overrides",
                            "价目覆盖格式无效。",
                        )
                    })?;
                    apply_price_override(table, item);
                    array.push_formatted(value);
                }
                Item::Value(Value::Array(array))
            }
        };
        usage.insert("pricing_overrides", replacement);
    }
    let out = doc.to_string();
    parse(&out)?.validate(root)?;
    Ok(out)
}
