//! Native Rust control layer for Decision 008 (Usage telemetry CLI bridge, account/family-share
//! ledger actions, and proxy-verified `agy usage --json` quota probing).
//!
//! Attribution: The `agy usage --json` response structure (`command.data.groups`, `gemini`/`3p`
//! bucket classification, `5h`/`weekly` windows, `remaining_fraction`, and epoch `reset_time`
//! sentinel filtering) is adapted from `souhhcong/antigravity-context-intelligence` v1.5.4
//! (MIT License, Copyright (c) 2026 souhhcong, commit `89252a0be488e1ed7d7c6034dd0a15e417ac8e9a`).
use super::{
    io,
    runtime::{Context, Kind, owned_listener},
};
use crate::{
    ConfigError, Result, UsageAccount, UsagePriceOverride, atomic_write, owned_path,
    usage_ledger::{
        AccountStatsCache, EPOCH_SENTINEL_MS, LEDGER_LOCK_TIMEOUT_MS, SnapshotBaseline,
        UnclaimedFingerprint, UsageAutoProbeStatus, UsageLedgerFile, UsageQuotaSnapshot,
        UsageSoloWindow, acquire_usage_ledger_lock, append_cli_quota_snapshot_with_folding,
        build_usage_ledger_with_context, delete_quota_snapshot, detect_current_fingerprint_for_dir,
        effective_app_state_dir_override, load_account_stats_sidecar, load_auto_probe_status,
        load_ledger_file, local_timezone_offset_minutes, merge_account_stats_sidecar,
        parse_flexible_datetime_ms, parse_iso_ms, remove_account_from_stats_sidecar,
        same_reset_cycle, save_auto_probe_status, save_ledger_file, usage_accounts_document,
        usage_pricing_document,
    },
    win32,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const CLI_MAX_STDOUT: usize = 16 * 1024 * 1024;
const CLI_MAX_STDERR: usize = 64 * 1024;
const QUOTA_CLI_MAX_STDOUT: usize = 1024 * 1024;
const QUOTA_CLI_MAX_STDERR: usize = 64 * 1024;
const CANARY_TIMEOUT_SECS: u64 = 8;
const QUOTA_CLI_TIMEOUT_SECS: u64 = 15;
const QUOTA_CANARY_CACHE_FILENAME: &str = "quota-canary-cache.json";
const QUOTA_CANARY_CACHE_TTL_MS: u64 = 6 * 3_600_000;
const QUOTA_CANARY_CACHE_LIMIT_BYTES: u64 = 8 * 1024;
const SOLO_WINDOW_MIN_DURATION_MS: u64 = 10 * 60_000;
const AUTO_PROBE_MAX_BACKOFF_MIN: u64 = 30;

static SNAPSHOT_SEQ: AtomicU64 = AtomicU64::new(1);
static SOLO_WINDOW_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct QuotaCanaryCache {
    agy_sha256: String,
    core_pid: u32,
    #[serde(default)]
    core_creation_ticks: u64,
    app_port: u16,
    verified_at_ms: u64,
}

/// Result of the single shared canary cache decision. `agy_sha256` is the hash computed during
/// this lookup, when one was computed, so callers can reuse it instead of hashing the executable
/// a second time. `hit` is only ever true for an exact `(core_pid, core_creation_ticks, app_port,
/// agy.exe SHA-256)` match inside the `<= 6h` TTL (ADR-009); `(size, mtime)` is never identity.
pub(crate) struct CanaryCacheDecision {
    pub(crate) hit: bool,
    pub(crate) agy_sha256: Option<String>,
}

/// Inputs for `evaluate_canary_cache`. Kept as one struct so the evaluator stays readable and
/// cannot drift into ad-hoc positional variants between production and tests.
struct CanaryCacheQuery<'a> {
    state_dir: &'a Path,
    agy_exe: &'a Path,
    core_pid: u32,
    core_creation_ticks: u64,
    app_port: u16,
    now_ms: u64,
    force_canary: bool,
}

/// Runs the one canary cache decision used by production (`probe_quota_cli_exec`) and tests.
///
/// `load_cache_within_root` is the only way to read the cache: `probe_quota_cli_exec` passes a
/// closure over `self.load_canary_cache` so the root-bound `reject_reparse` / `owned_path`
/// guards stay in front of every read; tests pass their synthetic cache loader.
///
/// Order of operations:
/// 1. `force_canary` never touches the cache or the executable hash;
/// 2. the cache is read exactly once from the verified path; an absent or malformed entry
///    fails closed without hashing;
/// 3. the cheap core identity / port / TTL gates reject stale entries before any hash read;
/// 4. only once the cheap gates pass is the executable hashed, exactly once, and compared by
///    content identity via `canary_cache_matches`;
/// 5. an unreadable executable fails closed: no hit, and the canary must re-run.
fn evaluate_canary_cache(
    load_cache_within_root: impl FnOnce(&Path) -> Option<QuotaCanaryCache>,
    query: CanaryCacheQuery<'_>,
) -> CanaryCacheDecision {
    let mut decision = CanaryCacheDecision {
        hit: false,
        agy_sha256: None,
    };
    if query.force_canary {
        return decision;
    }
    let Some(cache) = load_cache_within_root(query.state_dir) else {
        return decision;
    };
    let cheap_gates_ok = cache.core_pid == query.core_pid
        && cache.core_creation_ticks != 0
        && cache.core_creation_ticks == query.core_creation_ticks
        && cache.app_port == query.app_port
        && query.now_ms >= cache.verified_at_ms
        && query.now_ms.saturating_sub(cache.verified_at_ms) <= QUOTA_CANARY_CACHE_TTL_MS;
    if !cheap_gates_ok {
        return decision;
    }
    let Ok(hash) = crate::hash_file(query.agy_exe) else {
        return decision;
    };
    decision.hit = canary_cache_matches(
        &cache,
        &hash,
        query.core_pid,
        query.core_creation_ticks,
        query.app_port,
        query.now_ms,
    );
    decision.agy_sha256 = Some(hash);
    decision
}

/// ADR-009 canary cache key: `(core_pid, core_creation_ticks, app_port, agy.exe SHA-256)` with a
/// `<= 6h` TTL. `(size, mtime)` is never trusted as a substitute for the SHA-256 content identity,
/// and any change to the executable forces a fresh canary run instead of a cache hit.
fn canary_cache_matches(
    cache: &QuotaCanaryCache,
    agy_sha256: &str,
    core_pid: u32,
    core_creation_ticks: u64,
    app_port: u16,
    now_ms: u64,
) -> bool {
    cache.agy_sha256 == agy_sha256
        && cache.core_pid == core_pid
        && cache.core_creation_ticks != 0
        && cache.core_creation_ticks == core_creation_ticks
        && cache.app_port == app_port
        && now_ms >= cache.verified_at_ms
        && now_ms.saturating_sub(cache.verified_at_ms) <= QUOTA_CANARY_CACHE_TTL_MS
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetUsageSoloWindowQuery {
    pub op: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub start_ms: Option<u64>,
    #[serde(default)]
    pub start_iso: Option<String>,
    #[serde(default)]
    pub start_mode: Option<String>,
    #[serde(default)]
    pub end_ms: Option<u64>,
    #[serde(default)]
    pub end_iso: Option<String>,
    #[serde(default)]
    pub unbounded: Option<bool>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageDashboardQuery {
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub speed_mode: Option<String>,
    #[serde(default)]
    pub force_refresh: Option<bool>,
    #[serde(default)]
    pub lifecycle_state: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub include_excluded: Option<bool>,
}

fn default_only_unattributed() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageBatchAssignQuery {
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_ms: Option<i64>,
    #[serde(default = "default_only_unattributed")]
    pub only_unattributed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageSessionAnnotationQuery {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_from_totals: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cascade_subagents: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageSessionQuery {
    pub session_id: String,
    #[serde(default)]
    pub force_refresh: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageOverlayQuery {
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageExportQuery {
    pub format: String,
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParsedQuotaReading {
    pub bucket: String,
    pub window: String,
    pub remaining_pct: f64,
    pub reset_time_iso: Option<String>,
}

fn next_snapshot_id(now_ms: u64) -> String {
    let seq = SNAPSHOT_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("q-{now_ms}-{seq}")
}

fn next_solo_window_id(now_ms: u64) -> String {
    let seq = SOLO_WINDOW_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("sw-{now_ms}-{seq}")
}

/// Detects unauthenticated `agy.exe` responses in memory without persisting or logging raw output.
pub(crate) fn is_cli_not_signed_in_output(stdout: &[u8], stderr: &[u8]) -> bool {
    const SIGNALS: &[&str] = &[
        "please sign in",
        "not signed in",
        "not logged in",
        "you are not logged into antigravity",
        "run 'agy.exe login'",
        "run \"agy.exe login\"",
        "run agy.exe login",
        "run 'agy login'",
        "run agy login",
        "authentication required",
        "login required",
    ];
    for buf in [stderr, stdout] {
        let lower = String::from_utf8_lossy(buf).to_ascii_lowercase();
        if SIGNALS.iter().any(|sig| lower.contains(sig)) {
            return true;
        }
    }
    false
}

fn validate_solo_note(raw: Option<String>) -> Result<String> {
    let note = raw.unwrap_or_default().trim().to_owned();
    if note.chars().count() > 120
        || note.chars().any(char::is_control)
        || note_contains_sensitive_token(&note)
    {
        return Err(ConfigError::new(
            "CONFIG_INVALID",
            "note",
            "独享时段备注不能超过 120 个字符，且不得包含控制字符、邮箱或凭据。",
        ));
    }
    Ok(note)
}

fn resolve_optional_timestamp_ms(
    ms: Option<u64>,
    iso: Option<&str>,
    field_ms: &str,
    field_iso: &str,
    local_offset_min: i32,
) -> Result<Option<u64>> {
    let iso_trimmed = iso.map(str::trim).filter(|s| !s.is_empty());
    match (ms, iso_trimmed) {
        (Some(_), Some(_)) => Err(ConfigError::new(
            "INPUT_JSON",
            field_iso,
            "不能同时传入毫秒时间戳与日期时间字符串。",
        )),
        (Some(v), None) => Ok(Some(v)),
        (None, Some(text)) => {
            let parsed = parse_flexible_datetime_ms(text, local_offset_min).ok_or_else(|| {
                ConfigError::new(
                    "CONFIG_INVALID",
                    field_iso,
                    "日期时间格式无效，支持 ISO-8601/RFC 3339 或常见本地时间（如 2026-12-22 01:00）。",
                )
            })?;
            Ok(Some(parsed))
        }
        (None, None) => {
            if iso.is_some() {
                Err(ConfigError::new(
                    "CONFIG_INVALID",
                    field_iso,
                    "日期时间字符串不能为空。",
                ))
            } else {
                let _ = field_ms;
                Ok(None)
            }
        }
    }
}

fn resolve_account_fingerprint_anchor(ledger: &UsageLedgerFile, account_id: &str) -> Option<u64> {
    if let Some(&anchor) = ledger.account_fingerprint_anchors.get(account_id) {
        return Some(anchor);
    }
    ledger
        .quota_snapshots
        .iter()
        .filter(|s| s.account_id == account_id)
        .map(|s| s.recorded_at_ms)
        .min()
}

fn solo_intervals_overlap(
    a_start: u64,
    a_end: Option<u64>,
    b_start: u64,
    b_end: Option<u64>,
) -> bool {
    let ae = a_end.unwrap_or(u64::MAX);
    let be = b_end.unwrap_or(u64::MAX);
    a_start < be && b_start < ae
}

fn check_solo_window_overlap(
    ledger: &UsageLedgerFile,
    account_id: &str,
    ignore_id: Option<&str>,
    start_ms: u64,
    end_ms: Option<u64>,
) -> Result<()> {
    for existing in &ledger.solo_windows {
        if existing.account_id != account_id {
            continue;
        }
        if ignore_id.is_some_and(|id| existing.id == id) {
            continue;
        }
        if end_ms.is_none() && existing.end_ms.is_none() {
            return Err(ConfigError::new(
                "USAGE_SOLO_WINDOW_OVERLAP",
                "unbounded",
                "该账号已存在一条未结束的持续独享时段，请先结束当前独享时段再开启新时段。",
            ));
        }
        if solo_intervals_overlap(start_ms, end_ms, existing.start_ms, existing.end_ms) {
            return Err(ConfigError::new(
                "USAGE_SOLO_WINDOW_OVERLAP",
                "start_ms",
                "该账号的独享时段与已有时段重叠，请调整起止时间或先结束重叠时段。",
            ));
        }
    }
    Ok(())
}

fn note_contains_sensitive_token(note: &str) -> bool {
    let lower = note.to_ascii_lowercase();
    for needle in [
        "bearer ",
        "basic ",
        "ya29.",
        "ghp_",
        "gho_",
        "github_pat_",
        "akia",
        "sk-",
        "aiza",
        "eyj",
        "password=",
        "password:",
        "passwd=",
        "passwd:",
        "token=",
        "token:",
        "secret=",
        "secret:",
        "cookie=",
        "cookie:",
        "authorization=",
        "authorization:",
        "apikey=",
        "api_key=",
        "://",
    ] {
        if lower.contains(needle) {
            return true;
        }
    }
    // Lightweight email pattern: local@domain.tld without whitespace.
    for token in note.split_whitespace() {
        if let Some((local, domain)) = token.split_once('@')
            && !local.is_empty()
            && !domain.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && !domain.contains('@')
        {
            return true;
        }
    }
    false
}

fn parse_optional_nonneg_f64(val: Option<&Value>) -> Option<f64> {
    val.and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_account_stats_entry(obj: &Value) -> AccountStatsCache {
    AccountStatsCache {
        attributed_tokens_total: obj
            .get("attributed_tokens_total")
            .and_then(value_as_u64)
            .unwrap_or(0),
        attributed_cost_usd_est: obj
            .get("attributed_cost_usd_est")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0),
        gemini_tokens_total: obj.get("gemini_tokens_total").and_then(value_as_u64),
        gemini_cost_usd_est: parse_optional_nonneg_f64(obj.get("gemini_cost_usd_est")),
        third_party_tokens_total: obj.get("third_party_tokens_total").and_then(value_as_u64),
        third_party_cost_usd_est: parse_optional_nonneg_f64(obj.get("third_party_cost_usd_est")),
    }
}

fn valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 128
        && !session_id.contains("..")
        && !session_id
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '/' | '\\'))
}

fn validate_range(range: Option<&str>) -> Result<()> {
    if let Some(r) = range
        && !r.is_empty()
        && !["today", "24h", "7d", "30d", "all", "custom"].contains(&r)
    {
        return Err(ConfigError::new(
            "CONFIG_INVALID",
            "range",
            "时间范围仅支持 today、24h、7d、30d、all 或 custom。",
        ));
    }
    Ok(())
}

fn validate_speed_mode(mode: Option<&str>) -> Result<()> {
    if let Some(m) = mode
        && !m.is_empty()
        && !["e2e", "decode"].contains(&m)
    {
        return Err(ConfigError::new(
            "CONFIG_INVALID",
            "speed_mode",
            "速度口径仅支持 e2e 或 decode。",
        ));
    }
    Ok(())
}

fn validate_lifecycle_state(state: Option<&str>) -> Result<()> {
    if let Some(s) = state
        && !s.is_empty()
        && ![
            "all",
            "active",
            "idle",
            "killed",
            "archived_by_host",
            "deleted_by_host",
        ]
        .contains(&s)
    {
        return Err(ConfigError::new(
            "CONFIG_INVALID",
            "lifecycle_state",
            "生命周期筛选仅支持 all、active、idle、killed、archived_by_host 或 deleted_by_host。",
        ));
    }
    Ok(())
}

fn sanitize_short_message(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect::<String>()
        .trim()
        .to_owned();
    if cleaned.is_empty() {
        fallback.into()
    } else {
        cleaned
    }
}

fn default_host_antigravity_dir(sub: &str) -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".gemini").join("antigravity").join(sub)
}

/// Parses `agy usage --json` stdout into normalized quota readings.
pub(crate) fn parse_agy_usage_json(bytes: &[u8]) -> Result<Vec<ParsedQuotaReading>> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        ConfigError::new(
            "QUOTA_CLI_PARSE",
            "usage.quota_auto_cli",
            "CLI 输出不是有效 UTF-8 JSON。",
        )
    })?;
    let parsed: Value =
        serde_json::from_str(text.trim().trim_start_matches('\u{feff}')).map_err(|_| {
            ConfigError::new(
                "QUOTA_CLI_PARSE",
                "usage.quota_auto_cli",
                "CLI 输出 JSON 解析失败。",
            )
        })?;
    let groups = parsed
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ConfigError::new(
                "QUOTA_CLI_PARSE",
                "usage.quota_auto_cli",
                "CLI 输出缺少 command.data.groups 分组字段。",
            )
        })?;

    let mut readings = Vec::new();
    for group in groups {
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        let group_name = group
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let has_gemini_id = buckets.iter().any(|b| {
            b.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.to_ascii_lowercase().starts_with("gemini-"))
        });
        let has_3p_id = buckets.iter().any(|b| {
            b.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.to_ascii_lowercase().starts_with("3p-"))
        });
        let bucket_key = if has_gemini_id || group_name.contains("gemini") {
            "gemini"
        } else if has_3p_id || group_name.contains("claude") || group_name.contains("gpt") {
            "3p"
        } else {
            continue;
        };

        for bucket in buckets {
            let Some(window) = bucket.get("window").and_then(Value::as_str) else {
                continue;
            };
            if !["5h", "weekly"].contains(&window) {
                continue;
            }
            let Some(rem_fraction) = bucket.get("remaining_fraction").and_then(Value::as_f64)
            else {
                continue;
            };
            if !rem_fraction.is_finite() {
                continue;
            }
            let clamped = rem_fraction.clamp(0.0, 1.0);
            let remaining_pct = ((clamped * 100.0) * 100.0).round() / 100.0;
            let reset_time_iso = bucket
                .get("reset_time")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|raw| {
                    let ms = parse_iso_ms(raw)?;
                    (ms > EPOCH_SENTINEL_MS as i64).then(|| raw.to_owned())
                });
            readings.push(ParsedQuotaReading {
                bucket: bucket_key.into(),
                window: window.into(),
                remaining_pct,
                reset_time_iso,
            });
        }
    }

    if readings.is_empty() {
        return Err(ConfigError::new(
            "QUOTA_CLI_PARSE",
            "usage.quota_auto_cli",
            "未从 CLI 输出解析到有效的 gemini / 3p 额度读数。",
        ));
    }
    Ok(readings)
}

pub(crate) fn has_suspected_bounce(
    readings: &[ParsedQuotaReading],
    account_id: &str,
    existing_snapshots: &[UsageQuotaSnapshot],
) -> bool {
    for r in readings {
        let prev = existing_snapshots
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.account_id == account_id && s.bucket == r.bucket && s.window == r.window
            })
            .max_by_key(|(idx, s)| (s.recorded_at_ms, *idx))
            .map(|(_, s)| s);
        if let Some(prev) = prev
            && same_reset_cycle(prev.reset_time_iso.as_deref(), r.reset_time_iso.as_deref())
        {
            let diff = r.remaining_pct - prev.remaining_pct;
            if diff > 0.05 && diff < 10.0 {
                return true;
            }
        }
    }
    false
}

pub(crate) fn reconcile_bounce_samples(
    sample_batches: &[Vec<ParsedQuotaReading>],
) -> Vec<ParsedQuotaReading> {
    if sample_batches.is_empty() {
        return Vec::new();
    }
    let mut keys: Vec<(String, String)> = Vec::new();
    for batch in sample_batches {
        for r in batch {
            let key = (r.bucket.clone(), r.window.clone());
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    let mut result = Vec::with_capacity(keys.len());
    for (bucket, window) in keys {
        let mut pcts: Vec<f64> = Vec::new();
        let mut latest_reset: Option<String> = None;
        for batch in sample_batches {
            for r in batch {
                if r.bucket == bucket && r.window == window {
                    if r.remaining_pct.is_finite() {
                        pcts.push(r.remaining_pct);
                    }
                    if r.reset_time_iso.is_some() {
                        latest_reset = r.reset_time_iso.clone();
                    }
                }
            }
        }
        if pcts.is_empty() {
            continue;
        }
        pcts.sort_by(f64::total_cmp);
        let n = pcts.len();
        let median = if n & 1 == 1 {
            pcts[n / 2]
        } else {
            (pcts[n / 2 - 1] + pcts[n / 2]) / 2.0
        };
        let remaining_pct = ((median * 100.0).round() / 100.0).clamp(0.0, 100.0);
        result.push(ParsedQuotaReading {
            bucket,
            window,
            remaining_pct,
            reset_time_iso: latest_reset,
        });
    }
    result
}

pub(crate) fn probe_with_bounce_debounce<F>(
    first_readings: Vec<ParsedQuotaReading>,
    account_id: &str,
    existing_snapshots: &[UsageQuotaSnapshot],
    max_extra_reads: usize,
    mut fetch_extra: F,
) -> (Vec<ParsedQuotaReading>, usize)
where
    F: FnMut(usize) -> Option<Vec<ParsedQuotaReading>>,
{
    if max_extra_reads == 0
        || !has_suspected_bounce(&first_readings, account_id, existing_snapshots)
    {
        return (first_readings, 0);
    }
    let mut batches = Vec::with_capacity(1 + max_extra_reads);
    batches.push(first_readings);
    let mut calls_made = 0;
    for attempt in 0..max_extra_reads {
        calls_made += 1;
        if let Some(extra) = fetch_extra(attempt)
            && !extra.is_empty()
        {
            batches.push(extra);
        }
    }
    (reconcile_bounce_samples(&batches), calls_made)
}

fn value_as_u64(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| {
        v.as_f64()
            .filter(|f| f.is_finite() && *f >= 0.0 && *f <= u64::MAX as f64)
            .map(|f| f.round() as u64)
    })
}

fn parse_unclaimed_fingerprints(val: Option<&Value>) -> Option<Vec<UnclaimedFingerprint>> {
    let arr = val?.as_array()?;
    let items = arr
        .iter()
        .filter_map(|v| serde_json::from_value::<UnclaimedFingerprint>(v.clone()).ok())
        .filter(|u| crate::valid_usage_fingerprint(&u.fp_hash))
        .collect();
    Some(items)
}

fn overlay_session_stats(ledger: &mut UsageLedgerFile, data: &Value) {
    if let Some(unclaimed) = parse_unclaimed_fingerprints(
        data.get("ledger")
            .and_then(|l| l.get("unclaimed_fingerprints"))
            .or_else(|| data.get("unclaimed_fingerprints")),
    ) {
        ledger.unclaimed_fingerprints = unclaimed;
    }
    if let Some(ledger_obj) = data.get("ledger").and_then(Value::as_object) {
        if let Some(accounts) = ledger_obj.get("accounts").and_then(Value::as_array) {
            let mut cache = BTreeMap::new();
            for account in accounts {
                let Some(id) = account
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                cache.insert(id.to_owned(), parse_account_stats_entry(account));
            }
            ledger.account_stats_cache = cache;
        }
        if let Some(n) = ledger_obj
            .get("unattributed_sessions")
            .and_then(value_as_u64)
        {
            ledger.unattributed_sessions = n as usize;
        }
        if let Some(t) = ledger_obj.get("unattributed_tokens").and_then(value_as_u64) {
            ledger.unattributed_tokens = t;
        }
        return;
    }
    if let Some(totals) = data.get("account_totals").and_then(Value::as_object) {
        let mut cache = BTreeMap::new();
        for (id, entry) in totals {
            cache.insert(id.clone(), parse_account_stats_entry(entry));
        }
        ledger.account_stats_cache = cache;
        if let Some(n) = data.get("unattributed_sessions").and_then(value_as_u64) {
            ledger.unattributed_sessions = n as usize;
        }
        if let Some(t) = data.get("unattributed_tokens").and_then(value_as_u64) {
            ledger.unattributed_tokens = t;
        }
        return;
    }
    let Some(sessions) = data.get("sessions").and_then(Value::as_array) else {
        return;
    };
    let mut cache: BTreeMap<String, AccountStatsCache> = BTreeMap::new();
    let mut unattr_sessions = 0usize;
    let mut unattr_tokens = 0u64;
    for session in sessions {
        let account_id = session
            .get("account_id")
            .and_then(Value::as_str)
            .unwrap_or("unattributed");
        let tokens = session
            .get("total_tokens")
            .and_then(value_as_u64)
            .unwrap_or(0);
        let cost = session
            .get("cost_usd_est")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0);
        if account_id.is_empty() || account_id == "unattributed" {
            unattr_sessions += 1;
            unattr_tokens = unattr_tokens.saturating_add(tokens);
        } else if account_id.starts_with("draft:") {
            // Draft fingerprints are tracked via unclaimed_fingerprints, never real accounts.
        } else {
            let entry = cache.entry(account_id.to_owned()).or_default();
            entry.attributed_tokens_total = entry.attributed_tokens_total.saturating_add(tokens);
            entry.attributed_cost_usd_est += cost;
        }
    }
    ledger.account_stats_cache = cache;
    ledger.unattributed_sessions = unattr_sessions;
    ledger.unattributed_tokens = unattr_tokens;
}

impl Context {
    pub(crate) fn usage_state_dir(&self) -> Result<PathBuf> {
        let dir = owned_path(&self.root, &self.effective.usage.data_dir)?;
        crate::profile::reject_reparse(&self.root, &dir)?;
        Ok(dir)
    }

    pub(crate) fn usage_ledger_path(&self) -> Result<PathBuf> {
        let path = self.usage_state_dir()?.join("usage-ledger.json");
        crate::profile::reject_reparse(&self.root, &path)?;
        Ok(path)
    }

    fn effective_app_state_dir(&self) -> Option<PathBuf> {
        effective_app_state_dir_override().or_else(|| self.portable_user_data_dir().ok().flatten())
    }

    fn current_fingerprint(&self) -> Option<String> {
        detect_current_fingerprint_for_dir(self.effective_app_state_dir().as_deref())
    }

    fn usage_conv_dir(&self) -> PathBuf {
        if !self.effective.usage.conversations_dir.is_empty() {
            PathBuf::from(&self.effective.usage.conversations_dir)
        } else if let Ok(Some(home)) = self.portable_home_dir() {
            home.join(".gemini")
                .join("antigravity")
                .join("conversations")
        } else {
            default_host_antigravity_dir("conversations")
        }
    }

    fn usage_brain_dir(&self) -> PathBuf {
        if !self.effective.usage.brain_dir.is_empty() {
            PathBuf::from(&self.effective.usage.brain_dir)
        } else if let Ok(Some(home)) = self.portable_home_dir() {
            home.join(".gemini").join("antigravity").join("brain")
        } else {
            default_host_antigravity_dir("brain")
        }
    }

    fn reload_usage_and_sync_runtime(&mut self) -> Result<()> {
        let loaded = crate::load(&self.root)?;
        self.effective.usage = loaded.settings.usage;
        let sync = self.sync_langpack_runtime_if_present();
        self.warn_on_error("LANGPACK_SYNC_FAILED", sync);
        Ok(())
    }

    fn has_usage_cli(&self) -> bool {
        let Ok(node) = owned_path(&self.root, &self.effective.paths.node) else {
            return false;
        };
        let Ok(cli_script) = owned_path(&self.root, "script/usage/cli.mjs") else {
            return false;
        };
        crate::profile::reject_reparse(&self.root, &node).is_ok()
            && crate::profile::reject_reparse(&self.root, &cli_script).is_ok()
            && node.is_file()
            && cli_script.is_file()
    }

    fn sync_ledger_stats(
        &self,
        ledger: &mut UsageLedgerFile,
        run_cli_if_no_sidecar: bool,
    ) -> Result<bool> {
        let state_dir = self.usage_state_dir()?;
        if merge_account_stats_sidecar(&self.root, &state_dir, ledger)? {
            return Ok(true);
        }
        if run_cli_if_no_sidecar
            && self.has_usage_cli()
            && let Ok(data) = self.run_usage_cli("dashboard", &json!({ "range": "all" }), &[])
        {
            if merge_account_stats_sidecar(&self.root, &state_dir, ledger)? {
                return Ok(true);
            }
            if data.get("ledger").and_then(Value::as_object).is_some()
                || data
                    .get("account_totals")
                    .and_then(Value::as_object)
                    .is_some()
            {
                overlay_session_stats(ledger, &data);
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn refresh_ledger_stats_before_snapshot(&self, ledger: &mut UsageLedgerFile) -> Result<bool> {
        let state_dir = self.usage_state_dir()?;
        if self.has_usage_cli()
            && let Ok(data) = self.run_usage_cli("overlay", &json!({}), &[])
        {
            if merge_account_stats_sidecar(&self.root, &state_dir, ledger)? {
                return Ok(true);
            }
            if let Some(popover) = data.get("popover")
                && popover
                    .get("ledger")
                    .and_then(|l| l.get("accounts"))
                    .and_then(Value::as_array)
                    .is_some()
            {
                overlay_session_stats(ledger, popover);
                return Ok(true);
            }
            if data
                .get("ledger")
                .and_then(|l| l.get("accounts"))
                .and_then(Value::as_array)
                .is_some()
                || data
                    .get("account_totals")
                    .and_then(Value::as_object)
                    .is_some()
            {
                overlay_session_stats(ledger, &data);
                return Ok(true);
            }
        }
        self.sync_ledger_stats(ledger, true)
    }

    fn effective_ledger_file(&self, run_cli_if_no_sidecar: bool) -> Result<UsageLedgerFile> {
        let mut ledger_file = load_ledger_file(&self.root, &self.usage_ledger_path()?)?;
        self.sync_ledger_stats(&mut ledger_file, run_cli_if_no_sidecar)?;
        Ok(ledger_file)
    }

    fn run_usage_cli(
        &self,
        subcommand: &str,
        query: &Value,
        extra_args: &[String],
    ) -> Result<Value> {
        let node = owned_path(&self.root, &self.effective.paths.node)?;
        crate::profile::reject_reparse(&self.root, &node)?;
        let cli_script = owned_path(&self.root, "script/usage/cli.mjs")?;
        crate::profile::reject_reparse(&self.root, &cli_script)?;
        if !node.is_file() || !cli_script.is_file() {
            return Err(ConfigError::new(
                "COMPONENT_MISSING",
                "usage",
                "缺少项目 Node 或 script/usage/cli.mjs 采集脚本。",
            ));
        }

        let state_dir = self.usage_state_dir()?;
        fs::create_dir_all(&state_dir).map_err(|_| {
            ConfigError::new("FILE_WRITE", "usage.data_dir", "无法建立用量状态目录。")
        })?;
        crate::profile::reject_reparse(&self.root, &state_dir)?;

        let ledger_path = self.usage_ledger_path()?;
        let conv_dir = self.usage_conv_dir();
        let brain_dir = self.usage_brain_dir();

        // Sanitized usage-only config snapshot (never contains hotspot.passphrase or proxy creds).
        let config_payload = json!({
            "enabled": self.effective.usage.enabled,
            "overlay_enabled": self.effective.usage.overlay_enabled,
            "overlay_slots": self.effective.usage.overlay_slots,
            "overlay_speed_mode": self.effective.usage.overlay_speed_mode,
            "refresh_interval_ms": self.effective.usage.refresh_interval_ms,
            "compact_warn_pct": self.effective.usage.compact_warn_pct,
            "ttl_warn_sec": self.effective.usage.ttl_warn_sec,
            "ttl_override_sec": self.effective.usage.ttl_override_sec,
            "usd_cny_rate": self.effective.usage.usd_cny_rate,
            "quota_auto_cli": self.effective.usage.quota_auto_cli,
            "quota_probe_interval_min": self.effective.usage.quota_probe_interval_min,
            "active_account_id": self.effective.usage.active_account_id,
            "accounts": self.effective.usage.accounts,
            "pricing_overrides": self.effective.usage.pricing_overrides,
        });
        let mut config_file = tempfile::NamedTempFile::new_in(&state_dir)
            .map_err(|_| ConfigError::new("FILE_WRITE", "usage", "无法创建临时用量配置快照。"))?;
        config_file
            .write_all(
                &serde_json::to_vec(&config_payload)
                    .map_err(|_| ConfigError::new("SERIALIZE", "usage", "无法序列化用量配置。"))?,
            )
            .map_err(|_| ConfigError::new("FILE_WRITE", "usage", "无法写入临时用量配置快照。"))?;
        config_file
            .flush()
            .map_err(|_| ConfigError::new("FILE_WRITE", "usage", "无法刷新临时用量配置快照。"))?;

        let mut query_file = tempfile::NamedTempFile::new_in(&state_dir)
            .map_err(|_| ConfigError::new("FILE_WRITE", "usage", "无法创建临时查询参数文件。"))?;
        query_file
            .write_all(
                &serde_json::to_vec(query)
                    .map_err(|_| ConfigError::new("SERIALIZE", "usage", "无法序列化查询参数。"))?,
            )
            .map_err(|_| ConfigError::new("FILE_WRITE", "usage", "无法写入临时查询参数文件。"))?;
        query_file
            .flush()
            .map_err(|_| ConfigError::new("FILE_WRITE", "usage", "无法刷新临时查询参数文件。"))?;

        let mut args = vec![
            "--no-warnings".to_string(),
            cli_script.to_string_lossy().into_owned(),
            subcommand.to_string(),
            "--state-dir".into(),
            state_dir.to_string_lossy().into_owned(),
            "--conv-dir".into(),
            conv_dir.to_string_lossy().into_owned(),
            "--brain-dir".into(),
            brain_dir.to_string_lossy().into_owned(),
            "--config-json".into(),
            config_file.path().to_string_lossy().into_owned(),
            "--query-json".into(),
            query_file.path().to_string_lossy().into_owned(),
            "--ledger-json".into(),
            ledger_path.to_string_lossy().into_owned(),
        ];
        let mut node_env = Vec::new();
        if let Some(app_state_dir) = self.effective_app_state_dir() {
            let dir_str = app_state_dir.to_string_lossy().into_owned();
            args.push("--app-state-dir".into());
            args.push(dir_str.clone());
            node_env.push(("AG_USAGE_APP_STATE_DIR", dir_str));
        }
        let node_env_refs: Vec<(&str, &str)> =
            node_env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        args.extend(extra_args.iter().cloned());

        let timeout = Duration::from_millis(
            self.effective
                .lifecycle
                .control_timeout_ms
                .clamp(5_000, 120_000),
        );
        let output = win32::run_captured(
            &node,
            &args,
            &self.root,
            &node_env_refs,
            timeout,
            CLI_MAX_STDOUT,
            CLI_MAX_STDERR,
        )?;
        if output.stdout_truncated {
            return Err(ConfigError::new(
                "USAGE_CLI_OUTPUT",
                "usage",
                "用量统计脚本输出超出大小上限。",
            ));
        }
        let stdout_text = std::str::from_utf8(&output.stdout).map_err(|_| {
            ConfigError::new(
                "USAGE_CLI_OUTPUT",
                "usage",
                "用量统计脚本未返回有效 UTF-8 JSON。",
            )
        })?;
        let trimmed = stdout_text.trim().trim_start_matches('\u{feff}');
        if let Ok(envelope) = serde_json::from_str::<Value>(trimmed) {
            if envelope.get("ok") == Some(&Value::Bool(true)) {
                return Ok(envelope.get("data").cloned().unwrap_or(Value::Null));
            }
            if envelope.get("ok") == Some(&Value::Bool(false)) {
                let code = envelope
                    .get("error")
                    .and_then(|e| e.get("code"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= 64)
                    .unwrap_or("USAGE_CLI_ERROR");
                let raw_msg = envelope
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("用量统计脚本返回错误。");
                let message = sanitize_short_message(raw_msg, "用量统计脚本返回错误。");
                return Err(ConfigError::new(code, "usage", &message));
            }
        }
        if output.exit_code != Some(0) {
            return Err(ConfigError::new(
                "USAGE_CLI_FAILED",
                "usage",
                "用量统计采集脚本执行失败。",
            ));
        }
        Err(ConfigError::new(
            "USAGE_CLI_OUTPUT",
            "usage",
            "用量统计脚本返回了非预期 JSON 封装。",
        ))
    }

    pub fn get_usage_dashboard(&self, query: UsageDashboardQuery) -> Result<Value> {
        validate_range(query.range.as_deref())?;
        validate_speed_mode(query.speed_mode.as_deref())?;
        validate_lifecycle_state(query.lifecycle_state.as_deref())?;
        let mut data = self.run_usage_cli("dashboard", &json!(query), &[])?;
        let state_dir = self.usage_state_dir()?;
        let mut ledger_file = load_ledger_file(&self.root, &self.usage_ledger_path()?)?;
        merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger_file)?;
        let has_full_totals = data.get("ledger").and_then(Value::as_object).is_some()
            || data
                .get("account_totals")
                .and_then(Value::as_object)
                .is_some();
        let unfiltered = query.range.as_deref() == Some("all")
            && query.from_ms.is_none()
            && query.to_ms.is_none()
            && query.model.as_deref().unwrap_or_default().is_empty()
            && query.account_id.as_deref().unwrap_or_default().is_empty()
            && query.workspace.as_deref().unwrap_or_default().is_empty()
            && query.search.as_deref().unwrap_or_default().is_empty()
            && query.include_excluded != Some(true)
            && matches!(
                query.lifecycle_state.as_deref().unwrap_or("all"),
                "" | "all"
            )
            && query.tag.as_deref().unwrap_or_default().is_empty();
        if has_full_totals || unfiltered {
            overlay_session_stats(&mut ledger_file, &data);
        }
        let ledger = self.build_ledger(&ledger_file);
        if let Some(obj) = data.as_object_mut() {
            obj.insert("ledger".into(), json!(ledger));
        }
        Ok(data)
    }

    fn build_ledger(&self, ledger_file: &UsageLedgerFile) -> crate::usage_ledger::UsageLedger {
        let auto_probe_status = self
            .usage_state_dir()
            .ok()
            .and_then(|dir| load_auto_probe_status(&self.root, &dir));
        let app_state_dir = self.effective_app_state_dir();
        build_usage_ledger_with_context(
            &self.effective.usage,
            ledger_file,
            auto_probe_status,
            app_state_dir.as_deref(),
        )
    }

    fn load_canary_cache(&self, state_dir: &Path) -> Option<QuotaCanaryCache> {
        let path = state_dir.join(QUOTA_CANARY_CACHE_FILENAME);
        if crate::profile::reject_reparse(&self.root, &path).is_err()
            || owned_path(&self.root, &path.to_string_lossy()).is_err()
        {
            return None;
        }
        Self::load_canary_cache_at(state_dir)
    }

    /// Runs the single shared canary cache decision with the real root-bound cache loader
    /// (`load_canary_cache` keeps `reject_reparse` / `owned_path` in front of every read).
    /// `probe_quota_cli_exec` and the canary cache regressions both go through this method.
    fn decide_canary_cache(&self, query: CanaryCacheQuery<'_>) -> CanaryCacheDecision {
        evaluate_canary_cache(|state_dir| self.load_canary_cache(state_dir), query)
    }

    /// Reads and validates the canary cache JSON without needing a `Context`. The caller keeps
    /// the root-bound guards (`reject_reparse`, `owned_path`) in `load_canary_cache`.
    fn load_canary_cache_at(state_dir: &Path) -> Option<QuotaCanaryCache> {
        let path = state_dir.join(QUOTA_CANARY_CACHE_FILENAME);
        let mut file = fs::File::open(&path).ok()?;
        let mut bytes = Vec::new();
        use std::io::Read;
        Read::by_ref(&mut file)
            .take(QUOTA_CANARY_CACHE_LIMIT_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > QUOTA_CANARY_CACHE_LIMIT_BYTES {
            return None;
        }
        let text = std::str::from_utf8(&bytes).ok()?;
        let cache: QuotaCanaryCache =
            serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        if cache.agy_sha256.len() != 64
            || !cache
                .agy_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return None;
        }
        Some(cache)
    }

    fn save_canary_cache(&self, state_dir: &Path, cache: &QuotaCanaryCache) {
        if let Ok(path) = owned_path(
            &self.root,
            &state_dir
                .join(QUOTA_CANARY_CACHE_FILENAME)
                .to_string_lossy(),
        ) && crate::profile::reject_reparse(&self.root, &path).is_ok()
            && let Ok(bytes) = serde_json::to_vec_pretty(cache)
        {
            let _ = atomic_write(&path, &bytes);
        }
    }

    fn remove_canary_cache(&self, state_dir: &Path) {
        let path = state_dir.join(QUOTA_CANARY_CACHE_FILENAME);
        let _ = crate::profile::reject_reparse(&self.root, &path);
        let _ = io::remove_file(&path);
    }

    pub fn get_usage_session(&self, query: UsageSessionQuery) -> Result<Value> {
        if !valid_session_id(&query.session_id) {
            return Err(ConfigError::new(
                "USAGE_SESSION_INVALID",
                "session_id",
                "会话标识格式无效。",
            ));
        }
        let extra = vec!["--session-id".into(), query.session_id.clone()];
        self.run_usage_cli("session", &json!(query), &extra)
    }

    pub fn get_usage_overlay(&self, query: UsageOverlayQuery) -> Result<Value> {
        let mut extra = Vec::new();
        if let Some(ref sid) = query.session_id
            && !sid.is_empty()
        {
            if !valid_session_id(sid) {
                return Err(ConfigError::new(
                    "USAGE_SESSION_INVALID",
                    "session_id",
                    "会话标识格式无效。",
                ));
            }
            extra.push("--session-id".into());
            extra.push(sid.clone());
        }
        self.run_usage_cli("overlay", &json!(query), &extra)
    }

    pub fn export_usage(&self, query: UsageExportQuery) -> Result<Value> {
        if !["json", "csv"].contains(&query.format.as_str()) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "format",
                "导出格式仅支持 json 或 csv。",
            ));
        }
        validate_range(query.range.as_deref())?;
        let state_dir = self.usage_state_dir()?;
        let exports_dir = owned_path(&self.root, &state_dir.join("exports").to_string_lossy())?;
        crate::profile::reject_reparse(&self.root, &exports_dir)?;
        let out_path = match query.output_path.as_deref().map(str::trim) {
            Some(custom) if !custom.is_empty() => {
                let resolved = owned_path(&self.root, custom)?;
                crate::profile::reject_reparse(&self.root, &resolved)?;
                let root_abs = crate::absolute(&self.root, ".")?;
                let rel = crate::config::relative_to_root(&root_abs, &resolved)?
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                let top = rel.split('/').next().unwrap_or_default();
                let in_exports_dir =
                    crate::config::relative_to_root(&exports_dir, &resolved).is_ok();
                let in_state_dir = crate::config::relative_to_root(&state_dir, &resolved).is_ok();
                let top_blocked = [
                    ".local",
                    "app",
                    "bin",
                    "runtime",
                    "firefox",
                    "components",
                    "settings",
                    "gui",
                    "script",
                    "tools",
                    "templates",
                    "cli",
                    "docs",
                    "文档",
                ]
                .contains(&top);
                let root_file_blocked = matches!(
                    rel.as_str(),
                    "config.toml" | "config.example.toml" | "配置示例.toml"
                );
                let proxy_blocked = top == "proxy" && !in_exports_dir;
                let data_blocked = top == "data" && !in_exports_dir;
                let state_blocked = in_state_dir && !in_exports_dir;
                if top_blocked
                    || root_file_blocked
                    || proxy_blocked
                    || data_blocked
                    || state_blocked
                    || win32::same_path(&resolved, &self.usage_ledger_path()?)
                {
                    return Err(ConfigError::new(
                        "PATH_OWNERSHIP",
                        "output_path",
                        "导出路径不能覆盖受保护的系统或配置目录。",
                    ));
                }
                let expected_ext = query.format.as_str();
                if resolved.is_dir()
                    || !resolved
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected_ext))
                {
                    return Err(ConfigError::new(
                        "USAGE_EXPORT_PATH",
                        "output_path",
                        "导出路径须为项目内文件路径，且扩展名须与导出格式一致。",
                    ));
                }
                resolved
            }
            _ => {
                let default_out =
                    exports_dir.join(format!("usage-export-{}.{}", io::now_ms(), query.format));
                let resolved = owned_path(&self.root, &default_out.to_string_lossy())?;
                crate::profile::reject_reparse(&self.root, &resolved)?;
                resolved
            }
        };
        if let Some(parent) = out_path.parent() {
            crate::profile::reject_reparse(&self.root, parent)?;
            fs::create_dir_all(parent).map_err(|_| {
                ConfigError::new("FILE_WRITE", "output_path", "无法创建导出目标目录。")
            })?;
            crate::profile::reject_reparse(&self.root, parent)?;
        }
        let extra = vec![
            "--format".into(),
            query.format.clone(),
            "--out".into(),
            out_path.to_string_lossy().into_owned(),
        ];
        self.run_usage_cli("export", &json!(query), &extra)
    }

    pub fn rebuild_usage_index(&mut self) -> Result<Value> {
        let data = self.run_usage_cli("rebuild", &json!({}), &[])?;
        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        let mut updated = merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?;
        if data.get("ledger").is_some()
            || data.get("account_totals").is_some()
            || data.get("sessions").is_some()
        {
            overlay_session_stats(&mut ledger, &data);
            updated = true;
        }
        if updated {
            save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        }
        drop(_ledger_lock);
        let indexed_sessions = data
            .get("indexed_sessions")
            .and_then(value_as_u64)
            .unwrap_or(0);
        let preserved_archived = data
            .get("preserved_archived")
            .and_then(value_as_u64)
            .unwrap_or(0);
        let duration_ms = data.get("duration_ms").and_then(value_as_u64).unwrap_or(0);
        Ok(json!({
            "indexed_sessions": indexed_sessions,
            "preserved_archived": preserved_archived,
            "duration_ms": duration_ms,
        }))
    }

    pub fn get_usage_ledger(&self) -> Result<Value> {
        let ledger_file = self.effective_ledger_file(true)?;
        Ok(json!(self.build_ledger(&ledger_file)))
    }

    pub fn set_usage_active_account(&mut self, account_id: &str) -> Result<Value> {
        self.assert_settings(true)?;
        if !account_id.is_empty()
            && !self
                .effective
                .usage
                .accounts
                .iter()
                .any(|a| a.id == account_id)
        {
            return Err(ConfigError::new(
                "USAGE_ACCOUNT_NOT_FOUND",
                "account_id",
                "指定的本地账号档案不存在。",
            ));
        }
        let document =
            usage_accounts_document(&self.root, &self.effective.usage.accounts, account_id)?;
        let config_path = self.root.join("config.toml");
        crate::profile::reject_reparse(&self.root, &config_path)?;
        atomic_write(&config_path, document.as_bytes())?;
        self.reload_usage_and_sync_runtime()?;
        Ok(json!(
            self.build_ledger(&self.effective_ledger_file(false)?)
        ))
    }

    pub fn save_usage_account(&mut self, account: UsageAccount) -> Result<Value> {
        self.assert_settings(true)?;
        if !crate::id_valid(&account.id)
            || account.id.eq_ignore_ascii_case("unattributed")
            || !crate::config::safe_string(&account.label)
            || account.label.chars().count() > 64
            || !["pro", "ultra", "custom"].contains(&account.tier.as_str())
            || !account.share_budget_pct.is_finite()
            || !(0.0..=100.0).contains(&account.share_budget_pct)
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "account",
                "账号 ID、标签、套餐档位或份额上限无效。",
            ));
        }
        if !account.auto_match_fingerprint.is_empty()
            && !crate::valid_usage_fingerprint(&account.auto_match_fingerprint)
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "account.auto_match_fingerprint",
                "自动识别指纹须为空或 16 位小写十六进制 SHA-256 前缀。",
            ));
        }
        if let Some(pool_usd) = account.manual_weekly_pool_usd
            && (!pool_usd.is_finite() || pool_usd <= 0.0 || pool_usd > 1_000_000.0)
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "account.manual_weekly_pool_usd",
                "共享等效周池参考金额须为大于 0 且不超过 1000000 的有限数值。",
            ));
        }
        if !account.auto_match_fingerprint.is_empty()
            && self.effective.usage.accounts.iter().any(|a| {
                a.id != account.id && a.auto_match_fingerprint == account.auto_match_fingerprint
            })
        {
            return Err(ConfigError::new(
                "ACCOUNT_FINGERPRINT_CONFLICT",
                "account.auto_match_fingerprint",
                "该登录指纹已绑定到其他本地账号。",
            ));
        }
        let claimed_fp = account.auto_match_fingerprint.clone();
        let acc_id = account.id.clone();
        let mut accounts = self.effective.usage.accounts.clone();
        if let Some(existing) = accounts.iter_mut().find(|a| a.id == account.id) {
            *existing = account;
        } else if accounts
            .iter()
            .any(|a| a.id.eq_ignore_ascii_case(&account.id))
        {
            return Err(ConfigError::new(
                "USAGE_ACCOUNT_DUPLICATE",
                "account.id",
                "存在仅大小写不同的重复账号 ID。",
            ));
        } else {
            accounts.push(account);
        }
        let document = usage_accounts_document(
            &self.root,
            &accounts,
            &self.effective.usage.active_account_id,
        )?;
        let config_path = self.root.join("config.toml");
        crate::profile::reject_reparse(&self.root, &config_path)?;
        atomic_write(&config_path, document.as_bytes())?;
        self.reload_usage_and_sync_runtime()?;

        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        let mut updated = false;
        if !claimed_fp.is_empty() && self.has_usage_cli() {
            match self.run_usage_cli(
                "claim-fingerprint",
                &json!({ "fp_hash": claimed_fp, "account_id": acc_id }),
                &[
                    "--fp-hash".into(),
                    claimed_fp.clone(),
                    "--account-id".into(),
                    acc_id,
                ],
            ) {
                Ok(data) => {
                    if merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)? {
                        updated = true;
                    } else if data.get("ledger").is_some()
                        || data.get("account_totals").is_some()
                        || data.get("unclaimed_fingerprints").is_some()
                    {
                        overlay_session_stats(&mut ledger, &data);
                        updated = true;
                    }
                }
                Err(err) => {
                    self.warn_on_error("USAGE_CLAIM_DEFERRED", Err(err));
                    if merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)? {
                        updated = true;
                    }
                }
            }
        } else if merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)? {
            updated = true;
        }
        if !claimed_fp.is_empty() {
            let prev = ledger.unclaimed_fingerprints.len();
            ledger
                .unclaimed_fingerprints
                .retain(|u| u.fp_hash != claimed_fp);
            if ledger.unclaimed_fingerprints.len() != prev {
                updated = true;
            }
        }
        if updated {
            save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        }
        drop(_ledger_lock);
        Ok(json!(self.build_ledger(&ledger)))
    }

    pub fn delete_usage_account(&mut self, account_id: &str) -> Result<Value> {
        self.assert_settings(true)?;
        let mut accounts = self.effective.usage.accounts.clone();
        let Some(pos) = accounts.iter().position(|a| a.id == account_id) else {
            return Err(ConfigError::new(
                "USAGE_ACCOUNT_NOT_FOUND",
                "account_id",
                "待删除的本地账号档案不存在。",
            ));
        };
        accounts.remove(pos);
        let next_active = if self.effective.usage.active_account_id == account_id {
            ""
        } else {
            self.effective.usage.active_account_id.as_str()
        };
        let document = usage_accounts_document(&self.root, &accounts, next_active)?;
        let config_path = self.root.join("config.toml");
        crate::profile::reject_reparse(&self.root, &config_path)?;
        atomic_write(&config_path, document.as_bytes())?;

        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?;
        let mut reassigned_sessions = 0usize;
        for assigned in ledger.session_accounts.values_mut() {
            if assigned == account_id {
                *assigned = "unattributed".into();
                reassigned_sessions += 1;
            }
        }
        if let Some(removed_stats) = ledger.account_stats_cache.remove(account_id) {
            ledger.unattributed_tokens = ledger
                .unattributed_tokens
                .saturating_add(removed_stats.attributed_tokens_total);
        }
        if reassigned_sessions > 0 {
            ledger.unattributed_sessions = ledger
                .unattributed_sessions
                .saturating_add(reassigned_sessions);
        }
        let removed_ids: std::collections::HashSet<String> = ledger
            .quota_snapshots
            .iter()
            .filter(|s| s.account_id == account_id)
            .map(|s| s.id.clone())
            .collect();
        ledger
            .quota_snapshots
            .retain(|s| s.account_id != account_id);
        ledger
            .snapshot_baselines
            .retain(|id, _| !removed_ids.contains(id));
        ledger
            .solo_claimed_snapshot_ids
            .retain(|id| !removed_ids.contains(id));
        ledger.solo_windows.retain(|w| w.account_id != account_id);
        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        self.reload_usage_and_sync_runtime()?;

        let mut cli_synced = false;
        if self.has_usage_cli() {
            match self.run_usage_cli("dashboard", &json!({ "range": "all" }), &[]) {
                Ok(data) => {
                    let sidecar_cleaned = load_account_stats_sidecar(&self.root, &state_dir)?
                        .is_some_and(|s| !s.account_totals.contains_key(account_id));
                    if sidecar_cleaned
                        && merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?
                    {
                        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
                        cli_synced = true;
                    } else if (data.get("ledger").and_then(Value::as_object).is_some()
                        || data
                            .get("account_totals")
                            .and_then(Value::as_object)
                            .is_some())
                        && data
                            .get("account_totals")
                            .and_then(Value::as_object)
                            .is_none_or(|t| !t.contains_key(account_id))
                    {
                        overlay_session_stats(&mut ledger, &data);
                        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
                        cli_synced = true;
                    }
                }
                Err(err) => {
                    self.warn_on_error("USAGE_DELETE_SYNC_FAILED", Err(err));
                }
            }
        }
        if !cli_synced {
            remove_account_from_stats_sidecar(
                &self.root,
                &state_dir,
                account_id,
                reassigned_sessions,
            )?;
        }
        drop(_ledger_lock);

        Ok(json!(self.build_ledger(&ledger)))
    }

    pub fn assign_usage_session_account(
        &mut self,
        session_id: &str,
        account_id: &str,
        cascade_subagents: bool,
    ) -> Result<Value> {
        self.assert_settings(true)?;
        if !valid_session_id(session_id) {
            return Err(ConfigError::new(
                "USAGE_SESSION_INVALID",
                "session_id",
                "会话标识格式无效。",
            ));
        }
        let normalized = self.normalize_usage_account_id(account_id)?;
        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        ledger
            .session_accounts
            .insert(session_id.to_owned(), normalized.clone());
        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        if self.has_usage_cli() {
            let cli_res = self
                .run_usage_cli(
                    "assign-steps",
                    &json!({
                        "session_id": session_id,
                        "account_id": normalized,
                        "cascade_subagents": cascade_subagents,
                    }),
                    &[
                        "--session-id".into(),
                        session_id.to_owned(),
                        "--account-id".into(),
                        normalized.clone(),
                    ],
                )
                .or_else(|_| self.run_usage_cli("dashboard", &json!({ "range": "all" }), &[]));
            if let Ok(data) = cli_res {
                let mut dirty = false;
                if let Some(ids) = data.get("updated_session_ids").and_then(Value::as_array) {
                    for sid in ids.iter().filter_map(Value::as_str) {
                        if !sid.is_empty() {
                            ledger
                                .session_accounts
                                .insert(sid.to_owned(), normalized.clone());
                            dirty = true;
                        }
                    }
                }
                if merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)? {
                    dirty = true;
                } else if data.get("ledger").and_then(Value::as_object).is_some()
                    || data
                        .get("account_totals")
                        .and_then(Value::as_object)
                        .is_some()
                {
                    overlay_session_stats(&mut ledger, &data);
                    dirty = true;
                }
                if dirty {
                    save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
                }
            }
        } else {
            merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?;
        }
        drop(_ledger_lock);
        Ok(json!(self.build_ledger(&ledger)))
    }

    fn normalize_usage_account_id(&self, account_id: &str) -> Result<String> {
        if account_id.is_empty() || account_id == "unattributed" {
            Ok("unattributed".to_string())
        } else if self
            .effective
            .usage
            .accounts
            .iter()
            .any(|a| a.id == account_id)
        {
            Ok(account_id.to_owned())
        } else {
            Err(ConfigError::new(
                "USAGE_ACCOUNT_NOT_FOUND",
                "account_id",
                "指定的本地账号档案不存在。",
            ))
        }
    }

    pub fn bind_usage_current_account(&mut self, account_id: &str, force: bool) -> Result<Value> {
        self.assert_settings(true)?;
        if !self
            .effective
            .usage
            .accounts
            .iter()
            .any(|a| a.id == account_id)
        {
            return Err(ConfigError::new(
                "USAGE_ACCOUNT_NOT_FOUND",
                "account_id",
                "指定的本地账号档案不存在。",
            ));
        }
        let fp = self.current_fingerprint().ok_or_else(|| {
            ConfigError::new(
                "ACCOUNT_FINGERPRINT_UNAVAILABLE",
                "account_id",
                "未检测到当前 Antigravity 登录指纹，请确认客户端已登录。",
            )
        })?;
        let mut accounts = self.effective.usage.accounts.clone();
        let has_conflict = accounts
            .iter()
            .any(|a| a.id != account_id && a.auto_match_fingerprint == fp);
        if has_conflict && !force {
            return Err(ConfigError::new(
                "ACCOUNT_FINGERPRINT_CONFLICT",
                "account_id",
                "该登录指纹已绑定到其他本地账号；若需强行改绑请传 force: true。",
            ));
        }
        if has_conflict && force {
            for other in &mut accounts {
                if other.id != account_id && other.auto_match_fingerprint == fp {
                    other.auto_match_fingerprint.clear();
                }
            }
        }
        if let Some(target) = accounts.iter_mut().find(|a| a.id == account_id) {
            target.auto_match_fingerprint = fp.clone();
        }
        let document = usage_accounts_document(
            &self.root,
            &accounts,
            &self.effective.usage.active_account_id,
        )?;
        let config_path = self.root.join("config.toml");
        crate::profile::reject_reparse(&self.root, &config_path)?;
        atomic_write(&config_path, document.as_bytes())?;
        self.reload_usage_and_sync_runtime()?;

        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        let mut updated = false;
        if self.has_usage_cli() {
            match self.run_usage_cli(
                "claim-fingerprint",
                &json!({ "fp_hash": fp, "account_id": account_id }),
                &[
                    "--fp-hash".into(),
                    fp.clone(),
                    "--account-id".into(),
                    account_id.to_owned(),
                ],
            ) {
                Ok(data) => {
                    if merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)? {
                        updated = true;
                    } else if data.get("ledger").is_some()
                        || data.get("account_totals").is_some()
                        || data.get("unclaimed_fingerprints").is_some()
                    {
                        overlay_session_stats(&mut ledger, &data);
                        updated = true;
                    }
                }
                Err(err) => {
                    self.warn_on_error("USAGE_CLAIM_DEFERRED", Err(err));
                    if merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)? {
                        updated = true;
                    }
                }
            }
        } else if merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)? {
            updated = true;
        }
        let prev = ledger.unclaimed_fingerprints.len();
        ledger.unclaimed_fingerprints.retain(|u| u.fp_hash != fp);
        if ledger.unclaimed_fingerprints.len() != prev {
            updated = true;
        }
        if !ledger.account_fingerprint_anchors.contains_key(account_id) {
            let earliest_snap = ledger
                .quota_snapshots
                .iter()
                .filter(|s| s.account_id == account_id)
                .map(|s| s.recorded_at_ms)
                .min();
            ledger.account_fingerprint_anchors.insert(
                account_id.to_owned(),
                earliest_snap.unwrap_or_else(io::now_ms),
            );
            updated = true;
        }
        if updated {
            save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        }
        drop(_ledger_lock);
        Ok(json!(self.build_ledger(&ledger)))
    }

    pub fn assign_usage_steps_account(
        &mut self,
        session_id: &str,
        start_step_idx: i64,
        end_step_idx: i64,
        account_id: &str,
    ) -> Result<Value> {
        self.assert_settings(true)?;
        if !valid_session_id(session_id) {
            return Err(ConfigError::new(
                "USAGE_SESSION_INVALID",
                "session_id",
                "会话标识格式无效。",
            ));
        }
        if start_step_idx < 0 || end_step_idx < start_step_idx {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "step_range",
                "步骤区间无效，须满足 0 <= start_step_idx <= end_step_idx。",
            ));
        }
        let normalized = self.normalize_usage_account_id(account_id)?;
        let data = self.run_usage_cli(
            "assign-steps",
            &json!({
                "session_id": session_id,
                "start_step_idx": start_step_idx,
                "end_step_idx": end_step_idx,
                "account_id": normalized,
            }),
            &[
                "--session-id".into(),
                session_id.to_owned(),
                "--account-id".into(),
                normalized,
                "--start-step".into(),
                start_step_idx.to_string(),
                "--end-step".into(),
                end_step_idx.to_string(),
            ],
        )?;
        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        ledger.session_accounts.remove(session_id);
        if !merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?
            && (data.get("ledger").is_some()
                || data.get("account_totals").is_some()
                || data.get("unclaimed_fingerprints").is_some())
        {
            overlay_session_stats(&mut ledger, &data);
        }
        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        drop(_ledger_lock);
        Ok(json!(self.build_ledger(&ledger)))
    }

    pub fn batch_assign_usage_account(&mut self, query: UsageBatchAssignQuery) -> Result<Value> {
        self.assert_settings(true)?;
        let normalized = self.normalize_usage_account_id(&query.account_id)?;
        let project_id = query
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let workspace = query
            .workspace
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if project_id
            .as_deref()
            .is_some_and(|s| s.chars().any(char::is_control))
            || workspace
                .as_deref()
                .is_some_and(|s| s.chars().any(char::is_control))
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "filters",
                "项目或工作区筛选条件包含非法控制字符。",
            ));
        }
        if project_id.is_none()
            && workspace.is_none()
            && query.from_ms.is_none()
            && query.to_ms.is_none()
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "filters",
                "批量改标至少需要提供一个筛选条件（项目、工作区或时间范围）。",
            ));
        }
        if let (Some(from_ms), Some(to_ms)) = (query.from_ms, query.to_ms)
            && from_ms > to_ms
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "from_ms",
                "起始时间不能晚于结束时间。",
            ));
        }
        let normalized_query = UsageBatchAssignQuery {
            account_id: normalized,
            project_id,
            workspace,
            from_ms: query.from_ms,
            to_ms: query.to_ms,
            only_unattributed: query.only_unattributed,
        };
        let data = self.run_usage_cli("batch-assign", &json!(normalized_query), &[])?;
        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        let mut updated = merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?;
        if !updated
            && (data.get("ledger").is_some()
                || data.get("account_totals").is_some()
                || data.get("unclaimed_fingerprints").is_some())
        {
            overlay_session_stats(&mut ledger, &data);
            updated = true;
        }
        if let Some(ids) = data.get("updated_session_ids").and_then(Value::as_array) {
            for sid in ids.iter().filter_map(Value::as_str) {
                if ledger.session_accounts.remove(sid).is_some() {
                    updated = true;
                }
            }
        }
        if updated {
            save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        }
        drop(_ledger_lock);
        let updated_sessions = data
            .get("updated_sessions")
            .and_then(value_as_u64)
            .unwrap_or(0);
        let updated_steps = data
            .get("updated_steps")
            .and_then(value_as_u64)
            .unwrap_or(0);
        Ok(json!({
            "updated_sessions": updated_sessions,
            "updated_steps": updated_steps,
            "ledger": self.build_ledger(&ledger),
        }))
    }

    pub fn save_usage_session_annotation(
        &mut self,
        query: UsageSessionAnnotationQuery,
    ) -> Result<Value> {
        self.assert_settings(true)?;
        if !valid_session_id(&query.session_id) {
            return Err(ConfigError::new(
                "USAGE_SESSION_INVALID",
                "session_id",
                "会话标识格式无效。",
            ));
        }
        let normalized_tags = if let Some(ref tags) = query.tags {
            if tags.len() > 16 {
                return Err(ConfigError::new(
                    "CONFIG_INVALID",
                    "tags",
                    "单条会话最多支持 16 个标签。",
                ));
            }
            let mut clean = Vec::with_capacity(tags.len());
            for tag in tags {
                let trimmed = tag.trim();
                if trimmed.is_empty()
                    || trimmed.chars().count() > 32
                    || trimmed.chars().any(char::is_control)
                {
                    return Err(ConfigError::new(
                        "CONFIG_INVALID",
                        "tags",
                        "标签不可为空、超过 32 个字符或包含控制字符。",
                    ));
                }
                clean.push(trimmed.to_owned());
            }
            Some(clean)
        } else {
            None
        };
        if let Some(ref note) = query.note
            && (note.chars().count() > 500
                || note
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')))
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "note",
                "备注不能超过 500 个字符或包含非法控制字符。",
            ));
        }
        let normalized_query = UsageSessionAnnotationQuery {
            session_id: query.session_id.clone(),
            tags: normalized_tags,
            note: query.note,
            pinned: query.pinned,
            exclude_from_totals: query.exclude_from_totals,
            cascade_subagents: query.cascade_subagents,
        };
        let data = self.run_usage_cli(
            "save-annotation",
            &json!(normalized_query),
            &["--session-id".into(), query.session_id.clone()],
        )?;
        if normalized_query.exclude_from_totals.is_some() {
            let state_dir = self.usage_state_dir()?;
            let ledger_path = self.usage_ledger_path()?;
            let _ledger_lock =
                acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
            let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
            let mut updated = merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?;
            if !updated
                && (data.get("ledger").is_some()
                    || data.get("account_totals").is_some()
                    || data.get("unclaimed_fingerprints").is_some())
            {
                overlay_session_stats(&mut ledger, &data);
                updated = true;
            }
            if updated {
                save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
            }
        }
        if let Some(annotation) = data.get("annotation") {
            Ok(json!({
                "session_id": query.session_id,
                "annotation": annotation,
            }))
        } else {
            Ok(data)
        }
    }

    pub fn restore_usage_session_attribution(
        &mut self,
        session_id: &str,
        cascade_subagents: bool,
    ) -> Result<Value> {
        self.assert_settings(true)?;
        if !valid_session_id(session_id) {
            return Err(ConfigError::new(
                "USAGE_SESSION_INVALID",
                "session_id",
                "会话标识格式无效。",
            ));
        }
        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        ledger.session_accounts.remove(session_id);
        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;

        if self.has_usage_cli() {
            let data = self.run_usage_cli(
                "restore-attribution",
                &json!({
                    "session_id": session_id,
                    "cascade_subagents": cascade_subagents,
                }),
                &[
                    "--session-id".into(),
                    session_id.to_owned(),
                    "--cascade-subagents".into(),
                    if cascade_subagents { "true" } else { "false" }.into(),
                ],
            )?;
            if let Some(ids) = data.get("updated_session_ids").and_then(Value::as_array) {
                for sid in ids.iter().filter_map(Value::as_str) {
                    if !sid.is_empty() {
                        ledger.session_accounts.remove(sid);
                    }
                }
            }
            if !merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?
                && (data.get("ledger").is_some()
                    || data.get("account_totals").is_some()
                    || data.get("unclaimed_fingerprints").is_some())
            {
                overlay_session_stats(&mut ledger, &data);
            }
            save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        } else {
            merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?;
        }
        drop(_ledger_lock);
        Ok(json!(self.build_ledger(&ledger)))
    }

    pub fn reset_usage_ledger(
        &mut self,
        confirm: &str,
        clear_quota_snapshots: bool,
    ) -> Result<Value> {
        self.assert_settings(true)?;
        if confirm != "RESET_USAGE_LEDGER" {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "confirm",
                "清空重设账本必须传入精确确认口令 RESET_USAGE_LEDGER。",
            ));
        }
        let reset_at_ms = io::now_ms();
        let state_dir = self.usage_state_dir()?;
        fs::create_dir_all(&state_dir).map_err(|_| {
            ConfigError::new("FILE_WRITE", "usage.data_dir", "无法建立用量状态目录。")
        })?;
        crate::profile::reject_reparse(&self.root, &state_dir)?;

        let backups_dir = owned_path(&self.root, &state_dir.join("backups").to_string_lossy())?;
        crate::profile::reject_reparse(&self.root, &backups_dir)?;
        fs::create_dir_all(&backups_dir).map_err(|_| {
            ConfigError::new("FILE_WRITE", "usage.data_dir", "无法创建用量账本备份目录。")
        })?;
        crate::profile::reject_reparse(&self.root, &backups_dir)?;

        let mut backup_dir = owned_path(
            &self.root,
            &backups_dir
                .join(format!("reset-{reset_at_ms}"))
                .to_string_lossy(),
        )?;
        if backup_dir.exists() {
            let mut suffix = 1_u32;
            loop {
                let candidate = owned_path(
                    &self.root,
                    &backups_dir
                        .join(format!("reset-{reset_at_ms}-{suffix}"))
                        .to_string_lossy(),
                )?;
                if !candidate.exists() {
                    backup_dir = candidate;
                    break;
                }
                suffix = suffix.saturating_add(1);
            }
        }
        crate::profile::reject_reparse(&self.root, &backup_dir)?;
        fs::create_dir_all(&backup_dir).map_err(|_| {
            ConfigError::new("FILE_WRITE", "usage.data_dir", "无法创建本次重置备份目录。")
        })?;
        crate::profile::reject_reparse(&self.root, &backup_dir)?;

        for filename in [
            "usage-index.sqlite",
            "usage-index.sqlite-wal",
            "usage-index.sqlite-shm",
            "usage-ledger.json",
        ] {
            let src = state_dir.join(filename);
            crate::profile::reject_reparse(&self.root, &src)?;
            if src.is_file() {
                let dst = backup_dir.join(filename);
                crate::profile::reject_reparse(&self.root, &dst)?;
                fs::copy(&src, &dst).map_err(|_| {
                    ConfigError::new("FILE_WRITE", filename, "备份现有用量账本文件失败。")
                })?;
            }
        }

        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        ledger.session_accounts.clear();
        ledger.account_stats_cache.clear();
        ledger.unattributed_sessions = 0;
        ledger.unattributed_tokens = 0;
        ledger.unclaimed_fingerprints.clear();
        if clear_quota_snapshots {
            ledger.quota_snapshots.clear();
            ledger.snapshot_baselines.clear();
            ledger.solo_claimed_snapshot_ids.clear();
            ledger.solo_windows.clear();
        }
        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;

        let (cleared_sessions, cleared_steps) = if self.has_usage_cli() {
            let data =
                self.run_usage_cli("reset-ledger", &json!({ "reset_at_ms": reset_at_ms }), &[])?;
            let sessions = data
                .get("cleared_sessions")
                .and_then(value_as_u64)
                .unwrap_or(0) as usize;
            let steps = data
                .get("cleared_steps")
                .and_then(value_as_u64)
                .unwrap_or(0) as usize;
            if !merge_account_stats_sidecar(&self.root, &state_dir, &mut ledger)?
                && (data.get("ledger").is_some()
                    || data.get("account_totals").is_some()
                    || data.get("unclaimed_fingerprints").is_some())
            {
                overlay_session_stats(&mut ledger, &data);
            }
            save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
            (sessions, steps)
        } else {
            for filename in [
                "usage-index.sqlite",
                "usage-index.sqlite-wal",
                "usage-index.sqlite-shm",
                "account-stats.json",
                "overlay-snapshot.json",
            ] {
                let path = state_dir.join(filename);
                crate::profile::reject_reparse(&self.root, &path)?;
                if path.is_file() {
                    fs::remove_file(&path).map_err(|_| {
                        ConfigError::new("FILE_WRITE", filename, "清理旧用量索引缓存文件失败。")
                    })?;
                }
            }
            (0, 0)
        };
        drop(_ledger_lock);

        let root_abs = crate::absolute(&self.root, ".")?;
        let backup_dir_rel = crate::config::relative_to_root(&root_abs, &backup_dir)?
            .to_string_lossy()
            .replace('\\', "/");
        Ok(json!({
            "reset_at_ms": reset_at_ms,
            "backup_dir": backup_dir_rel,
            "cleared_sessions": cleared_sessions,
            "cleared_steps": cleared_steps,
            "ledger": self.build_ledger(&ledger),
        }))
    }

    pub fn set_usage_quota_solo_claimed(
        &mut self,
        snapshot_id: &str,
        solo_claimed: bool,
    ) -> Result<Value> {
        self.assert_settings(true)?;
        let snapshot_id = snapshot_id.trim();
        if snapshot_id.is_empty() {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "snapshot_id",
                "额度快照 ID 不能为空。",
            ));
        }
        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        if !ledger.quota_snapshots.iter().any(|s| s.id == snapshot_id) {
            return Err(ConfigError::new(
                "USAGE_SNAPSHOT_NOT_FOUND",
                "snapshot_id",
                "指定的额度快照不存在。",
            ));
        }
        if solo_claimed {
            if !ledger
                .solo_claimed_snapshot_ids
                .iter()
                .any(|id| id == snapshot_id)
            {
                ledger
                    .solo_claimed_snapshot_ids
                    .push(snapshot_id.to_owned());
            }
        } else {
            ledger
                .solo_claimed_snapshot_ids
                .retain(|id| id != snapshot_id);
        }
        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        drop(_ledger_lock);
        self.sync_ledger_stats(&mut ledger, false)?;
        Ok(json!(self.build_ledger(&ledger)))
    }

    pub fn delete_usage_quota_snapshot(&mut self, snapshot_id: &str) -> Result<Value> {
        self.assert_settings(true)?;
        let snapshot_id = snapshot_id.trim();
        if snapshot_id.is_empty() {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "id",
                "额度快照 ID 不能为空。",
            ));
        }
        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        let deleted = delete_quota_snapshot(&mut ledger, snapshot_id).ok_or_else(|| {
            ConfigError::new("USAGE_SNAPSHOT_NOT_FOUND", "id", "指定的额度快照不存在。")
        })?;
        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        drop(_ledger_lock);
        self.sync_ledger_stats(&mut ledger, false)?;
        Ok(json!({
            "deleted_id": deleted.snapshot.id,
            "account_id": deleted.snapshot.account_id,
            "bucket": deleted.snapshot.bucket,
            "window": deleted.snapshot.window,
            "remaining_pct": deleted.snapshot.remaining_pct,
            "recorded_at_ms": deleted.snapshot.recorded_at_ms,
            "baseline_removed": deleted.baseline_removed,
            "solo_claim_removed": deleted.solo_claim_removed,
            "remaining_snapshots": ledger.quota_snapshots.len(),
            "ledger": self.build_ledger(&ledger),
        }))
    }

    pub fn set_usage_solo_window(&mut self, query: SetUsageSoloWindowQuery) -> Result<Value> {
        self.assert_settings(true)?;
        let state_dir = self.usage_state_dir()?;
        let ledger_path = self.usage_ledger_path()?;
        let _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        let local_offset = local_timezone_offset_minutes();

        match query.op.as_str() {
            "add" => {
                if query.id.is_some() {
                    return Err(ConfigError::new(
                        "INPUT_JSON",
                        "id",
                        "新增独享时段不应传入 id。",
                    ));
                }
                let account_id = query
                    .account_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ConfigError::new("CONFIG_INVALID", "account_id", "缺少目标账号 ID。")
                    })?;
                if !self
                    .effective
                    .usage
                    .accounts
                    .iter()
                    .any(|a| a.id == account_id)
                {
                    return Err(ConfigError::new(
                        "USAGE_ACCOUNT_NOT_FOUND",
                        "account_id",
                        "指定的本地账号档案不存在。",
                    ));
                }
                let start_mode = query
                    .start_mode
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("exact");
                let start_ms = match start_mode {
                    "fingerprint_zero" => {
                        if query.start_ms.is_some() || query.start_iso.is_some() {
                            return Err(ConfigError::new(
                                "INPUT_JSON",
                                "start_mode",
                                "使用 fingerprint_zero 时不应同时指定 start_ms 或 start_iso。",
                            ));
                        }
                        resolve_account_fingerprint_anchor(&ledger, account_id).ok_or_else(|| {
                            ConfigError::new(
                                "USAGE_ANCHOR_UNAVAILABLE",
                                "start_mode",
                                "该账号尚无指纹或账本时间锚点，请先绑定指纹或指定具体开始时间。",
                            )
                        })?
                    }
                    "exact" => resolve_optional_timestamp_ms(
                        query.start_ms,
                        query.start_iso.as_deref(),
                        "start_ms",
                        "start_iso",
                        local_offset,
                    )?
                    .ok_or_else(|| {
                        ConfigError::new("CONFIG_INVALID", "start_ms", "缺少独享时段开始时间。")
                    })?,
                    _ => {
                        return Err(ConfigError::new(
                            "CONFIG_INVALID",
                            "start_mode",
                            "start_mode 仅支持 exact 或 fingerprint_zero。",
                        ));
                    }
                };
                let end_ms = if query.unbounded == Some(true) {
                    if query.end_ms.is_some() || query.end_iso.is_some() {
                        return Err(ConfigError::new(
                            "INPUT_JSON",
                            "unbounded",
                            "持续独享 (unbounded=true) 不应同时传入 end_ms 或 end_iso。",
                        ));
                    }
                    None
                } else {
                    let resolved = resolve_optional_timestamp_ms(
                        query.end_ms,
                        query.end_iso.as_deref(),
                        "end_ms",
                        "end_iso",
                        local_offset,
                    )?
                    .ok_or_else(|| {
                        ConfigError::new(
                            "CONFIG_INVALID",
                            "end_ms",
                            "缺少独享时段结束时间（或设置 unbounded=true 开启持续独享）。",
                        )
                    })?;
                    if start_ms >= resolved {
                        return Err(ConfigError::new(
                            "CONFIG_INVALID",
                            "end_ms",
                            "独享时段开始时间必须早于结束时间。",
                        ));
                    }
                    if resolved - start_ms < SOLO_WINDOW_MIN_DURATION_MS {
                        return Err(ConfigError::new(
                            "CONFIG_INVALID",
                            "end_ms",
                            "有限独享时段长度须至少为 10 分钟。",
                        ));
                    }
                    Some(resolved)
                };
                check_solo_window_overlap(&ledger, account_id, None, start_ms, end_ms)?;
                let note = validate_solo_note(query.note)?;
                let now_ms = io::now_ms();
                ledger.solo_windows.push(UsageSoloWindow {
                    id: next_solo_window_id(now_ms),
                    account_id: account_id.to_owned(),
                    start_ms,
                    start_mode: start_mode.to_owned(),
                    end_ms,
                    note,
                    created_at_ms: now_ms,
                });
            }
            "update" => {
                let window_id = query
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ConfigError::new("CONFIG_INVALID", "id", "缺少待更新的独享时段 ID。")
                    })?;
                let Some(existing_idx) = ledger.solo_windows.iter().position(|w| w.id == window_id)
                else {
                    return Err(ConfigError::new(
                        "USAGE_SOLO_WINDOW_NOT_FOUND",
                        "id",
                        "指定的独享时段不存在。",
                    ));
                };
                let existing = ledger.solo_windows[existing_idx].clone();
                if let Some(ref req_acc) = query.account_id
                    && req_acc.trim() != existing.account_id
                {
                    return Err(ConfigError::new(
                        "CONFIG_INVALID",
                        "account_id",
                        "独享时段严格归属原账号，不允许跨账号转移。",
                    ));
                }
                let next_start_mode = query
                    .start_mode
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(if query.start_ms.is_some() || query.start_iso.is_some() {
                        "exact"
                    } else {
                        existing.start_mode.as_str()
                    });
                let next_start_ms = match next_start_mode {
                    "fingerprint_zero" => {
                        if query.start_ms.is_some() || query.start_iso.is_some() {
                            return Err(ConfigError::new(
                                "INPUT_JSON",
                                "start_mode",
                                "使用 fingerprint_zero 时不应同时指定 start_ms 或 start_iso。",
                            ));
                        }
                        if query.start_mode.is_some() {
                            resolve_account_fingerprint_anchor(&ledger, &existing.account_id)
                                .ok_or_else(|| {
                                    ConfigError::new(
                                        "USAGE_ANCHOR_UNAVAILABLE",
                                        "start_mode",
                                        "该账号尚无指纹或账本时间锚点。",
                                    )
                                })?
                        } else {
                            existing.start_ms
                        }
                    }
                    "exact" => resolve_optional_timestamp_ms(
                        query.start_ms,
                        query.start_iso.as_deref(),
                        "start_ms",
                        "start_iso",
                        local_offset,
                    )?
                    .unwrap_or(existing.start_ms),
                    _ => {
                        return Err(ConfigError::new(
                            "CONFIG_INVALID",
                            "start_mode",
                            "start_mode 仅支持 exact 或 fingerprint_zero。",
                        ));
                    }
                };
                let next_end_ms = if query.unbounded == Some(true) {
                    if query.end_ms.is_some() || query.end_iso.is_some() {
                        return Err(ConfigError::new(
                            "INPUT_JSON",
                            "unbounded",
                            "持续独享 (unbounded=true) 不应同时传入 end_ms 或 end_iso。",
                        ));
                    }
                    None
                } else if query.end_ms.is_some() || query.end_iso.is_some() {
                    resolve_optional_timestamp_ms(
                        query.end_ms,
                        query.end_iso.as_deref(),
                        "end_ms",
                        "end_iso",
                        local_offset,
                    )?
                } else if query.unbounded == Some(false) && existing.end_ms.is_none() {
                    return Err(ConfigError::new(
                        "CONFIG_INVALID",
                        "end_ms",
                        "取消持续独享时必须提供结束时间。",
                    ));
                } else {
                    existing.end_ms
                };
                if let Some(end_ms) = next_end_ms {
                    if next_start_ms >= end_ms {
                        return Err(ConfigError::new(
                            "CONFIG_INVALID",
                            "end_ms",
                            "独享时段开始时间必须早于结束时间。",
                        ));
                    }
                    if end_ms - next_start_ms < SOLO_WINDOW_MIN_DURATION_MS {
                        return Err(ConfigError::new(
                            "CONFIG_INVALID",
                            "end_ms",
                            "有限独享时段长度须至少为 10 分钟。",
                        ));
                    }
                }
                check_solo_window_overlap(
                    &ledger,
                    &existing.account_id,
                    Some(&existing.id),
                    next_start_ms,
                    next_end_ms,
                )?;
                let next_note = if query.note.is_some() {
                    validate_solo_note(query.note)?
                } else {
                    existing.note
                };
                let target = &mut ledger.solo_windows[existing_idx];
                target.start_ms = next_start_ms;
                target.start_mode = next_start_mode.to_owned();
                target.end_ms = next_end_ms;
                target.note = next_note;
            }
            "close_active" => {
                if query.start_ms.is_some()
                    || query.start_iso.is_some()
                    || query.start_mode.is_some()
                    || query.unbounded.is_some()
                {
                    return Err(ConfigError::new(
                        "INPUT_JSON",
                        "op",
                        "结束持续独享仅接受 account_id（或 id）、可选 end_ms/end_iso 与 note。",
                    ));
                }
                let account_id = query
                    .account_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ConfigError::new("CONFIG_INVALID", "account_id", "缺少目标账号 ID。")
                    })?;
                if !self
                    .effective
                    .usage
                    .accounts
                    .iter()
                    .any(|a| a.id == account_id)
                {
                    return Err(ConfigError::new(
                        "USAGE_ACCOUNT_NOT_FOUND",
                        "account_id",
                        "指定的本地账号档案不存在。",
                    ));
                }
                let close_ms = resolve_optional_timestamp_ms(
                    query.end_ms,
                    query.end_iso.as_deref(),
                    "end_ms",
                    "end_iso",
                    local_offset,
                )?
                .unwrap_or_else(io::now_ms);
                let target_id = query.id.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let candidate = ledger
                    .solo_windows
                    .iter()
                    .enumerate()
                    .filter(|(_, w)| {
                        w.account_id == account_id
                            && target_id.is_none_or(|id| w.id == id)
                            && w.start_ms < close_ms
                            && w.end_ms.is_none_or(|e| close_ms < e)
                    })
                    .max_by_key(|(_, w)| w.start_ms)
                    .or_else(|| {
                        ledger
                            .solo_windows
                            .iter()
                            .enumerate()
                            .filter(|(_, w)| {
                                w.account_id == account_id
                                    && w.end_ms.is_none()
                                    && target_id.is_none_or(|id| w.id == id)
                            })
                            .max_by_key(|(_, w)| w.start_ms)
                    });
                let Some((idx, _)) = candidate else {
                    return Err(ConfigError::new(
                        "USAGE_SOLO_WINDOW_NOT_FOUND",
                        "account_id",
                        "该账号当前没有正在进行的独享时段。",
                    ));
                };
                let start_ms = ledger.solo_windows[idx].start_ms;
                let win_id = ledger.solo_windows[idx].id.clone();
                if close_ms <= start_ms {
                    return Err(ConfigError::new(
                        "CONFIG_INVALID",
                        "end_ms",
                        "结束时间必须晚于独享时段开始时间。",
                    ));
                }
                check_solo_window_overlap(
                    &ledger,
                    account_id,
                    Some(&win_id),
                    start_ms,
                    Some(close_ms),
                )?;
                let next_note = if query.note.is_some() {
                    Some(validate_solo_note(query.note)?)
                } else {
                    None
                };
                ledger.solo_windows[idx].end_ms = Some(close_ms);
                if let Some(note) = next_note {
                    ledger.solo_windows[idx].note = note;
                }
            }
            "remove" => {
                if query.account_id.is_some()
                    || query.start_ms.is_some()
                    || query.start_iso.is_some()
                    || query.start_mode.is_some()
                    || query.end_ms.is_some()
                    || query.end_iso.is_some()
                    || query.unbounded.is_some()
                    || query.note.is_some()
                {
                    return Err(ConfigError::new(
                        "INPUT_JSON",
                        "op",
                        "删除独享时段仅接受 op 与 id 字段。",
                    ));
                }
                let window_id = query
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ConfigError::new("CONFIG_INVALID", "id", "缺少待删除的独享时段 ID。")
                    })?;
                let before_len = ledger.solo_windows.len();
                ledger.solo_windows.retain(|w| w.id != window_id);
                if ledger.solo_windows.len() == before_len {
                    return Err(ConfigError::new(
                        "USAGE_SOLO_WINDOW_NOT_FOUND",
                        "id",
                        "指定的独享时段不存在。",
                    ));
                }
            }
            _ => {
                return Err(ConfigError::new(
                    "CONFIG_INVALID",
                    "op",
                    "操作类型仅支持 add、update、close_active 或 remove。",
                ));
            }
        }

        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        drop(_ledger_lock);
        self.sync_ledger_stats(&mut ledger, false)?;
        Ok(json!(self.build_ledger(&ledger)))
    }

    pub fn save_usage_pricing(
        &mut self,
        usd_cny_rate: Option<f64>,
        overrides: Option<Vec<UsagePriceOverride>>,
    ) -> Result<Value> {
        self.assert_settings(true)?;
        if let Some(rate) = usd_cny_rate
            && (!rate.is_finite() || rate <= 0.0 || rate > 50.0)
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "usd_cny_rate",
                "离线参考汇率须大于 0 且不超过 50。",
            ));
        }
        if let Some(ref items) = overrides {
            for item in items {
                if !crate::config::safe_string(&item.model_pattern)
                    || item.model_pattern.chars().count() > 128
                    || [
                        item.input_per_m,
                        item.cache_write_per_m,
                        item.cache_read_per_m,
                        item.output_per_m,
                    ]
                    .iter()
                    .any(|v| !v.is_finite() || *v < 0.0)
                {
                    return Err(ConfigError::new(
                        "CONFIG_INVALID",
                        "overrides",
                        "价目覆盖项的模型匹配式或单价无效。",
                    ));
                }
            }
        }
        let document = usage_pricing_document(&self.root, usd_cny_rate, overrides.as_deref())?;
        let config_path = self.root.join("config.toml");
        crate::profile::reject_reparse(&self.root, &config_path)?;
        atomic_write(&config_path, document.as_bytes())?;
        self.reload_usage_and_sync_runtime()?;
        Ok(json!(
            self.build_ledger(&self.effective_ledger_file(false)?)
        ))
    }

    pub(crate) fn resolve_cli_exe_path(&self) -> Result<Option<PathBuf>> {
        let configured = owned_path(&self.root, &self.effective.paths.cli)?;
        crate::profile::reject_reparse(&self.root, &configured)?;
        if configured.is_file() {
            return Ok(Some(configured));
        }
        let default_cli = owned_path(&self.root, "runtime/cli/agy.exe")?;
        let legacy_cli = owned_path(&self.root, "cli/agy.exe")?;
        if win32::same_path(&configured, &default_cli)
            && crate::profile::reject_reparse(&self.root, &legacy_cli).is_ok()
            && legacy_cli.is_file()
        {
            Ok(Some(legacy_cli))
        } else {
            Ok(None)
        }
    }

    pub fn get_cli_integration(&self) -> Result<Value> {
        let shim_path = owned_path(&self.root, "ag-cli.exe")?;
        let shim_present =
            crate::profile::reject_reparse(&self.root, &shim_path).is_ok() && shim_path.is_file();
        let configured_cli = owned_path(&self.root, &self.effective.paths.cli)?;
        let resolved_cli = self.resolve_cli_exe_path().ok().flatten();
        let cli_present = resolved_cli.is_some();
        let cli_path = resolved_cli.unwrap_or(configured_cli);
        let portable_enabled = self.effective.portable.enabled;
        let force_file_token_storage = self.effective.portable.force_file_token_storage;
        let portable_home = if portable_enabled {
            self.portable_home_dir().ok().flatten()
        } else {
            None
        };
        let proxy_running = self.recorded_by_pid(Kind::Core).is_some_and(|core| {
            win32::listeners()
                .ok()
                .is_some_and(|rows| owned_listener(&rows, self.effective.proxy.app_port, core.pid))
        });
        let cli_token_file_present = if portable_enabled && force_file_token_storage {
            portable_home
                .as_deref()
                .is_some_and(crate::cli_shim::portable_cli_token_file_present)
        } else {
            false
        };
        let cli_auth_state = if !cli_present {
            "unavailable"
        } else if portable_enabled && force_file_token_storage {
            if cli_token_file_present {
                "signed_in"
            } else {
                "not_signed_in"
            }
        } else {
            let status = self
                .usage_state_dir()
                .ok()
                .and_then(|dir| load_auto_probe_status(&self.root, &dir));
            match status {
                Some(s) if s.last_error_code.as_deref() == Some("QUOTA_CLI_NOT_SIGNED_IN") => {
                    "not_signed_in"
                }
                Some(s) if s.last_success_ms.is_some() => "signed_in",
                _ => "unknown",
            }
        };
        let shim_str = shim_path.to_string_lossy().into_owned();
        let cli_force_auth_code = self.effective.portable.cli_force_auth_code;
        let login_command = if cli_force_auth_code {
            format!("\"{shim_str}\" --ag-no-server login --no-browser")
        } else {
            format!("\"{shim_str}\" --ag-no-server login")
        };
        let pebrel_command = format!("\"{shim_str}\"");
        Ok(json!({
            "shim_path": shim_str,
            "shim_present": shim_present,
            "cli_path": cli_path.to_string_lossy(),
            "cli_present": cli_present,
            "portable_enabled": portable_enabled,
            "portable_home_dir": portable_home.map(|p| p.to_string_lossy().into_owned()),
            "force_file_token_storage": force_file_token_storage,
            "cli_force_auth_code": cli_force_auth_code,
            "app_module_enabled": self.effective.modules.app,
            "proxy_running": proxy_running,
            "cli_auth_state": cli_auth_state,
            "cli_token_file_present": cli_token_file_present,
            "login_command": login_command,
            "pebrel_command": pebrel_command,
        }))
    }

    fn verify_owned_core_and_agy(&self) -> Result<(u32, u64, PathBuf)> {
        let core = self.recorded_by_pid(Kind::Core).ok_or_else(|| {
            ConfigError::new(
                "QUOTA_CLI_CORE_REQUIRED",
                "proxy",
                "CLI 额度探测必须经由已归属的专用主核心，请先启动主核心。",
            )
        })?;
        if !owned_listener(
            &win32::listeners()?,
            self.effective.proxy.app_port,
            core.pid,
        ) {
            return Err(ConfigError::new(
                "QUOTA_CLI_CORE_REQUIRED",
                "proxy.app_port",
                "主核心回环代理端口未就绪，已拒绝执行 CLI 探测。",
            ));
        }
        let agy_exe = self.resolve_cli_exe_path()?.ok_or_else(|| {
            ConfigError::new(
                "QUOTA_CLI_MISSING",
                "paths.cli",
                "未找到项目内置 agy.exe CLI（runtime/cli/agy.exe 或历史路径 cli/agy.exe）。",
            )
        })?;
        Ok((core.pid, core.creation_ticks, agy_exe))
    }

    pub fn probe_usage_quota_cli(&mut self, account_id: &str, force_canary: bool) -> Result<Value> {
        self.assert_settings(true)?;
        if !self.effective.usage.quota_auto_cli {
            return Err(ConfigError::new(
                "QUOTA_CLI_DISABLED",
                "usage.quota_auto_cli",
                "CLI 官方额度探测默认关闭；请先显式开启后再探测。",
            ));
        }
        let Some(target_account) = self
            .effective
            .usage
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .cloned()
        else {
            return Err(ConfigError::new(
                "USAGE_ACCOUNT_NOT_FOUND",
                "account_id",
                "指定的本地账号档案不存在。",
            ));
        };
        if !target_account.auto_match_fingerprint.is_empty() {
            let detected = self.current_fingerprint();
            if detected.as_deref() != Some(target_account.auto_match_fingerprint.as_str()) {
                return Err(ConfigError::new(
                    "QUOTA_CLI_ACCOUNT_MISMATCH",
                    "account_id",
                    "当前登录指纹与目标账号绑定指纹不一致或缺失，已拒绝探测以防串号。",
                ));
            }
        }
        let (core_pid, core_creation_ticks, agy_exe) = self.verify_owned_core_and_agy()?;
        self.probe_quota_cli_exec(
            account_id,
            &agy_exe,
            core_pid,
            core_creation_ticks,
            force_canary,
        )
    }

    fn record_auto_probe_skipped(
        &self,
        state_dir: &Path,
        now_ms: u64,
        interval_min: u64,
        reason: &str,
    ) -> Value {
        let prev = load_auto_probe_status(&self.root, state_dir);
        let next_due_ms = if interval_min >= 1 {
            Some(now_ms.saturating_add(interval_min * 60_000))
        } else {
            None
        };
        let status = UsageAutoProbeStatus {
            last_attempt_ms: now_ms,
            last_success_ms: prev.as_ref().and_then(|s| s.last_success_ms),
            next_due_ms,
            last_result: "skipped".into(),
            last_error_code: Some(reason.to_owned()),
            consecutive_failures: prev.as_ref().map(|s| s.consecutive_failures).unwrap_or(0),
            interval_min,
        };
        let _ = save_auto_probe_status(&self.root, state_dir, &status);
        json!({
            "skipped": true,
            "reason": reason,
            "account_id": Value::Null,
            "probed_at_ms": now_ms,
            "ledger": Value::Null,
        })
    }

    pub fn run_auto_usage_quota_probe(&mut self, force_canary: bool) -> Result<Value> {
        self.assert_settings(true)?;
        let now_ms = io::now_ms();
        let state_dir = self.usage_state_dir()?;
        let interval_min = self.effective.usage.quota_probe_interval_min;

        if !self.effective.modules.usage {
            return Ok(self.record_auto_probe_skipped(
                &state_dir,
                now_ms,
                interval_min,
                "MODULE_DISABLED",
            ));
        }
        if !self.effective.usage.enabled {
            return Ok(self.record_auto_probe_skipped(
                &state_dir,
                now_ms,
                interval_min,
                "USAGE_DISABLED",
            ));
        }
        if !self.effective.usage.quota_auto_cli {
            return Ok(self.record_auto_probe_skipped(
                &state_dir,
                now_ms,
                interval_min,
                "QUOTA_CLI_DISABLED",
            ));
        }
        if interval_min == 0 {
            return Ok(self.record_auto_probe_skipped(
                &state_dir,
                now_ms,
                interval_min,
                "AUTO_PROBE_DISABLED",
            ));
        }
        let (core_pid, core_creation_ticks, agy_exe) = match self.verify_owned_core_and_agy() {
            Ok(triple) => triple,
            Err(err) => {
                return Ok(self.record_auto_probe_skipped(
                    &state_dir,
                    now_ms,
                    interval_min,
                    &err.code,
                ));
            }
        };
        let Some(fp) = self.current_fingerprint() else {
            return Ok(self.record_auto_probe_skipped(
                &state_dir,
                now_ms,
                interval_min,
                "ACCOUNT_FINGERPRINT_UNAVAILABLE",
            ));
        };
        let Some(account_id) = self
            .effective
            .usage
            .accounts
            .iter()
            .find(|a| !a.auto_match_fingerprint.is_empty() && a.auto_match_fingerprint == fp)
            .map(|a| a.id.clone())
        else {
            return Ok(self.record_auto_probe_skipped(
                &state_dir,
                now_ms,
                interval_min,
                "ACCOUNT_FINGERPRINT_UNBOUND",
            ));
        };

        let prev = load_auto_probe_status(&self.root, &state_dir);
        match self.probe_quota_cli_exec(
            &account_id,
            &agy_exe,
            core_pid,
            core_creation_ticks,
            force_canary,
        ) {
            Ok(ledger_val) => {
                let done_ms = io::now_ms();
                let status = UsageAutoProbeStatus {
                    last_attempt_ms: done_ms,
                    last_success_ms: Some(done_ms),
                    next_due_ms: Some(done_ms.saturating_add(interval_min * 60_000)),
                    last_result: "ok".into(),
                    last_error_code: None,
                    consecutive_failures: 0,
                    interval_min,
                };
                let _ = save_auto_probe_status(&self.root, &state_dir, &status);
                let mut refreshed_ledger = ledger_val;
                if let Some(obj) = refreshed_ledger.as_object_mut() {
                    obj.insert("auto_probe_status".into(), json!(status));
                }
                Ok(json!({
                    "skipped": false,
                    "reason": "ok",
                    "account_id": account_id,
                    "probed_at_ms": done_ms,
                    "ledger": refreshed_ledger,
                }))
            }
            Err(err) => {
                let fail_ms = io::now_ms();
                let failures = prev
                    .as_ref()
                    .map(|s| s.consecutive_failures.saturating_add(1))
                    .unwrap_or(1);
                let mult = match failures {
                    0 | 1 => 1_u64,
                    2 => 2_u64,
                    _ => 4_u64,
                };
                let max_backoff = AUTO_PROBE_MAX_BACKOFF_MIN.max(interval_min);
                let backoff_min = interval_min.saturating_mul(mult).min(max_backoff);
                let status = UsageAutoProbeStatus {
                    last_attempt_ms: fail_ms,
                    last_success_ms: prev.as_ref().and_then(|s| s.last_success_ms),
                    next_due_ms: Some(fail_ms.saturating_add(backoff_min * 60_000)),
                    last_result: "error".into(),
                    last_error_code: Some(err.code.clone()),
                    consecutive_failures: failures,
                    interval_min,
                };
                let _ = save_auto_probe_status(&self.root, &state_dir, &status);
                Err(err)
            }
        }
    }

    fn probe_quota_cli_exec(
        &mut self,
        account_id: &str,
        agy_exe: &Path,
        core_pid: u32,
        core_creation_ticks: u64,
        force_canary: bool,
    ) -> Result<Value> {
        let state_dir = self.usage_state_dir()?;
        let app_port = self.effective.proxy.app_port;
        let now_before_canary = io::now_ms();
        // One shared canary cache decision. `force_canary` never reads the cache; otherwise the
        // cache is read once from the verified owned/reparse path, the cheap core/port/TTL gates
        // reject stale entries before any SHA-256 read, and a hit always re-verifies the
        // executable's content hash; `(size, mtime)` is never accepted as identity (ADR-009).
        // The one shared decision: `probe_quota_cli_exec` and the tests call the same
        // `Context::decide_canary_cache` method, which wires the root-guarded cache loader into
        // `evaluate_canary_cache`. `force_canary` never reads the cache; otherwise the cache is
        // read once from the verified owned/reparse path, cheap gates reject stale entries
        // before any SHA-256 read, and a hit re-verifies the executable's content hash.
        let decision = self.decide_canary_cache(CanaryCacheQuery {
            state_dir: &state_dir,
            agy_exe,
            core_pid,
            core_creation_ticks,
            app_port,
            now_ms: now_before_canary,
            force_canary,
        });
        let canary_cached_ok = decision.hit;
        let agy_sha256: Option<String> = decision.agy_sha256;

        let portable_env_owned = if self.effective.portable.enabled {
            self.ensure_portable_dirs()?;
            self.portable_env_vars()?
        } else {
            Vec::new()
        };
        let cli_args = if self.effective.portable.enabled {
            vec![
                "--no-server".to_string(),
                "usage".to_string(),
                "--json".to_string(),
            ]
        } else {
            vec!["usage".to_string(), "--json".to_string()]
        };
        if !canary_cached_ok {
            // Mandatory Canary Blackhole Negative Proxy Test:
            // Bind an ephemeral loopback listener that records hits and closes immediately without
            // forwarding, proving the CLI actually routes through our loopback proxy env vars and
            // fails closed rather than bypassing to direct internet.
            let canary_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| {
                ConfigError::new(
                    "QUOTA_CLI_PROXY_UNVERIFIED",
                    "usage.quota_auto_cli",
                    "无法创建回环断代理负测哨兵监听；已拒绝执行 CLI 探测。",
                )
            })?;
            let canary_port = canary_listener
                .local_addr()
                .map_err(|_| {
                    ConfigError::new(
                        "QUOTA_CLI_PROXY_UNVERIFIED",
                        "usage.quota_auto_cli",
                        "无法读取回环哨兵端口；已拒绝执行 CLI 探测。",
                    )
                })?
                .port();
            canary_listener.set_nonblocking(true).map_err(|_| {
                ConfigError::new(
                    "QUOTA_CLI_PROXY_UNVERIFIED",
                    "usage.quota_auto_cli",
                    "无法配置回环哨兵监听；已拒绝执行 CLI 探测。",
                )
            })?;

            let canary_hit = Arc::new(AtomicBool::new(false));
            let canary_stop = Arc::new(AtomicBool::new(false));
            let hit_flag = canary_hit.clone();
            let stop_flag = canary_stop.clone();
            let canary_thread = thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(CANARY_TIMEOUT_SECS + 2);
                while !stop_flag.load(Ordering::Acquire) && Instant::now() < deadline {
                    match canary_listener.accept() {
                        Ok((stream, _)) => {
                            hit_flag.store(true, Ordering::Release);
                            drop(stream);
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
                // Drain any connection queued right before the child exited.
                while let Ok((stream, _)) = canary_listener.accept() {
                    hit_flag.store(true, Ordering::Release);
                    drop(stream);
                }
            });

            let canary_proxy = format!("socks5://127.0.0.1:{canary_port}");
            let mut canary_env = vec![
                ("HTTP_PROXY", canary_proxy.as_str()),
                ("HTTPS_PROXY", canary_proxy.as_str()),
                ("ALL_PROXY", canary_proxy.as_str()),
                ("http_proxy", canary_proxy.as_str()),
                ("https_proxy", canary_proxy.as_str()),
                ("all_proxy", canary_proxy.as_str()),
                ("NO_PROXY", ""),
                ("no_proxy", ""),
                ("AGY_CLI_DISABLE_AUTO_UPDATE", "true"),
                ("CI", "true"),
            ];
            for (k, v) in &portable_env_owned {
                canary_env.push((k.as_str(), v.as_str()));
            }
            let neg_result = win32::run_captured(
                agy_exe,
                &cli_args,
                &self.root,
                &canary_env,
                Duration::from_secs(CANARY_TIMEOUT_SECS),
                QUOTA_CLI_MAX_STDOUT,
                QUOTA_CLI_MAX_STDERR,
            );
            canary_stop.store(true, Ordering::Release);
            let _ = canary_thread.join();

            let hit = canary_hit.load(Ordering::Acquire);
            if !hit
                && let Ok(ref output) = neg_result
                && output.exit_code != Some(0)
                && is_cli_not_signed_in_output(&output.stdout, &output.stderr)
            {
                self.remove_canary_cache(&state_dir);
                return Err(ConfigError::new(
                    "QUOTA_CLI_NOT_SIGNED_IN",
                    "usage.quota_auto_cli",
                    "便携模式下命令行工具 (agy) 尚未登录；桌面端与命令行凭据相互独立，请使用受控代理完成一次 CLI 授权登录。",
                ));
            }
            let neg_failed_closed = match &neg_result {
                Ok(output) => output.exit_code != Some(0),
                Err(err) if err.code == "PROCESS_TIMEOUT" => true,
                Err(_) => false,
            };
            if !hit || !neg_failed_closed {
                self.remove_canary_cache(&state_dir);
                return Err(ConfigError::new(
                    "QUOTA_CLI_PROXY_UNVERIFIED",
                    "usage.quota_auto_cli",
                    "未能证明 CLI 严格经受控回环代理且失败关闭；已拒绝直连风险。",
                ));
            }
            // The canary result is cached solely under the verified SHA-256 content identity.
            let verified_sha256 = match agy_sha256 {
                Some(h) => h,
                None => crate::hash_file(agy_exe)?,
            };
            self.save_canary_cache(
                &state_dir,
                &QuotaCanaryCache {
                    agy_sha256: verified_sha256,
                    core_pid,
                    core_creation_ticks,
                    app_port,
                    verified_at_ms: io::now_ms(),
                },
            );
        }

        // Negative test (or valid session cache) proved strict proxy adherence and fail-closed
        // behavior; now run through the verified main core loopback SOCKS5 port.
        let real_proxy = format!("socks5://127.0.0.1:{app_port}");
        let mut real_env = vec![
            ("HTTP_PROXY", real_proxy.as_str()),
            ("HTTPS_PROXY", real_proxy.as_str()),
            ("ALL_PROXY", real_proxy.as_str()),
            ("http_proxy", real_proxy.as_str()),
            ("https_proxy", real_proxy.as_str()),
            ("all_proxy", real_proxy.as_str()),
            ("NO_PROXY", ""),
            ("no_proxy", ""),
            ("AGY_CLI_DISABLE_AUTO_UPDATE", "true"),
            ("CI", "true"),
        ];
        for (k, v) in &portable_env_owned {
            real_env.push((k.as_str(), v.as_str()));
        }
        let output = win32::run_captured(
            agy_exe,
            &cli_args,
            &self.root,
            &real_env,
            Duration::from_secs(QUOTA_CLI_TIMEOUT_SECS),
            QUOTA_CLI_MAX_STDOUT,
            QUOTA_CLI_MAX_STDERR,
        )?;
        if output.exit_code != Some(0) {
            if is_cli_not_signed_in_output(&output.stdout, &output.stderr) {
                return Err(ConfigError::new(
                    "QUOTA_CLI_NOT_SIGNED_IN",
                    "usage.quota_auto_cli",
                    "便携模式下命令行工具 (agy) 尚未登录；桌面端与命令行凭据相互独立，请使用受控代理完成一次 CLI 授权登录。",
                ));
            }
            return Err(ConfigError::new(
                "QUOTA_CLI_FAILED",
                "usage.quota_auto_cli",
                "受控 CLI 额度探测未返回成功状态。",
            ));
        }
        if output.stdout_truncated {
            return Err(ConfigError::new(
                "QUOTA_CLI_FAILED",
                "usage.quota_auto_cli",
                "受控 CLI 额度探测未返回成功状态。",
            ));
        }
        let first_readings = parse_agy_usage_json(&output.stdout)?;
        let ledger_path = self.usage_ledger_path()?;
        let mut _ledger_lock =
            acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
        let mut ledger = load_ledger_file(&self.root, &ledger_path)?;
        let readings = if has_suspected_bounce(&first_readings, account_id, &ledger.quota_snapshots)
        {
            let existing_snapshots = ledger
                .quota_snapshots
                .iter()
                .filter(|s| s.account_id == account_id)
                .cloned()
                .collect::<Vec<_>>();
            drop(_ledger_lock);
            let (debounced, _extra_reads) = probe_with_bounce_debounce(
                first_readings,
                account_id,
                &existing_snapshots,
                2,
                |_| {
                    thread::sleep(Duration::from_secs(2));
                    let extra_out = win32::run_captured(
                        agy_exe,
                        &cli_args,
                        &self.root,
                        &real_env,
                        Duration::from_secs(QUOTA_CLI_TIMEOUT_SECS),
                        QUOTA_CLI_MAX_STDOUT,
                        QUOTA_CLI_MAX_STDERR,
                    )
                    .ok()?;
                    if extra_out.exit_code != Some(0) || extra_out.stdout_truncated {
                        return None;
                    }
                    parse_agy_usage_json(&extra_out.stdout).ok()
                },
            );
            _ledger_lock =
                acquire_usage_ledger_lock(&self.root, &state_dir, LEDGER_LOCK_TIMEOUT_MS)?;
            ledger = load_ledger_file(&self.root, &ledger_path)?;
            debounced
        } else {
            first_readings
        };
        self.refresh_ledger_stats_before_snapshot(&mut ledger)?;
        let now = io::now_ms();
        let baseline = ledger
            .account_stats_cache
            .get(account_id)
            .map(SnapshotBaseline::from_account_stats)
            .unwrap_or_default();
        for reading in readings {
            let snap_id = next_snapshot_id(now);
            append_cli_quota_snapshot_with_folding(
                &mut ledger,
                UsageQuotaSnapshot {
                    id: snap_id,
                    account_id: account_id.to_owned(),
                    bucket: reading.bucket,
                    window: reading.window,
                    remaining_pct: reading.remaining_pct,
                    reset_time_iso: reading.reset_time_iso,
                    recorded_at_ms: now,
                    source: "cli".into(),
                    last_seen_at_ms: Some(now),
                },
                baseline.clone(),
            );
        }
        save_ledger_file(&self.root, &ledger_path, &mut ledger)?;
        drop(_ledger_lock);
        Ok(json!(self.build_ledger(&ledger)))
    }
}

/// Test wrapper around the production canary cache decision. It only locates and loads the
/// synthetic cache file (no gate or comparison logic of its own) and otherwise runs the exact
/// `evaluate_canary_cache` that `probe_quota_cli_exec` calls, including the `force_canary`
/// short-circuit.
#[cfg(test)]
pub(super) fn canary_cache_hit_for_test(
    state_dir: &Path,
    agy_exe: &Path,
    core_pid: u32,
    core_creation_ticks: u64,
    app_port: u16,
    now_ms: u64,
) -> bool {
    canary_cache_decision_for_test(
        state_dir,
        agy_exe,
        core_pid,
        core_creation_ticks,
        app_port,
        now_ms,
        false,
    )
    .hit
}

/// Same as `canary_cache_hit_for_test` but exposes the reusable hash and the `force_canary`
/// path, so tests can observe everything the shared evaluator decided.
#[cfg(test)]
pub(super) fn canary_cache_decision_for_test(
    state_dir: &Path,
    agy_exe: &Path,
    core_pid: u32,
    core_creation_ticks: u64,
    app_port: u16,
    now_ms: u64,
    force_canary: bool,
) -> CanaryCacheDecision {
    evaluate_canary_cache(
        Context::load_canary_cache_at,
        CanaryCacheQuery {
            state_dir,
            agy_exe,
            core_pid,
            core_creation_ticks,
            app_port,
            now_ms,
            force_canary,
        },
    )
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
