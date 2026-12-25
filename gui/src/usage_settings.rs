use crate::{
    model::{
        UnclaimedFingerprint, UsageAccount, UsageAccountSummary, UsageAutoProbeStatus,
        UsageCalibrationEstimate, UsageFamilyShare, UsageLedger, UsagePriceOverride,
        UsageQuotaSnapshot, fingerprint_short_display, fmt_account_display, fmt_opt_pct,
        fmt_tokens_compact, precision_badge_text,
    },
    panel::{ControlPanelView, PanelBtnStyle},
    settings_state::to_project_relative,
    state::SemanticTone,
    theme::PanelPalette,
    usage_state::{
        AttributionRangeMode, UsageAccountModal, UsageBatchAssignModal, UsageBindConflictModal,
        UsageClaimFingerprintModal, UsageResetLedgerModal, UsageSoloWindowModal,
    },
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    assets::IconName as LucideIcon,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};
use serde_json::{Value, json};

const EPOCH_SENTINEL_MS: i64 = 86_400_000;

pub const CAPSULE_SLOT_OPTIONS: [(&str, &str); 6] = [
    ("ctx_pct", "上下文占比"),
    ("cache_pct", "缓存命中率"),
    ("tps", "生成吞吐速率"),
    ("ttft", "首字响应延迟"),
    ("account", "当前账号标签"),
    ("family_share", "家庭池份额预警"),
];

pub struct UsageInputs {
    pub session_search: Entity<InputState>,
    pub annotation_tag_input: Entity<InputState>,
    pub annotation_note_input: Entity<InputState>,
    pub batch_from_date_input: Entity<InputState>,
    pub batch_to_date_input: Entity<InputState>,
    pub solo_window_start: Entity<InputState>,
    pub solo_window_end: Entity<InputState>,
    pub solo_window_note: Entity<InputState>,
    pub account_id: Entity<InputState>,
    pub account_label: Entity<InputState>,
    pub account_share_pct: Entity<InputState>,
    pub account_weekly_pool_usd: Entity<InputState>,
    pub account_tier: String, // "pro" | "ultra" | "custom"
    pub account_family_pool: bool,
    pub account_auto_match_fp: String,
    pub usd_cny_rate: Entity<InputState>,
    pub compact_warn_pct: Entity<InputState>,
    pub ttl_warn_sec: Entity<InputState>,
    pub ttl_override_sec: Entity<InputState>,
    pub quota_probe_interval_min: Entity<InputState>,
    pub adjust_start_step: Entity<InputState>,
    pub adjust_end_step: Entity<InputState>,
    pub price_pattern: Entity<InputState>,
    pub price_input: Entity<InputState>,
    pub price_cache_write: Entity<InputState>,
    pub price_cache_read: Entity<InputState>,
    pub price_output: Entity<InputState>,
    synced_stamp: Option<(u64, u8, u64, u64, u64)>,
}

impl UsageInputs {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<ControlPanelView>,
    ) -> (Self, Vec<Subscription>) {
        let session_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索项目、对话名、UUID…"));
        let annotation_tag_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入自定义标签（最多 32 字符），点击添加")
        });
        let annotation_note_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("短备注（最多 500 字符，不随脱敏导出泄露）")
        });
        let batch_from_date_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("起始日期 YYYY-MM-DD（可选）"));
        let batch_to_date_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("结束日期 YYYY-MM-DD（可选）"));
        let solo_window_start = cx.new(|cx| {
            InputState::new(window, cx).placeholder("YYYY-MM-DD HH:MM（UTC+8）或 ISO-8601")
        });
        let solo_window_end = cx.new(|cx| {
            InputState::new(window, cx).placeholder("YYYY-MM-DD HH:MM（UTC+8）或 ISO-8601")
        });
        let solo_window_note = cx.new(|cx| {
            InputState::new(window, cx).placeholder("备注（可选，最多 120 字，如：凌晨独享）")
        });
        let account_id = cx.new(|cx| {
            InputState::new(window, cx).placeholder("1–64 位 ASCII（如 ultra-family / pro-solo）")
        });
        let account_label = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如：Ultra 20x 三人家庭组 / Pro 独享")
        });
        let account_share_pct = cx.new(|cx| {
            let mut state =
                InputState::new(window, cx).placeholder("0.0–100.0（三人家庭组推荐 33.3）");
            state.set_value("100.0", window, cx);
            state
        });
        let account_weekly_pool_usd = cx.new(|cx| {
            InputState::new(window, cx).placeholder("留空使用默认参考值（Ultra $2400 / Pro $400）")
        });
        let usd_cny_rate = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("7.20 (0 < 汇率 <= 50)");
            state.set_value("7.20", window, cx);
            state
        });
        let compact_warn_pct = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("75 (1–100)");
            state.set_value("75", window, cx);
            state
        });
        let ttl_warn_sec = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("300 (30–3600)");
            state.set_value("300", window, cx);
            state
        });
        let ttl_override_sec = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("0 (自动拟合) 或 60–3600");
            state.set_value("0", window, cx);
            state
        });
        let quota_probe_interval_min = cx.new(|cx| {
            let mut state =
                InputState::new(window, cx).placeholder("0 (关闭) 或 1–60 分钟，默认 5");
            state.set_value("5", window, cx);
            state
        });
        let adjust_start_step =
            cx.new(|cx| InputState::new(window, cx).placeholder("起始步号（如 1）"));
        let adjust_end_step =
            cx.new(|cx| InputState::new(window, cx).placeholder("结束步号（如 120）"));
        let price_pattern =
            cx.new(|cx| InputState::new(window, cx).placeholder("模型匹配式（如 gemini-2.5-pro）"));
        let price_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入 $/M"));
        let price_cache_write = cx.new(|cx| InputState::new(window, cx).placeholder("缓存写 $/M"));
        let price_cache_read = cx.new(|cx| InputState::new(window, cx).placeholder("缓存读 $/M"));
        let price_output = cx.new(|cx| InputState::new(window, cx).placeholder("输出 $/M"));

        let mut subscriptions = Vec::with_capacity(22);
        subscriptions.push(cx.subscribe_in(
            &session_search,
            window,
            |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.usage.filters.search = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));

        for entity in [
            &annotation_tag_input,
            &annotation_note_input,
            &batch_from_date_input,
            &batch_to_date_input,
            &solo_window_start,
            &solo_window_end,
            &solo_window_note,
            &account_id,
            &account_label,
            &account_share_pct,
            &account_weekly_pool_usd,
            &usd_cny_rate,
            &compact_warn_pct,
            &ttl_warn_sec,
            &ttl_override_sec,
            &quota_probe_interval_min,
            &adjust_start_step,
            &adjust_end_step,
            &price_pattern,
            &price_input,
            &price_cache_write,
            &price_cache_read,
            &price_output,
        ] {
            subscriptions.push(cx.subscribe_in(
                entity,
                window,
                |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        if let Some(m) = this.usage.solo_window_modal.as_mut() {
                            m.error = None;
                        }
                        if let Some(m) = this.usage.account_modal.as_mut() {
                            m.error = None;
                        }
                        if let Some(m) = this.usage.batch_assign_modal.as_mut() {
                            m.error = None;
                        }
                        if let Some(m) = this.usage.adjust_attribution_modal.as_mut() {
                            m.error = None;
                        }
                        if let Some(m) = this.usage.reset_ledger_modal.as_mut() {
                            m.error = None;
                        }
                        cx.notify();
                    }
                },
            ));
        }

        (
            Self {
                session_search,
                annotation_tag_input,
                annotation_note_input,
                batch_from_date_input,
                batch_to_date_input,
                solo_window_start,
                solo_window_end,
                solo_window_note,
                account_id,
                account_label,
                account_share_pct,
                account_weekly_pool_usd,
                account_tier: "pro".to_string(),
                account_family_pool: false,
                account_auto_match_fp: String::new(),
                usd_cny_rate,
                compact_warn_pct,
                ttl_warn_sec,
                ttl_override_sec,
                quota_probe_interval_min,
                adjust_start_step,
                adjust_end_step,
                price_pattern,
                price_input,
                price_cache_write,
                price_cache_read,
                price_output,
                synced_stamp: None,
            },
            subscriptions,
        )
    }
}

// ============================================================================
// Pure Validation & Family-Share Warning Helpers (Unit-Tested in usage_tests.rs)
// ============================================================================

pub fn parse_yyyy_mm_dd_utc_ms(raw: &str, end_of_day: bool) -> Result<Option<i64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut parts = trimmed.split('-');
    let (Some(y_str), Some(m_str), Some(d_str), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("日期格式无效，请使用 YYYY-MM-DD（例如 2026-12-20）或留空。".into());
    };
    if y_str.len() != 4
        || m_str.len() != 2
        || d_str.len() != 2
        || !y_str.bytes().all(|b| b.is_ascii_digit())
        || !m_str.bytes().all(|b| b.is_ascii_digit())
        || !d_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("日期格式无效，请使用 YYYY-MM-DD（例如 2026-12-20）或留空。".into());
    }
    let year: i64 = y_str
        .parse()
        .map_err(|_| "日期年份无效，请使用 YYYY-MM-DD（1970–9999）。".to_string())?;
    let month: i64 = m_str
        .parse()
        .map_err(|_| "日期月份无效，请使用 01–12。".to_string())?;
    let day: i64 = d_str
        .parse()
        .map_err(|_| "日期日份无效，请检查当月有效天数。".to_string())?;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
        return Err("日期超出支持范围（1970-01-01 至 9999-12-31）。".into());
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][month as usize - 1];
    if !(1..=days_in_month).contains(&day) {
        return Err("日期无效（当月无此日期或非闰年 2 月 29 日），请核对后重试。".into());
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let days =
        era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + day - 1 - 719_468;
    let day_start_ms = days * 86_400_000;
    let ms = if end_of_day {
        day_start_ms + 86_399_999
    } else {
        day_start_ms
    };
    Ok(Some(ms))
}

pub fn validate_auto_match_fingerprint(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.contains('@') {
        return Err(
            "严禁将邮箱或登录凭据写入自动匹配指纹；仅允许 16 位小写十六进制哈希前缀。".into(),
        );
    }
    if trimmed.len() != 16
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("自动匹配指纹须为 16 位小写十六进制字符（0-9、a-f）或留空。".into());
    }
    Ok(trimmed.to_string())
}

const SOLO_WINDOW_MIN_DURATION_MS: u64 = 10 * 60_000;

fn current_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn civil_from_days_ymd(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

pub fn format_datetime_full_with_offset(ts_ms: u64, offset_min: i32) -> String {
    if ts_ms == 0 {
        return "—".to_string();
    }
    let offset_ms = i64::from(offset_min) * 60_000;
    let shifted_secs = (ts_ms as i64).saturating_add(offset_ms).div_euclid(1000);
    let days = shifted_secs.div_euclid(86_400);
    let rem = shifted_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days_ymd(days);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

pub fn format_datetime_compact_with_offset(ts_ms: u64, offset_min: i32) -> String {
    if ts_ms == 0 {
        return "—".to_string();
    }
    let offset_ms = i64::from(offset_min) * 60_000;
    let shifted_secs = (ts_ms as i64).saturating_add(offset_ms).div_euclid(1000);
    let days = shifted_secs.div_euclid(86_400);
    let rem = shifted_secs.rem_euclid(86_400);
    let (_, m, d) = civil_from_days_ymd(days);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    format!("{m:02}-{d:02} {hh:02}:{mm:02}")
}

pub fn format_local_datetime_full(ts_ms: u64) -> String {
    format_datetime_full_with_offset(ts_ms, ag_settings::local_timezone_offset_minutes())
}

pub fn format_local_datetime_compact(ts_ms: u64) -> String {
    format_datetime_compact_with_offset(ts_ms, ag_settings::local_timezone_offset_minutes())
}

pub fn format_utc8_datetime_full(ts_ms: u64) -> String {
    format_datetime_full_with_offset(ts_ms, 480)
}

pub fn format_utc8_datetime_compact(ts_ms: u64) -> String {
    format_datetime_compact_with_offset(ts_ms, 480)
}

pub fn parse_solo_window_datetime_ms(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请输入起止时间（例如 2026-12-21 01:00 或 ISO-8601）。".into());
    }
    let utc_ms = ag_settings::parse_flexible_datetime_ms(
        trimmed,
        ag_settings::local_timezone_offset_minutes(),
    )
    .ok_or_else(|| {
        "时间格式无效，请使用 YYYY-MM-DD HH:MM、YYYY/MM/DD HH:MM 或 ISO-8601（支持时区偏移）。"
            .to_string()
    })?;
    if utc_ms <= EPOCH_SENTINEL_MS as u64 {
        return Err("时间早于有效纪元，请重新输入。".into());
    }
    Ok(utc_ms)
}

fn note_looks_sensitive(note: &str) -> bool {
    let lower = note.to_ascii_lowercase();
    note.contains('@')
        || lower.contains("bearer ")
        || lower.contains("sk-")
        || lower.contains("cookie:")
}

pub fn validate_solo_window_note(note_raw: &str) -> Result<String, String> {
    let note = note_raw.trim().to_string();
    if note.chars().count() > 120
        || note.chars().any(char::is_control)
        || note_looks_sensitive(&note)
    {
        return Err("备注须不超过 120 字符，且不得包含控制字符、邮箱或凭据片段。".into());
    }
    Ok(note)
}

pub fn validate_solo_window_form(
    start_raw: &str,
    end_raw: &str,
    note_raw: &str,
) -> Result<(u64, u64, String), String> {
    let start_ms = parse_solo_window_datetime_ms(start_raw)?;
    let end_ms = parse_solo_window_datetime_ms(end_raw)?;
    if start_ms >= end_ms {
        return Err("独享时段开始时间必须早于结束时间。".into());
    }
    let duration_ms = end_ms - start_ms;
    if duration_ms < SOLO_WINDOW_MIN_DURATION_MS {
        return Err("独享时段长度须至少 10 分钟。".into());
    }
    let note = validate_solo_window_note(note_raw)?;
    Ok((start_ms, end_ms, note))
}

pub fn validate_solo_window_submission(
    start_mode: &str,
    start_raw: &str,
    unbounded: bool,
    end_raw: &str,
    note_raw: &str,
) -> Result<(Option<u64>, Option<u64>, String), String> {
    let start_ms = if start_mode == "fingerprint_zero" {
        None
    } else {
        Some(parse_solo_window_datetime_ms(start_raw)?)
    };
    let end_ms = if unbounded {
        None
    } else {
        Some(parse_solo_window_datetime_ms(end_raw)?)
    };
    if let (Some(s), Some(e)) = (start_ms, end_ms) {
        if s >= e {
            return Err("独享时段开始时间必须早于结束时间。".into());
        }
        if e - s < SOLO_WINDOW_MIN_DURATION_MS {
            return Err("独享时段长度须至少 10 分钟。".into());
        }
    }
    let note = validate_solo_window_note(note_raw)?;
    Ok((start_ms, end_ms, note))
}

pub fn parse_manual_weekly_pool_usd(raw: &str) -> Result<Option<f64>, String> {
    let trimmed = raw.trim().trim_start_matches('$').trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val: f64 = trimmed
        .parse()
        .map_err(|_| "周额度等价 API 参考值须为大于 0 的数字（USD）。".to_string())?;
    if !val.is_finite() || val <= 0.0 || val > 1_000_000.0 {
        return Err("周额度等价 API 参考值须在 0 < x ≤ 1,000,000 USD 之间。".into());
    }
    Ok(Some((val * 100.0).round() / 100.0))
}

pub fn default_weekly_pool_usd_for_tier(tier: &str) -> f64 {
    match tier.trim().to_ascii_lowercase().as_str() {
        "ultra" => 2400.0,
        "pro" => 400.0,
        _ => 200.0,
    }
}

pub fn format_solo_window_range(sw: &crate::model::UsageSoloWindow) -> String {
    let end = match sw.end_ms {
        Some(em) => format_local_datetime_compact(em),
        None => "持续独享中".to_string(),
    };
    let prefix = if sw.start_mode == "fingerprint_zero" {
        "[指纹零点] "
    } else {
        ""
    };
    format!(
        "{prefix}{} – {end}",
        format_local_datetime_full(sw.start_ms)
    )
}

/// Formats the solo-window save/edit confirmation range using the same local-timezone offset
/// that [`format_solo_window_range`] uses for display, so a window just shown or edited in the
/// modal is confirmed in the same timezone. `start_mode == "fingerprint_zero"` yields a
/// `指纹零点` prefix and no start timestamp; `end_ms == None` means the window is still open.
pub fn format_solo_window_confirm_range_with_offset(
    start_mode: &str,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    offset_min: i32,
) -> String {
    let prefix = if start_mode == "fingerprint_zero" {
        "指纹零点"
    } else {
        ""
    };
    let start = start_ms
        .filter(|_| start_mode != "fingerprint_zero")
        .map(|sm| format_datetime_compact_with_offset(sm, offset_min));
    let end = end_ms.map(|em| format_datetime_compact_with_offset(em, offset_min));
    match (start, end) {
        (Some(s), Some(e)) => format!("{s} – {e}"),
        (Some(s), None) => format!("{s} – 持续独享中"),
        (None, Some(e)) => format!("{prefix} – {e}"),
        (None, None) => format!("{prefix} – 持续独享中"),
    }
}

pub fn compute_solo_window_preset_with_offset(
    preset: &str,
    now_ms: u64,
    offset_min: i32,
) -> (String, String, &'static str) {
    let offset_ms = i64::from(offset_min) * 60_000;
    let shifted_secs = (now_ms as i64).saturating_add(offset_ms).div_euclid(1000);
    let today_days = shifted_secs.div_euclid(86_400);
    match preset {
        "yesterday_dawn" => {
            let (y, m, d) = civil_from_days_ymd(today_days - 1);
            (
                format!("{y:04}-{m:02}-{d:02} 01:00"),
                format!("{y:04}-{m:02}-{d:02} 06:00"),
                "昨日凌晨独享",
            )
        }
        "last_2h" => {
            let end_ms = (now_ms / 60_000) * 60_000;
            let start_ms = end_ms.saturating_sub(2 * 3_600_000);
            (
                format_datetime_full_with_offset(start_ms, offset_min),
                format_datetime_full_with_offset(end_ms, offset_min),
                "近 2 小时独享",
            )
        }
        "last_4h" => {
            let end_ms = (now_ms / 60_000) * 60_000;
            let start_ms = end_ms.saturating_sub(4 * 3_600_000);
            (
                format_datetime_full_with_offset(start_ms, offset_min),
                format_datetime_full_with_offset(end_ms, offset_min),
                "近 4 小时独享",
            )
        }
        _ => {
            let (y, m, d) = civil_from_days_ymd(today_days);
            (
                format!("{y:04}-{m:02}-{d:02} 01:00"),
                format!("{y:04}-{m:02}-{d:02} 06:00"),
                "凌晨独享",
            )
        }
    }
}

pub fn compute_solo_window_preset(preset: &str, now_ms: u64) -> (String, String, &'static str) {
    compute_solo_window_preset_with_offset(
        preset,
        now_ms,
        ag_settings::local_timezone_offset_minutes(),
    )
}

pub fn format_auto_probe_status_summary(
    status: Option<&UsageAutoProbeStatus>,
    quota_auto_cli: bool,
    configured_interval_min: u64,
    now_ms: u64,
) -> (SemanticTone, String) {
    let eff_interval = status
        .map(|s| s.interval_min)
        .filter(|&v| v > 0)
        .unwrap_or(configured_interval_min);
    if !quota_auto_cli || configured_interval_min == 0 {
        let last_ok = status
            .and_then(|s| s.last_success_ms)
            .filter(|&t| t > 0)
            .map(format_utc8_datetime_compact);
        return match last_ok {
            Some(t) => (
                SemanticTone::Neutral,
                format!("后台定时探测已关闭 · 上次成功 {t}（仍可点击「立即探测」）"),
            ),
            None => (
                SemanticTone::Neutral,
                "后台定时探测已关闭（在下方折叠区开启周期，或手动点击「立即探测」）".to_string(),
            ),
        };
    }

    let Some(st) = status else {
        return (
            SemanticTone::Info,
            format!("后台定时探测：每 {eff_interval}m（关面板持续运行）· 等待首次官方探测"),
        );
    };

    let last_ok_text = st
        .last_success_ms
        .filter(|&t| t > 0)
        .map(format_utc8_datetime_compact)
        .unwrap_or_else(|| "—".to_string());
    let next_text = st
        .next_due_ms
        .filter(|&t| t > 0)
        .map(|due| {
            if due <= now_ms {
                "即将触发".to_string()
            } else {
                let secs = (due - now_ms) / 1000;
                if secs >= 60 {
                    format!("{}m{}s 后", secs / 60, secs % 60)
                } else {
                    format!("{secs}s 后")
                }
            }
        })
        .unwrap_or_else(|| "—".to_string());

    if st.consecutive_failures > 0
        || st
            .last_error_code
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty())
    {
        let code = st
            .last_error_code
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or(st.last_result.as_str());
        (
            SemanticTone::Warning,
            format!(
                "定时 {eff_interval}m · 异常 {code}（连败 {} 次）· 上次成功 {last_ok_text} · 下次 {next_text} · 关面板持续运行",
                st.consecutive_failures
            ),
        )
    } else {
        (
            SemanticTone::Success,
            format!(
                "定时 {eff_interval}m · 上次成功 {last_ok_text} · 下次 {next_text} · 关面板持续运行"
            ),
        )
    }
}

pub fn validate_quota_probe_interval_min(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("后台定时官方探测周期须为 0（关闭）或 1–60 分钟之间的整数。".into());
    }
    let val: u64 = trimmed
        .parse()
        .map_err(|_| "后台定时官方探测周期须为 0（关闭）或 1–60 分钟之间的整数。".to_string())?;
    if val > 60 {
        return Err("后台定时官方探测周期须在 0–60 分钟之间（0 为关闭）。".into());
    }
    Ok(val)
}

pub fn validate_usage_account_form(
    id_raw: &str,
    label_raw: &str,
    tier_raw: &str,
    is_family_pool: bool,
    share_pct_raw: &str,
) -> Result<UsageAccount, String> {
    let id = id_raw.trim();
    if id.is_empty() {
        return Err("请输入本地账号标识 ID（1–64 位 ASCII 字母、数字、-、_）。".into());
    }
    if id.eq_ignore_ascii_case("unattributed") {
        return Err("账号 ID 不能使用保留标识 unattributed。".into());
    }
    if id.contains('@') {
        return Err(
            "严禁使用邮箱或凭据作为本地账号 ID；仅限 1–64 位 ASCII 字母、数字、-、_。".into(),
        );
    }
    if !ag_settings::id_valid(id) {
        return Err(
            "账号 ID 仅支持 1–64 位 ASCII 字母、数字、-、_，且不可为 Windows 保留设备名。".into(),
        );
    }

    let label = label_raw.trim();
    if label.is_empty() {
        return Err("请输入账号显示标签（如 Pro 独享 / Ultra 三人家庭组）。".into());
    }
    if label.chars().count() > 64 || label.chars().any(|c| c.is_control() || c == '"') {
        return Err("账号显示标签需在 64 字符以内，且不可包含双引号或控制字符。".into());
    }

    let tier = tier_raw.trim().to_ascii_lowercase();
    if !matches!(tier.as_str(), "pro" | "ultra" | "custom") {
        return Err("套餐档位仅支持 pro、ultra 或 custom。".into());
    }

    let share_trimmed = share_pct_raw.trim().trim_end_matches('%').trim();
    let share_budget_pct = if share_trimmed.is_empty() {
        if is_family_pool {
            return Err("家庭共享池账号须填写个人份额预算上限（三人家庭组推荐 33.3）。".into());
        }
        100.0
    } else {
        let val: f64 = share_trimmed
            .parse()
            .map_err(|_| "个人份额预算百分比须为 0.0–100.0 之间的数字。".to_string())?;
        if !val.is_finite() || !(0.0..=100.0).contains(&val) {
            return Err("个人份额预算百分比须在 0.0–100.0 之间。".into());
        }
        (val * 100.0).round() / 100.0
    };

    Ok(UsageAccount {
        id: id.to_string(),
        label: label.to_string(),
        tier,
        is_family_pool,
        share_budget_pct,
        manual_weekly_pool_usd: None,
        auto_match_fingerprint: String::new(),
    })
}

pub fn family_share_tone(share_budget_pct: f64, share: Option<&UsageFamilyShare>) -> SemanticTone {
    let Some(s) = share else {
        return SemanticTone::Neutral;
    };
    let budget = if s.budget_pct.is_finite() && s.budget_pct > 0.0 {
        s.budget_pct
    } else {
        share_budget_pct
    };
    if s.level.eq_ignore_ascii_case("over")
        || (budget > 0.0 && s.my_est_pct > budget)
        || (budget <= 0.0 && s.my_est_pct > 0.0)
    {
        SemanticTone::Danger
    } else if s.level.eq_ignore_ascii_case("warn") || (budget > 0.0 && s.my_est_pct >= budget * 0.8)
    {
        SemanticTone::Warning
    } else {
        SemanticTone::Success
    }
}

pub fn validate_capsule_thresholds(compact_raw: &str, ttl_raw: &str) -> Result<(u8, u64), String> {
    let compact_trimmed = compact_raw.trim().trim_end_matches('%').trim();
    let compact: u8 = compact_trimmed
        .parse()
        .map_err(|_| "上下文压缩预警比例须为 1–100 的整数。".to_string())?;
    if !(1..=100).contains(&compact) {
        return Err("上下文压缩预警比例须在 1–100 之间。".into());
    }

    let ttl_trimmed = ttl_raw.trim();
    let ttl: u64 = ttl_trimmed
        .parse()
        .map_err(|_| "缓存 TTL 预警秒数须为 30–3600 的整数。".to_string())?;
    if !(30..=3600).contains(&ttl) {
        return Err("缓存 TTL 预警秒数须在 30–3600 之间。".into());
    }

    Ok((compact, ttl))
}

/// Validates `usage.ttl_override_sec`: strictly `0` (auto-fit) or `60..=3600` seconds.
pub fn validate_ttl_override_sec(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let val: u64 = trimmed
        .parse()
        .map_err(|_| "自定义缓存 TTL 须为 0（自动拟合）或 60–3600 之间的整数秒。".to_string())?;
    if val != 0 && !(60..=3600).contains(&val) {
        return Err("自定义缓存 TTL 须为 0（自动拟合）或 60–3600 秒之间。".into());
    }
    Ok(val)
}

pub fn validate_usd_cny_rate(raw: &str) -> Result<f64, String> {
    let trimmed = raw.trim();
    let val: f64 = trimmed
        .parse()
        .map_err(|_| "离线美元兑人民币参考汇率须为大于 0 且不超过 50 的数字。".to_string())?;
    if !val.is_finite() || val <= 0.0 || val > 50.0 {
        return Err("离线美元兑人民币参考汇率须大于 0 且不超过 50。".into());
    }
    Ok((val * 10000.0).round() / 10000.0)
}

pub fn validate_price_override_row(
    pattern_raw: &str,
    input_raw: &str,
    cache_write_raw: &str,
    cache_read_raw: &str,
    output_raw: &str,
) -> Result<UsagePriceOverride, String> {
    let pattern = pattern_raw.trim();
    if pattern.is_empty() {
        return Err("请输入模型匹配式（如 gemini-2.5-pro 或 claude-opus-4-6）。".into());
    }
    if pattern.chars().count() > 128 || pattern.chars().any(|c| c.is_control() || c == '"') {
        return Err("模型匹配式长度须不超过 128 字符，且不可含控制字符或双引号。".into());
    }

    let parse_price = |raw_text: &str, field_label: &str| -> Result<f64, String> {
        let t = raw_text.trim();
        if t.is_empty() {
            return Err(format!("请填写{field_label}（USD / 百万 Token，>= 0）。"));
        }
        let v: f64 = t
            .parse()
            .map_err(|_| format!("{field_label}须为大于或等于 0 的数字。"))?;
        if !v.is_finite() || v < 0.0 {
            return Err(format!("{field_label}须为非负有限数值。"));
        }
        Ok((v * 10000.0).round() / 10000.0)
    };

    Ok(UsagePriceOverride {
        model_pattern: pattern.to_string(),
        input_per_m: parse_price(input_raw, "输入单价")?,
        cache_write_per_m: parse_price(cache_write_raw, "缓存写入单价")?,
        cache_read_per_m: parse_price(cache_read_raw, "缓存读取单价")?,
        output_per_m: parse_price(output_raw, "输出单价")?,
    })
}

// ============================================================================
// Internal Reply Parsing & Button / UI Builders
// ============================================================================

fn tier_badge_text(tier: &str) -> &'static str {
    if tier.eq_ignore_ascii_case("ultra") {
        "Ultra"
    } else if tier.eq_ignore_ascii_case("pro") {
        "Pro"
    } else {
        "自定义"
    }
}

pub(crate) fn parse_action_error(
    res: &Result<Value, String>,
    fallback: &str,
) -> Option<(SemanticTone, String)> {
    match res {
        Err(transport) => Some((
            SemanticTone::Danger,
            if transport.trim().is_empty() {
                fallback.to_string()
            } else {
                transport.clone()
            },
        )),
        Ok(val) => {
            if val.get("ok").and_then(Value::as_bool) == Some(true) {
                return None;
            }
            if let Some(err_obj) = val.get("error").and_then(Value::as_object) {
                let code = err_obj
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("USAGE_ERROR");
                let msg = err_obj
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|m| !m.trim().is_empty())
                    .or_else(|| {
                        val.get("message")
                            .and_then(Value::as_str)
                            .filter(|m| !m.trim().is_empty())
                    })
                    .unwrap_or(fallback);
                let formatted = match code {
                    "QUOTA_CLI_DISABLED" => (
                        SemanticTone::Warning,
                        format!(
                            "[{code}] {msg} 可在下方「后台定时探测与胶囊偏好」开启「允许受控代理 CLI 自动额度探测」并保存。"
                        ),
                    ),
                    "QUOTA_CLI_CORE_REQUIRED" => (
                        SemanticTone::Warning,
                        format!("[{code}] {msg} 请先在总览页启动专属核心后重试「立即探测」。"),
                    ),
                    "QUOTA_CLI_PROXY_UNVERIFIED" => (
                        SemanticTone::Danger,
                        format!(
                            "[{code}] {msg} 已阻断潜在直连泄露，请排查回环代理与专属核心状态。"
                        ),
                    ),
                    "QUOTA_CLI_ACCOUNT_MISMATCH" => (
                        SemanticTone::Warning,
                        format!(
                            "[{code}] {msg} 当前登录指纹与目标账号绑定指纹不一致，已拦截防串号写入。"
                        ),
                    ),
                    "QUOTA_CLI_NOT_SIGNED_IN" => (
                        SemanticTone::Warning,
                        "便携 CLI 尚未完成授权（桌面端与命令行凭据相互独立）。请在上方引导条复制授权命令，并在受控代理环境下完成一次登录。".to_string(),
                    ),
                    "QUOTA_CLI_MISSING" | "QUOTA_CLI_FAILED" | "QUOTA_CLI_PARSE" => (
                        SemanticTone::Warning,
                        format!("[{code}] {msg} 请确认 runtime/cli/agy.exe 可用且回环代理畅通后重试。"),
                    ),
                    "USAGE_SOLO_WINDOW_OVERLAP" => (
                        SemanticTone::Warning,
                        format!("[{code}] {msg} 请调整开始/结束时间，或先结束当前进行中的独享时段。"),
                    ),
                    "USAGE_ANCHOR_UNAVAILABLE" => (
                        SemanticTone::Warning,
                        format!("[{code}] {msg} 请切换为「自定义时间」手动指定起始时刻。"),
                    ),
                    "ACCOUNT_FINGERPRINT_UNAVAILABLE" => (
                        SemanticTone::Warning,
                        format!(
                            "未检测到可读的本机 Antigravity 登录指纹（{msg}）。请确认 Antigravity 客户端已完成登录并重试。"
                        ),
                    ),
                    _ => {
                        let suggestion = err_obj
                            .get("suggestion")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if suggestion.is_empty() {
                            (SemanticTone::Danger, format!("[{code}] {msg}"))
                        } else {
                            (SemanticTone::Danger, format!("[{code}] {msg} {suggestion}"))
                        }
                    }
                };
                Some(formatted)
            } else {
                let msg = val
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or(fallback);
                Some((SemanticTone::Danger, msg.to_string()))
            }
        }
    }
}

fn extract_reply_error_code_and_message(res: &Result<Value, String>) -> Option<(String, String)> {
    let Ok(val) = res else {
        return None;
    };
    if val.get("ok").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let err_obj = val.get("error").and_then(Value::as_object)?;
    let code = err_obj
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let msg = err_obj
        .get("message")
        .and_then(Value::as_str)
        .filter(|m| !m.trim().is_empty())
        .or_else(|| {
            val.get("message")
                .and_then(Value::as_str)
                .filter(|m| !m.trim().is_empty())
        })
        .unwrap_or("")
        .trim()
        .to_string();
    Some((code, msg))
}

fn parse_ledger_object(val: &Value) -> Option<UsageLedger> {
    let obj = val.as_object()?;
    if obj.is_empty() || (!obj.contains_key("active_account_id") && !obj.contains_key("accounts")) {
        return None;
    }
    serde_json::from_value::<UsageLedger>(val.clone()).ok()
}

fn parse_returned_ledger(val: &Value) -> Option<UsageLedger> {
    let data = val.get("data")?;
    data.get("ledger")
        .and_then(parse_ledger_object)
        .or_else(|| parse_ledger_object(data))
}

fn unclaimed_short_code(fp: &UnclaimedFingerprint) -> String {
    let raw = fp.short_code.trim();
    if !raw.is_empty() && !raw.contains('@') && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        raw.chars().take(8).collect::<String>().to_ascii_lowercase()
    } else {
        fingerprint_short_display(&fp.fp_hash)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn usage_btn(
    id: impl Into<ElementId>,
    a11y_id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    style: PanelBtnStyle,
    enabled: bool,
    palette: PanelPalette,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let label_sh: SharedString = label.into();
    let base = Button::new(id)
        .accessibility_id(a11y_id)
        .accessibility_label(label_sh.clone())
        .label(label_sh);
    let styled = match style {
        PanelBtnStyle::Primary => base.primary(),
        PanelBtnStyle::Secondary => base.secondary(),
        PanelBtnStyle::Warning => base.warning(),
        PanelBtnStyle::Danger => base.danger(),
        PanelBtnStyle::Ghost => base.ghost(),
    };
    let border_color = match (style, enabled) {
        (PanelBtnStyle::Primary, true) => palette.primary_bg,
        (PanelBtnStyle::Primary, false) => palette.border_default,
        (PanelBtnStyle::Secondary, true) => palette.border_strong,
        (PanelBtnStyle::Secondary, false) => palette.border_default,
        (PanelBtnStyle::Warning, true) => palette.warning_border,
        (PanelBtnStyle::Warning, false) => palette.border_default,
        (PanelBtnStyle::Danger, true) => palette.danger_border,
        (PanelBtnStyle::Danger, false) => palette.border_default,
        (PanelBtnStyle::Ghost, _) => gpui_kit::transparent_black(),
    };
    styled
        .disabled(!enabled)
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .border_1()
        .border_color(border_color)
        .flex_shrink_0()
        .on_click(on_click)
}

#[allow(clippy::too_many_arguments)]
fn usage_segment_pill(
    id: impl Into<ElementId>,
    a11y_id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    palette: PanelPalette,
    cx: &App,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let label_sh: SharedString = label.into();
    let variant = if active {
        ButtonCustomVariant::new(cx)
            .color(palette.surface)
            .foreground(palette.text_primary)
            .hover(palette.surface)
            .active(palette.elevated)
    } else {
        ButtonCustomVariant::new(cx)
            .color(gpui_kit::transparent_black())
            .foreground(palette.text_secondary)
            .hover_foreground(palette.text_primary)
            .hover(palette.nav_active.opacity(0.55))
            .active(palette.nav_active)
    };
    Button::new(id)
        .accessibility_id(a11y_id)
        .accessibility_label(label_sh.clone())
        .label(label_sh)
        .custom(variant)
        .selected(active)
        .toggled(active)
        .disabled(!enabled)
        .h(px(26.))
        .px(px(10.))
        .rounded(px(4.))
        .when(active, |b| {
            b.bg(palette.surface)
                .border_1()
                .border_color(palette.border_default)
                .text_color(palette.text_primary)
        })
        .on_click(on_click)
}

fn render_precision_tag(precision: &str, palette: PanelPalette) -> impl IntoElement + use<> {
    let is_exact =
        precision.eq_ignore_ascii_case("exact") || precision.eq_ignore_ascii_case("exact_solo");
    let (bg, fg) = if is_exact {
        (palette.accent_soft, palette.accent_text)
    } else {
        (palette.warning_bg, palette.warning_fg)
    };
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(bg)
        .text_size(px(10.))
        .line_height(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .flex_shrink_0()
        .child(precision_badge_text(precision))
}

#[allow(clippy::too_many_arguments)]
fn render_labeled_input(
    id: impl Into<ElementId>,
    a11y_id: impl Into<SharedString>,
    label_text: &'static str,
    hint_text: Option<&str>,
    state: &Entity<InputState>,
    disabled: bool,
    palette: PanelPalette,
) -> AnyElement {
    let id = id.into();
    let a11y_id = a11y_id.into();
    let hint_owned = hint_text.map(str::to_string);
    let state = state.clone();
    v_flex()
        .w_full()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child(label_text),
        )
        .child(
            Input::new(&state)
                .id(id)
                .accessibility_id(a11y_id)
                .aria_label(label_text)
                .disabled(disabled)
                .bg(palette.input_bg)
                .border_color(palette.border_strong),
        )
        .when_some(hint_owned, |this, hint| {
            this.child(
                div()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(palette.text_muted)
                    .child(hint),
            )
        })
        .into_any_element()
}

fn quota_pool_label(bucket: &str) -> &'static str {
    if bucket.eq_ignore_ascii_case("3p") {
        "Claude & GPT (3P)"
    } else {
        "Gemini"
    }
}

#[allow(clippy::too_many_arguments)]
fn render_quota_gauge_box(
    id_prefix: &str,
    a11y_id: String,
    pool_label: &'static str,
    is_3p: bool,
    window_title: &'static str,
    snapshot: Option<&UsageQuotaSnapshot>,
    palette: PanelPalette,
    mono: SharedString,
) -> AnyElement {
    let pct_text = fmt_opt_pct(snapshot.map(|s| s.remaining_pct));
    let sub_text = match snapshot {
        Some(snap) => {
            let src = if snap.source.eq_ignore_ascii_case("cli") {
                "官方CLI"
            } else {
                "历史手动"
            };
            match snap.reset_time_iso.as_deref().filter(|s| !s.is_empty()) {
                Some(iso) => format!("{src} · 重置 {iso}"),
                None => format!("{src}快照"),
            }
        }
        None => "尚未探测快照".to_string(),
    };
    let bar_ratio = snapshot
        .map(|s| (s.remaining_pct / 100.0).clamp(0.0, 1.0) as f32)
        .unwrap_or(0.0);
    let bar_fg = match snapshot {
        Some(s) if s.remaining_pct <= 15.0 => palette.danger_fg,
        Some(s) if s.remaining_pct <= 35.0 => palette.warning_fg,
        Some(_) if is_3p => palette.chart_series[2],
        Some(_) => palette.accent,
        None => palette.border_default,
    };
    let (pool_bg, pool_fg) = if is_3p {
        (palette.elevated, palette.text_secondary)
    } else {
        (palette.accent_soft, palette.accent_text)
    };

    v_flex()
        .id(SharedString::from(format!("{id_prefix}-box")))
        .accessibility_id(a11y_id)
        .role(Role::Group)
        .aria_label(format!("{pool_label} · {window_title}: {pct_text}"))
        .test_support()
        .flex_1()
        .min_w_0()
        .px(px(8.))
        .py(px(4.))
        .gap(px(3.))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(5.))
                        .child(
                            div()
                                .px(px(4.))
                                .py(px(0.5))
                                .rounded(px(3.))
                                .bg(pool_bg)
                                .text_size(px(10.))
                                .line_height(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(pool_fg)
                                .whitespace_nowrap()
                                .flex_shrink_0()
                                .child(pool_label),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.))
                                .text_color(palette.text_secondary)
                                .child(window_title),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(10.))
                                .text_color(palette.text_muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(sub_text),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-value")))
                        .role(Role::Status)
                        .aria_label(pct_text.clone())
                        .test_support()
                        .font_family(mono)
                        .text_size(px(12.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.text_primary)
                        .flex_shrink_0()
                        .child(pct_text),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(4.))
                .rounded(px(999.))
                .bg(palette.hairline)
                .overflow_hidden()
                .when(snapshot.is_some(), |track| {
                    track.child(
                        div()
                            .h_full()
                            .w(relative(bar_ratio))
                            .rounded(px(999.))
                            .bg(bar_fg),
                    )
                }),
        )
        .into_any_element()
}

fn snr_badge_label(snr_level: &str) -> Option<&'static str> {
    match snr_level.trim().to_ascii_lowercase().as_str() {
        "high" => Some("高信噪比"),
        "medium" | "mid" => Some("中信噪比"),
        "low" => Some("低信噪比"),
        _ => None,
    }
}

pub(crate) fn format_calibration_fit_meta(c: &UsageCalibrationEstimate) -> String {
    if c.formula_id == "builtin_default" || c.calibration_method == "builtin_default" {
        format!("默认池容 ${:.0}", c.pool_capacity_usd_est)
    } else if c.formula_id == "manual_reference" || c.calibration_method == "manual_reference" {
        format!("手动参考池容 ${:.0}", c.pool_capacity_usd_est)
    } else {
        let mut parts = vec![format!(
            "池容 ${:.0} · {}组",
            c.pool_capacity_usd_est, c.sample_count
        )];
        if c.uncertainty_pct_est.is_finite() && c.uncertainty_pct_est > 0.0 {
            parts.push(format!("±{:.1}%", c.uncertainty_pct_est));
        }
        if let Some(snr) = snr_badge_label(&c.snr_level) {
            parts.push(snr.to_string());
        }
        if let Some(r2) = c.r_squared.filter(|v| v.is_finite()) {
            parts.push(format!("R²={r2:.3}"));
        }
        parts.join(" · ")
    }
}

fn enforce_exact_solo_share(share: &mut UsageFamilyShare, fallback_budget_pct: f64) {
    let budget = if share.budget_pct.is_finite() && share.budget_pct > 0.0 {
        share.budget_pct
    } else {
        fallback_budget_pct
    };
    share.my_est_pct = share.pool_used_delta_pct;
    share.others_est_pct = 0.0;
    share.precision = "exact_solo".into();
    share.truncated_by_pool_cap = false;
    share.level = if budget <= 0.0 {
        if share.my_est_pct > 0.0 { "over" } else { "ok" }
    } else if share.my_est_pct >= budget {
        "over"
    } else if share.my_est_pct >= budget * 0.8 {
        "warn"
    } else {
        "ok"
    }
    .into();
}

pub(crate) fn resolve_display_family_share(
    account: &UsageAccountSummary,
    m: &UsageCalibrationEstimate,
) -> UsageFamilyShare {
    let mut share = UsageFamilyShare {
        window: m.window.clone(),
        pool_used_delta_pct: m.pool_used_delta_pct,
        my_est_pct: m.my_est_pct,
        others_est_pct: m.others_est_pct,
        budget_pct: m.budget_pct,
        level: m.level.clone(),
        precision: m.precision.clone(),
        formula_id: m.formula_id.clone(),
        truncated_by_pool_cap: m.truncated_by_pool_cap,
    };
    if account.is_currently_solo {
        let is_weekly = m.window.eq_ignore_ascii_case("weekly");
        let (backend_share, backend_bucket) = if is_weekly {
            (
                account.family_share_weekly.as_ref(),
                account.family_share_weekly_bucket.as_deref(),
            )
        } else {
            (
                account.family_share_5h.as_ref(),
                account.family_share_5h_bucket.as_deref(),
            )
        };
        if let Some(bs) = backend_share {
            let bucket_matches = backend_bucket.map(|b| b.trim().is_empty()).unwrap_or(true)
                || m.bucket.trim().is_empty()
                || backend_bucket.is_some_and(|b| b.eq_ignore_ascii_case(m.bucket.trim()));
            if bucket_matches && bs.precision.eq_ignore_ascii_case("exact_solo") {
                share.pool_used_delta_pct = bs.pool_used_delta_pct;
                share.my_est_pct = bs.my_est_pct;
                share.others_est_pct = bs.others_est_pct;
                share.budget_pct = bs.budget_pct;
                share.level = bs.level.clone();
                share.precision = bs.precision.clone();
                share.truncated_by_pool_cap = bs.truncated_by_pool_cap;
            }
        }
        enforce_exact_solo_share(&mut share, account.share_budget_pct);
    }
    share
}

#[allow(clippy::too_many_arguments)]
fn render_family_share_window_row(
    acct_id: &str,
    win_key: &'static str,
    bucket_opt: Option<&str>,
    share_budget_pct: f64,
    share: &UsageFamilyShare,
    calib: Option<&UsageCalibrationEstimate>,
    palette: PanelPalette,
    mono: SharedString,
) -> AnyElement {
    let tone = family_share_tone(share_budget_pct, Some(share));
    let is_truncated = !share.precision.eq_ignore_ascii_case("exact_solo")
        && (share.truncated_by_pool_cap || calib.is_some_and(|c| c.truncated_by_pool_cap));
    let (bar_fg, headline_fg, state_tag, state_bg, state_fg): (
        Hsla,
        Hsla,
        &'static str,
        Hsla,
        Hsla,
    ) = match tone {
        SemanticTone::Danger => (
            palette.danger_fg,
            palette.danger_fg,
            "超出预算",
            palette.danger_bg,
            palette.danger_fg,
        ),
        SemanticTone::Warning => (
            palette.warning_fg,
            palette.warning_fg,
            "接近警戒",
            palette.warning_bg,
            palette.warning_fg,
        ),
        SemanticTone::Success => (
            palette.accent,
            palette.text_primary,
            "健康",
            palette.accent_soft,
            palette.accent_text,
        ),
        _ => (
            palette.border_strong,
            palette.text_secondary,
            "待快照",
            palette.surface_subtle,
            palette.text_muted,
        ),
    };

    let budget = if share.budget_pct.is_finite() && share.budget_pct > 0.0 {
        share.budget_pct
    } else {
        share_budget_pct
    };
    let axis_max = (budget * 1.8)
        .max(share.my_est_pct * 1.1)
        .clamp(50.0, 100.0);
    let fill_ratio = (share.my_est_pct / axis_max).clamp(0.0, 1.0) as f32;
    let tick_ratio = (budget / axis_max).clamp(0.05, 0.95) as f32;
    let win_label = if win_key == "weekly" {
        "周窗口"
    } else {
        "5h窗口"
    };
    let scope_label = match bucket_opt.filter(|b| !b.trim().is_empty()) {
        Some(b) => format!("{} · {win_label}", quota_pool_label(b)),
        None => win_label.to_string(),
    };
    let summary_line = format!(
        "{scope_label} · 个人 {:.1}%/{:.1}%",
        share.my_est_pct, budget
    );
    let fit_meta = calib.map(format_calibration_fit_meta);
    let is_derived_5h = calib.is_some_and(|c| c.calibration_method == "derived_from_5h");
    let detail_line = if is_truncated {
        format!(
            "ΔPool {:.1}% · 本机 {:.1}% · 他人受截断",
            share.pool_used_delta_pct, share.my_est_pct
        )
    } else {
        format!(
            "ΔPool {:.1}% · 本机 {:.1}% · 他人 {:.1}%",
            share.pool_used_delta_pct, share.my_est_pct, share.others_est_pct
        )
    };

    v_flex()
        .id(SharedString::from(format!(
            "usage-family-bar-{acct_id}-{win_key}"
        )))
        .accessibility_id(SharedString::from(format!(
            "usage.account.{acct_id}.family_share.{win_key}"
        )))
        .role(Role::Group)
        .aria_label(format!(
            "{summary_line}（{state_tag} · {}）",
            precision_badge_text(share.precision.as_str())
        ))
        .test_support()
        .w_full()
        .px(px(4.))
        .py(px(4.))
        .gap(px(3.))
        .border_t_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(5.))
                        .min_w_0()
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(headline_fg)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(summary_line),
                        )
                        .child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(state_bg)
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(state_fg)
                                .flex_shrink_0()
                                .child(state_tag),
                        )
                        .when(is_derived_5h, |row| {
                            row.child(
                                div()
                                    .px(px(4.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(palette.info_bg)
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.info_fg)
                                    .flex_shrink_0()
                                    .child("5h线性推演"),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(5.))
                        .flex_shrink_0()
                        .when_some(fit_meta, |row, meta| {
                            row.child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(10.))
                                    .text_color(palette.text_muted)
                                    .whitespace_nowrap()
                                    .child(meta),
                            )
                        })
                        .child(
                            div()
                                .font_family(mono)
                                .text_size(px(10.))
                                .text_color(palette.text_muted)
                                .whitespace_nowrap()
                                .child(detail_line),
                        )
                        .child(render_precision_tag(share.precision.as_str(), palette)),
                ),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h(px(8.))
                .flex()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .h(px(5.))
                        .rounded(px(999.))
                        .bg(palette.hairline)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(fill_ratio))
                                .rounded(px(999.))
                                .bg(bar_fg),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .bottom(px(0.))
                        .left(relative(tick_ratio))
                        .w(px(2.))
                        .rounded(px(1.))
                        .bg(palette.warning_fg),
                ),
        )
        .when(is_truncated, |col| {
            col.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "usage-calib-truncated-{acct_id}-{win_key}"
                    )))
                    .accessibility_id(SharedString::from(format!(
                        "usage.account.{acct_id}.truncated.{win_key}"
                    )))
                    .role(Role::Alert)
                    .aria_label("当前默认/参考池容低于实测消耗（已触顶截断），他人份额可能被低估，请补充独享时段完成标定")
                    .test_support()
                    .w_full()
                    .px(px(8.))
                    .py(px(3.))
                    .gap(px(5.))
                    .rounded(px(4.))
                    .bg(palette.warning_bg)
                    .border_1()
                    .border_color(palette.warning_border)
                    .items_center()
                    .child(
                        Icon::new(LucideIcon::TriangleAlert)
                            .size(px(11.))
                            .text_color(palette.warning_fg)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.warning_fg)
                            .child("当前默认/参考池容低于实测消耗（已触顶截断），他人份额可能被低估，请补充独享时段完成标定"),
                    ),
            )
        })
        .into_any_element()
}

// ============================================================================
// ControlPanelView Actions & Renderers for Accounts, Modals, Capsule & Pricing
// ============================================================================

impl ControlPanelView {
    fn sync_usage_settings_inputs_if_needed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.usage.loaded {
            return;
        }
        let stamp = (
            self.usage.ledger.usd_cny_rate.to_bits(),
            self.usage.compact_warn_pct,
            self.usage.ttl_warn_sec,
            self.usage.ttl_override_sec,
            self.usage.quota_probe_interval_min,
        );
        if self.usage_inputs.synced_stamp != Some(stamp) {
            let rate_str = format!("{:.2}", self.usage.ledger.usd_cny_rate);
            let compact_str = self.usage.compact_warn_pct.to_string();
            let ttl_str = self.usage.ttl_warn_sec.to_string();
            let ttl_override_str = self.usage.ttl_override_sec.to_string();
            let probe_interval_str = self.usage.quota_probe_interval_min.to_string();
            self.usage_inputs
                .usd_cny_rate
                .update(cx, |s, cx| s.set_value(rate_str, window, cx));
            self.usage_inputs
                .compact_warn_pct
                .update(cx, |s, cx| s.set_value(compact_str, window, cx));
            self.usage_inputs
                .ttl_warn_sec
                .update(cx, |s, cx| s.set_value(ttl_str, window, cx));
            self.usage_inputs
                .ttl_override_sec
                .update(cx, |s, cx| s.set_value(ttl_override_str, window, cx));
            self.usage_inputs
                .quota_probe_interval_min
                .update(cx, |s, cx| s.set_value(probe_interval_str, window, cx));
            self.usage_inputs.synced_stamp = Some(stamp);
        }
    }

    fn default_usage_target_account_id(&self) -> String {
        let active = self.usage.ledger.active_account_id.trim();
        if !active.is_empty() && self.usage.ledger.accounts.iter().any(|a| a.id == active) {
            return active.to_string();
        }
        self.usage
            .ledger
            .accounts
            .first()
            .map(|a| a.id.clone())
            .unwrap_or_default()
    }

    fn open_add_usage_account_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usage.is_busy() {
            return;
        }
        self.usage_inputs
            .account_id
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.usage_inputs
            .account_label
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.usage_inputs
            .account_share_pct
            .update(cx, |s, cx| s.set_value("100.0", window, cx));
        self.usage_inputs
            .account_weekly_pool_usd
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.usage_inputs.account_tier = "pro".into();
        self.usage_inputs.account_family_pool = false;
        self.usage_inputs.account_auto_match_fp.clear();
        self.usage.solo_window_modal = None;
        self.usage.bind_conflict_modal = None;
        self.usage.batch_assign_modal = None;
        self.usage.claim_fp_modal = None;
        self.usage.account_modal = Some(UsageAccountModal {
            is_edit: false,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn open_add_account_modal_with_fingerprint(
        &mut self,
        fp_hash: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() {
            return;
        }
        let sanitized_fp = validate_auto_match_fingerprint(&fp_hash.trim().to_ascii_lowercase())
            .unwrap_or_default();
        self.usage_inputs
            .account_id
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.usage_inputs
            .account_label
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.usage_inputs
            .account_share_pct
            .update(cx, |s, cx| s.set_value("100.0", window, cx));
        self.usage_inputs
            .account_weekly_pool_usd
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.usage_inputs.account_tier = "pro".into();
        self.usage_inputs.account_family_pool = false;
        self.usage_inputs.account_auto_match_fp = sanitized_fp;
        self.usage.solo_window_modal = None;
        self.usage.bind_conflict_modal = None;
        self.usage.batch_assign_modal = None;
        self.usage.claim_fp_modal = None;
        self.usage.account_modal = Some(UsageAccountModal {
            is_edit: false,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    fn open_edit_usage_account_modal(
        &mut self,
        account: UsageAccountSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() {
            return;
        }
        let share_str = format!("{:.1}", account.share_budget_pct);
        let id = account.id;
        let label = account.label;
        let preserved_fp = validate_auto_match_fingerprint(
            &account.auto_match_fingerprint.trim().to_ascii_lowercase(),
        )
        .unwrap_or_default();
        self.usage_inputs
            .account_id
            .update(cx, |s, cx| s.set_value(id, window, cx));
        self.usage_inputs
            .account_label
            .update(cx, |s, cx| s.set_value(label, window, cx));
        self.usage_inputs
            .account_share_pct
            .update(cx, |s, cx| s.set_value(share_str, window, cx));
        let pool_usd_str = account
            .manual_weekly_pool_usd
            .map(|v| {
                if (v - v.round()).abs() < 0.005 {
                    format!("{:.0}", v)
                } else {
                    format!("{:.2}", v)
                }
            })
            .unwrap_or_default();
        self.usage_inputs
            .account_weekly_pool_usd
            .update(cx, |s, cx| s.set_value(pool_usd_str, window, cx));
        self.usage_inputs.account_tier = match account.tier.as_str() {
            "ultra" => "ultra".into(),
            "custom" => "custom".into(),
            _ => "pro".into(),
        };
        self.usage_inputs.account_family_pool = account.is_family_pool;
        self.usage_inputs.account_auto_match_fp = preserved_fp;
        self.usage.solo_window_modal = None;
        self.usage.bind_conflict_modal = None;
        self.usage.batch_assign_modal = None;
        self.usage.claim_fp_modal = None;
        self.usage.account_modal = Some(UsageAccountModal {
            is_edit: true,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    fn apply_family_three_person_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage_inputs.account_family_pool = true;
        if self.usage_inputs.account_tier == "pro" {
            self.usage_inputs.account_tier = "ultra".into();
        }
        self.usage_inputs
            .account_share_pct
            .update(cx, |s, cx| s.set_value("33.3", window, cx));
        if let Some(m) = self.usage.account_modal.as_mut() {
            m.error = None;
        }
        cx.notify();
    }

    fn apply_solo_account_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage_inputs.account_family_pool = false;
        self.usage_inputs
            .account_share_pct
            .update(cx, |s, cx| s.set_value("100.0", window, cx));
        if let Some(m) = self.usage.account_modal.as_mut() {
            m.error = None;
        }
        cx.notify();
    }

    fn open_solo_window_modal(
        &mut self,
        account: UsageAccountSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() {
            return;
        }
        let (start_s, end_s, note_s) = compute_solo_window_preset("today_dawn", current_epoch_ms());
        self.usage_inputs
            .solo_window_start
            .update(cx, |s, cx| s.set_value(start_s, window, cx));
        self.usage_inputs
            .solo_window_end
            .update(cx, |s, cx| s.set_value(end_s, window, cx));
        self.usage_inputs
            .solo_window_note
            .update(cx, |s, cx| s.set_value(note_s, window, cx));
        self.usage.account_modal = None;
        self.usage.bind_conflict_modal = None;
        self.usage.batch_assign_modal = None;
        self.usage.claim_fp_modal = None;
        self.usage.solo_window_modal = Some(UsageSoloWindowModal {
            account_id: account.id,
            account_label: account.label,
            editing_window_id: None,
            start_mode: "exact".into(),
            unbounded: false,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn load_solo_window_for_edit(
        &mut self,
        sw: crate::model::UsageSoloWindow,
        account_label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start_s = format_local_datetime_full(sw.start_ms);
        let end_s = sw
            .end_ms
            .map(format_local_datetime_full)
            .unwrap_or_else(|| format_local_datetime_full(current_epoch_ms()));
        let unbounded = sw.end_ms.is_none();
        let start_mode = if sw.start_mode == "fingerprint_zero" {
            "fingerprint_zero".to_string()
        } else {
            "exact".to_string()
        };
        self.usage_inputs
            .solo_window_start
            .update(cx, |s, cx| s.set_value(start_s, window, cx));
        self.usage_inputs
            .solo_window_end
            .update(cx, |s, cx| s.set_value(end_s, window, cx));
        self.usage_inputs
            .solo_window_note
            .update(cx, |s, cx| s.set_value(sw.note, window, cx));
        self.usage.account_modal = None;
        self.usage.bind_conflict_modal = None;
        self.usage.batch_assign_modal = None;
        self.usage.claim_fp_modal = None;
        self.usage.solo_window_modal = Some(UsageSoloWindowModal {
            account_id: sw.account_id,
            account_label,
            editing_window_id: Some(sw.id),
            start_mode,
            unbounded,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    fn close_usage_modals(&mut self, cx: &mut Context<Self>) {
        let modal_submitting = self
            .usage
            .solo_window_modal
            .as_ref()
            .is_some_and(|m| m.submitting)
            || self
                .usage
                .account_modal
                .as_ref()
                .is_some_and(|m| m.submitting);
        if modal_submitting {
            return;
        }
        self.usage.solo_window_modal = None;
        self.usage.account_modal = None;
        self.usage_inputs.account_auto_match_fp.clear();
        cx.notify();
    }

    pub fn close_bind_conflict_modal(&mut self, cx: &mut Context<Self>) {
        if self
            .usage
            .bind_conflict_modal
            .as_ref()
            .is_some_and(|m| m.submitting)
        {
            return;
        }
        self.usage.bind_conflict_modal = None;
        cx.notify();
    }

    pub fn open_batch_assign_modal(
        &mut self,
        default_project_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() {
            return;
        }
        let target_account_id = self.default_usage_target_account_id();
        let project_id = default_project_id
            .map(|p| p.trim().to_string())
            .unwrap_or_default();
        self.usage_inputs
            .batch_from_date_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.usage_inputs
            .batch_to_date_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.usage.solo_window_modal = None;
        self.usage.account_modal = None;
        self.usage.bind_conflict_modal = None;
        self.usage.claim_fp_modal = None;
        self.usage.batch_assign_modal = Some(UsageBatchAssignModal {
            target_account_id,
            project_id,
            only_unattributed: true,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn close_batch_assign_modal(&mut self, cx: &mut Context<Self>) {
        if self
            .usage
            .batch_assign_modal
            .as_ref()
            .is_some_and(|m| m.submitting)
        {
            return;
        }
        self.usage.batch_assign_modal = None;
        cx.notify();
    }

    pub fn submit_batch_assign_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.usage.batch_assign_modal.clone() else {
            return;
        };
        if modal.submitting || self.usage.is_busy() || self.state.startup_error {
            return;
        }

        let target_account_id = modal.target_account_id.trim().to_string();
        if target_account_id.is_empty() {
            if let Some(m) = self.usage.batch_assign_modal.as_mut() {
                m.error = Some("请选择要批量归属的目标本地账号。".into());
            }
            cx.notify();
            return;
        }

        let from_raw = self
            .usage_inputs
            .batch_from_date_input
            .read(cx)
            .value()
            .to_string();
        let to_raw = self
            .usage_inputs
            .batch_to_date_input
            .read(cx)
            .value()
            .to_string();
        let from_ms = match parse_yyyy_mm_dd_utc_ms(&from_raw, false) {
            Ok(v) => v,
            Err(err) => {
                if let Some(m) = self.usage.batch_assign_modal.as_mut() {
                    m.error = Some(format!("起始日期错误：{err}"));
                }
                cx.notify();
                return;
            }
        };
        let to_ms = match parse_yyyy_mm_dd_utc_ms(&to_raw, true) {
            Ok(v) => v,
            Err(err) => {
                if let Some(m) = self.usage.batch_assign_modal.as_mut() {
                    m.error = Some(format!("结束日期错误：{err}"));
                }
                cx.notify();
                return;
            }
        };
        if let (Some(f), Some(t)) = (from_ms, to_ms)
            && f > t
        {
            if let Some(m) = self.usage.batch_assign_modal.as_mut() {
                m.error = Some("起始日期不能晚于结束日期，请调整后重试。".into());
            }
            cx.notify();
            return;
        }

        let project_id = {
            let trimmed = modal.project_id.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        if project_id.is_none() && from_ms.is_none() && to_ms.is_none() {
            if let Some(m) = self.usage.batch_assign_modal.as_mut() {
                m.error = Some(
                    "请至少指定一个筛选条件（项目范围、起始日期或结束日期），以防误改全部历史记录。"
                        .into(),
                );
            }
            cx.notify();
            return;
        }

        if let Some(m) = self.usage.batch_assign_modal.as_mut() {
            m.submitting = true;
            m.error = None;
        }
        self.usage.action_busy = true;
        cx.notify();

        let mut payload_map = serde_json::Map::new();
        payload_map.insert(
            "account_id".into(),
            Value::String(target_account_id.clone()),
        );
        if let Some(pid) = project_id {
            payload_map.insert("project_id".into(), Value::String(pid));
        }
        if let Some(f) = from_ms {
            payload_map.insert("from_ms".into(), json!(f));
        }
        if let Some(t) = to_ms {
            payload_map.insert("to_ms".into(), json!(t));
        }
        payload_map.insert(
            "only_unattributed".into(),
            Value::Bool(modal.only_unattributed),
        );
        let payload = Value::Object(payload_map);
        let dispatcher = self.settings_dispatcher.clone();

        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || { dispatcher("BatchAssignUsageAccount", payload) })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((_, err_msg)) =
                        parse_action_error(&res, "批量补标历史会话归属失败。")
                    {
                        if let Some(m) = panel.usage.batch_assign_modal.as_mut() {
                            m.submitting = false;
                            m.error = Some(err_msg);
                        }
                        panel.clear_close_notice_if_idle();
                        cx.notify();
                    } else {
                        let (updated_sessions, updated_steps) = res
                            .as_ref()
                            .ok()
                            .map(|val| {
                                if let Some(ledger) = parse_returned_ledger(val) {
                                    panel.usage.ledger = ledger;
                                }
                                let sessions = val
                                    .pointer("/data/updated_sessions")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0);
                                let steps = val
                                    .pointer("/data/updated_steps")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0);
                                (sessions, steps)
                            })
                            .unwrap_or((0, 0));
                        panel.usage.batch_assign_modal = None;
                        let acct_name = fmt_account_display(
                            &target_account_id,
                            &panel.usage.ledger.accounts,
                        );
                        let msg = format!(
                            "已完成批量归属至「{acct_name}」：更新 {updated_sessions} 个会话、{updated_steps} 个步骤。"
                        );
                        panel.state.push_activity(
                            "批量补标归属",
                            SemanticTone::Success,
                            msg.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.clear_close_notice_if_idle();
                        panel.reload_usage_dashboard(false, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub fn open_claim_fingerprint_modal(
        &mut self,
        fp: UnclaimedFingerprint,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() {
            return;
        }
        let short_code = unclaimed_short_code(&fp);
        let target_account_id = self.default_usage_target_account_id();
        self.usage.solo_window_modal = None;
        self.usage.account_modal = None;
        self.usage.bind_conflict_modal = None;
        self.usage.batch_assign_modal = None;
        self.usage.claim_fp_modal = Some(UsageClaimFingerprintModal {
            fp_hash: fp.fp_hash,
            short_code,
            draft_id: fp.draft_id,
            steps_count: fp.steps_count,
            total_tokens: fp.total_tokens,
            target_account_id,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn close_claim_fingerprint_modal(&mut self, cx: &mut Context<Self>) {
        if self
            .usage
            .claim_fp_modal
            .as_ref()
            .is_some_and(|m| m.submitting)
        {
            return;
        }
        self.usage.claim_fp_modal = None;
        cx.notify();
    }

    pub fn submit_claim_fingerprint_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.usage.claim_fp_modal.clone() else {
            return;
        };
        if modal.submitting || self.usage.is_busy() || self.state.startup_error {
            return;
        }
        let target_id = modal.target_account_id.trim().to_string();
        if target_id.is_empty() {
            if let Some(m) = self.usage.claim_fp_modal.as_mut() {
                m.error = Some("请选择要认领合并的目标本地账号。".into());
            }
            cx.notify();
            return;
        }
        let validated_fp = match validate_auto_match_fingerprint(&modal.fp_hash) {
            Ok(fp) if !fp.is_empty() => fp,
            Ok(_) => {
                if let Some(m) = self.usage.claim_fp_modal.as_mut() {
                    m.error = Some("待认领指纹为空，无法执行合并。".into());
                }
                cx.notify();
                return;
            }
            Err(err) => {
                if let Some(m) = self.usage.claim_fp_modal.as_mut() {
                    m.error = Some(err);
                }
                cx.notify();
                return;
            }
        };

        let is_current_detected =
            self.usage.ledger.detected_fingerprint.as_deref() == Some(validated_fp.as_str());
        let (action_name, payload, target_label): (&'static str, Value, String) =
            if is_current_detected {
                let label = fmt_account_display(&target_id, &self.usage.ledger.accounts);
                (
                    "BindUsageCurrentAccount",
                    json!({ "account_id": target_id, "force": true }),
                    label,
                )
            } else {
                let Some(existing) = self
                    .usage
                    .ledger
                    .accounts
                    .iter()
                    .find(|a| a.id == target_id)
                else {
                    if let Some(m) = self.usage.claim_fp_modal.as_mut() {
                        m.error = Some("未找到所选目标本地账号档案，请刷新后重试。".into());
                    }
                    cx.notify();
                    return;
                };
                let updated = UsageAccount {
                    id: existing.id.clone(),
                    label: existing.label.clone(),
                    tier: existing.tier.clone(),
                    is_family_pool: existing.is_family_pool,
                    share_budget_pct: existing.share_budget_pct,
                    manual_weekly_pool_usd: existing.manual_weekly_pool_usd,
                    auto_match_fingerprint: validated_fp,
                };
                let label = if existing.label.trim().is_empty() {
                    existing.id.clone()
                } else {
                    existing.label.clone()
                };
                ("SaveUsageAccount", json!({ "account": updated }), label)
            };

        if let Some(m) = self.usage.claim_fp_modal.as_mut() {
            m.submitting = true;
            m.error = None;
        }
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let short_code = modal.short_code.clone();
        let steps_count = modal.steps_count;
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || { dispatcher(action_name, payload) })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((_, err_msg)) =
                        parse_action_error(&res, "认领并合并待认领指纹失败。")
                    {
                        if let Some(m) = panel.usage.claim_fp_modal.as_mut() {
                            m.submitting = false;
                            m.error = Some(err_msg);
                        }
                        panel.clear_close_notice_if_idle();
                        cx.notify();
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.ledger = ledger;
                        }
                        panel.usage.claim_fp_modal = None;
                        let msg = format!(
                            "已将待认领指纹 {short_code}（{steps_count} 步）合并归属至「{target_label}」。"
                        );
                        panel.state.push_activity(
                            "认领登录指纹",
                            SemanticTone::Success,
                            msg.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.clear_close_notice_if_idle();
                        panel.reload_usage_dashboard(false, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub fn bind_usage_current_account_action(
        &mut self,
        account_id: String,
        account_label: String,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        if force && let Some(m) = self.usage.bind_conflict_modal.as_mut() {
            m.submitting = true;
            m.error = None;
        }
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = account_id.clone();
        let payload = if force {
            json!({ "account_id": req_id, "force": true })
        } else {
            json!({ "account_id": req_id })
        };

        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || { dispatcher("BindUsageCurrentAccount", payload) })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((code, raw_msg)) = extract_reply_error_code_and_message(&res) {
                        if code == "ACCOUNT_FINGERPRINT_CONFLICT" && !force {
                            let conflict_message = if raw_msg.is_empty() {
                                format!(
                                    "当前本机登录指纹已绑定到其他本地账号，确认后将覆盖迁移至「{account_label}」。"
                                )
                            } else {
                                raw_msg
                            };
                            panel.usage.solo_window_modal = None;
                            panel.usage.account_modal = None;
                            panel.usage.batch_assign_modal = None;
                            panel.usage.claim_fp_modal = None;
                            panel.usage.bind_conflict_modal = Some(UsageBindConflictModal {
                                account_id: account_id.clone(),
                                account_label: account_label.clone(),
                                conflict_message,
                                submitting: false,
                                error: None,
                            });
                            panel.clear_close_notice_if_idle();
                            cx.notify();
                            return;
                        }
                        if code == "ACCOUNT_FINGERPRINT_UNAVAILABLE" {
                            let warn_msg = if raw_msg.is_empty() {
                                "未检测到可读的本机 Antigravity 登录指纹，请确认客户端已完成登录后重试。"
                                    .to_string()
                            } else {
                                format!(
                                    "未检测到可读的本机 Antigravity 登录指纹：{raw_msg} 请确认客户端已完成登录后重试。"
                                )
                            };
                            if let Some(m) = panel.usage.bind_conflict_modal.as_mut() {
                                m.submitting = false;
                                m.error = Some(warn_msg.clone());
                            }
                            panel.set_usage_banner(SemanticTone::Warning, warn_msg, cx);
                            panel.clear_close_notice_if_idle();
                            return;
                        }
                    }

                    if let Some((tone, err_msg)) =
                        parse_action_error(&res, "绑定当前登录账号指纹失败。")
                    {
                        if let Some(m) = panel.usage.bind_conflict_modal.as_mut() {
                            m.submitting = false;
                            m.error = Some(err_msg.clone());
                        }
                        panel.set_usage_banner(tone, err_msg, cx);
                        panel.clear_close_notice_if_idle();
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.ledger = ledger;
                        }
                        panel.usage.bind_conflict_modal = None;
                        let msg = if force {
                            format!(
                                "已覆盖绑定当前登录指纹至「{account_label}」（仅保存 16 位哈希前缀，零凭据）。"
                            )
                        } else {
                            format!(
                                "已绑定当前登录指纹至「{account_label}」（仅保存 16 位哈希前缀，零凭据）。"
                            )
                        };
                        panel.state.push_activity(
                            "绑定登录指纹",
                            SemanticTone::Success,
                            msg.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.clear_close_notice_if_idle();
                        panel.reload_usage_dashboard(false, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn submit_usage_account_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.usage.account_modal.as_ref() else {
            return;
        };
        if modal.submitting || self.usage.is_busy() {
            return;
        }
        let id_raw = self.usage_inputs.account_id.read(cx).value().to_string();
        let label_raw = self.usage_inputs.account_label.read(cx).value().to_string();
        let share_raw = self
            .usage_inputs
            .account_share_pct
            .read(cx)
            .value()
            .to_string();
        let tier_raw = self.usage_inputs.account_tier.clone();
        let is_family = self.usage_inputs.account_family_pool;

        let mut validated = match validate_usage_account_form(
            &id_raw, &label_raw, &tier_raw, is_family, &share_raw,
        ) {
            Ok(acc) => acc,
            Err(err) => {
                if let Some(m) = self.usage.account_modal.as_mut() {
                    m.error = Some(err);
                }
                cx.notify();
                return;
            }
        };
        let validated_fp =
            match validate_auto_match_fingerprint(&self.usage_inputs.account_auto_match_fp) {
                Ok(fp) => fp,
                Err(err) => {
                    if let Some(m) = self.usage.account_modal.as_mut() {
                        m.error = Some(err);
                    }
                    cx.notify();
                    return;
                }
            };
        let manual_weekly_pool_usd = if is_family {
            let weekly_pool_raw = self
                .usage_inputs
                .account_weekly_pool_usd
                .read(cx)
                .value()
                .to_string();
            match parse_manual_weekly_pool_usd(&weekly_pool_raw) {
                Ok(v) => v,
                Err(err) => {
                    if let Some(m) = self.usage.account_modal.as_mut() {
                        m.error = Some(err);
                    }
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        validated.manual_weekly_pool_usd = manual_weekly_pool_usd;
        validated.auto_match_fingerprint = validated_fp;

        if let Some(m) = self.usage.account_modal.as_mut() {
            m.submitting = true;
            m.error = None;
        }
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let label_for_msg = validated.label.clone();
        let payload = json!({ "account": validated });
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("SaveUsageAccount", payload)
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((_, err_msg)) = parse_action_error(&res, "保存本地账号档案失败。")
                    {
                        if let Some(m) = panel.usage.account_modal.as_mut() {
                            m.submitting = false;
                            m.error = Some(err_msg);
                        }
                        panel.clear_close_notice_if_idle();
                        cx.notify();
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.ledger = ledger;
                        }
                        panel.usage.account_modal = None;
                        panel.usage_inputs.account_auto_match_fp.clear();
                        let msg = format!("已保存本地账号档案「{label_for_msg}」（零凭据存储）。");
                        panel.state.push_activity(
                            "保存账号档案",
                            SemanticTone::Success,
                            msg.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.clear_close_notice_if_idle();
                        panel.reload_usage_dashboard(false, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn submit_add_solo_window_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.usage.solo_window_modal.clone() else {
            return;
        };
        if modal.submitting || self.usage.is_busy() || self.state.startup_error {
            return;
        }
        let start_raw = self
            .usage_inputs
            .solo_window_start
            .read(cx)
            .value()
            .to_string();
        let end_raw = self
            .usage_inputs
            .solo_window_end
            .read(cx)
            .value()
            .to_string();
        let note_raw = self
            .usage_inputs
            .solo_window_note
            .read(cx)
            .value()
            .to_string();
        let (start_ms, end_ms, note) = match validate_solo_window_submission(
            &modal.start_mode,
            &start_raw,
            modal.unbounded,
            &end_raw,
            &note_raw,
        ) {
            Ok(tuple) => tuple,
            Err(err) => {
                if let Some(m) = self.usage.solo_window_modal.as_mut() {
                    m.error = Some(err);
                }
                cx.notify();
                return;
            }
        };

        if let Some(m) = self.usage.solo_window_modal.as_mut() {
            m.submitting = true;
            m.error = None;
        }
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let is_edit = modal.editing_window_id.is_some();
        let mut obj = serde_json::Map::new();
        if let Some(edit_id) = modal.editing_window_id.clone() {
            obj.insert("op".into(), json!("update"));
            obj.insert("id".into(), json!(edit_id));
        } else {
            obj.insert("op".into(), json!("add"));
            obj.insert("account_id".into(), json!(modal.account_id));
        }
        obj.insert("start_mode".into(), json!(modal.start_mode));
        if modal.start_mode != "fingerprint_zero"
            && let Some(sm) = start_ms
        {
            obj.insert("start_ms".into(), json!(sm));
        }
        obj.insert("unbounded".into(), json!(modal.unbounded));
        if !modal.unbounded
            && let Some(em) = end_ms
        {
            obj.insert("end_ms".into(), json!(em));
        }
        obj.insert("note".into(), json!(note));
        let payload = Value::Object(obj);

        let range_desc = format_solo_window_confirm_range_with_offset(
            &modal.start_mode,
            start_ms,
            end_ms,
            ag_settings::local_timezone_offset_minutes(),
        );
        let summary_label = if is_edit {
            format!(
                "已更新「{}」独享时段（{range_desc}）。",
                modal.account_label
            )
        } else {
            format!(
                "已登记「{}」独享时段（{range_desc}）。",
                modal.account_label
            )
        };

        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("SetUsageSoloWindow", payload)
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((_, err_msg)) = parse_action_error(&res, "添加独享时段失败。")
                    {
                        if let Some(m) = panel.usage.solo_window_modal.as_mut() {
                            m.submitting = false;
                            m.error = Some(err_msg);
                        }
                        panel.clear_close_notice_if_idle();
                        cx.notify();
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.dashboard.ledger = Some(ledger.clone());
                            panel.usage.ledger = ledger;
                        }
                        if let Some(m) = panel.usage.solo_window_modal.as_mut() {
                            m.submitting = false;
                            m.editing_window_id = None;
                            m.error = None;
                        }
                        panel.state.push_activity(
                            "标记独享时段",
                            SemanticTone::Success,
                            summary_label.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, summary_label, cx);
                        panel.clear_close_notice_if_idle();
                        panel.reload_usage_dashboard(false, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn start_ongoing_solo_window_action(
        &mut self,
        account_id: String,
        account_label: String,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.action_busy = true;
        cx.notify();
        let dispatcher = self.settings_dispatcher.clone();
        let now_ms = current_epoch_ms();
        let payload = json!({
            "op": "add",
            "account_id": account_id,
            "start_mode": "exact",
            "start_ms": now_ms,
            "unbounded": true,
            "note": "快捷开启持续独享",
        });
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("SetUsageSoloWindow", payload)
            })
            .await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((tone, err_msg)) =
                        parse_action_error(&res, "开启持续独享模式失败。")
                    {
                        panel.set_usage_banner(tone, err_msg, cx);
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.dashboard.ledger = Some(ledger.clone());
                            panel.usage.ledger = ledger;
                        }
                        let msg = format!("已为「{account_label}」开启持续独享（独享直信模式）。");
                        panel.state.push_activity(
                            "开启持续独享",
                            SemanticTone::Success,
                            msg.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    panel.clear_close_notice_if_idle();
                });
            }
        })
        .detach();
    }

    pub(crate) fn close_active_solo_window_action(
        &mut self,
        account_id: String,
        account_label: String,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.action_busy = true;
        cx.notify();
        let dispatcher = self.settings_dispatcher.clone();
        let now_ms = current_epoch_ms();
        let payload = json!({
            "op": "close_active",
            "account_id": account_id,
            "end_ms": now_ms,
        });
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("SetUsageSoloWindow", payload)
            })
            .await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((tone, err_msg)) =
                        parse_action_error(&res, "结束独享并切回拼车失败。")
                    {
                        panel.set_usage_banner(tone, err_msg, cx);
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.dashboard.ledger = Some(ledger.clone());
                            panel.usage.ledger = ledger;
                        }
                        let msg =
                            format!("已结束「{account_label}」当前独享时段并切回拼车估算模式。");
                        panel.state.push_activity(
                            "结束独享时段",
                            SemanticTone::Success,
                            msg.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    panel.clear_close_notice_if_idle();
                });
            }
        })
        .detach();
    }

    pub(crate) fn remove_solo_window_action(&mut self, window_id: String, cx: &mut Context<Self>) {
        if self.usage.is_busy() || self.state.startup_error || window_id.trim().is_empty() {
            return;
        }
        self.usage.action_busy = true;
        if let Some(m) = self.usage.solo_window_modal.as_mut() {
            m.submitting = true;
            m.error = None;
        }
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = window_id.trim().to_string();
        // Contract v1.6 §3 (`deny_unknown_fields`): `remove` accepts ONLY `op` and `id`.
        let payload = json!({
            "op": "remove",
            "id": req_id,
        });

        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("SetUsageSoloWindow", payload)
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some(m) = panel.usage.solo_window_modal.as_mut() {
                        m.submitting = false;
                    }
                    if let Some((tone, err_msg)) = parse_action_error(&res, "删除独享时段失败。")
                    {
                        if let Some(m) = panel.usage.solo_window_modal.as_mut() {
                            m.error = Some(err_msg.clone());
                        }
                        panel.set_usage_banner(tone, err_msg, cx);
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.dashboard.ledger = Some(ledger.clone());
                            panel.usage.ledger = ledger;
                        }
                        panel.set_usage_banner(
                            SemanticTone::Success,
                            "已移除该独享时段，标定拟合将自动更新。",
                            cx,
                        );
                        panel.reload_usage_dashboard(false, cx);
                    }
                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set_usage_active_account_action(&mut self, account_id: String, cx: &mut Context<Self>) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = account_id.clone();
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("SetUsageActiveAccount", json!({ "account_id": req_id }))
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((tone, err_msg)) = parse_action_error(&res, "切换激活账号失败。")
                    {
                        panel.set_usage_banner(tone, err_msg, cx);
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.ledger = ledger;
                        }
                        let msg = if account_id.is_empty() {
                            "已切回未归属状态；后续新会话将标记为未归属。".to_string()
                        } else {
                            format!(
                                "已将「{account_id}」设为当前激活记账账号（仅影响后续新增步骤）。"
                            )
                        };
                        panel.state.push_activity(
                            "切换记账账号",
                            SemanticTone::Success,
                            msg.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    panel.clear_close_notice_if_idle();
                });
            }
        })
        .detach();
    }

    fn delete_usage_account_action(
        &mut self,
        account_id: String,
        account_label: String,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = account_id.clone();
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    dispatcher("DeleteUsageAccount", json!({ "account_id": req_id }))
                })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((tone, err_msg)) =
                        parse_action_error(&res, "删除本地账号档案失败。")
                    {
                        panel.set_usage_banner(tone, err_msg, cx);
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.ledger = ledger;
                        }
                        let msg = format!(
                            "已删除本地账号档案「{account_label} ({account_id})」，关联历史会话已归回未归属。"
                        );
                        panel
                            .state
                            .push_activity("删除账号档案", SemanticTone::Info, msg.clone());
                        panel.set_usage_banner(SemanticTone::Info, msg, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    panel.clear_close_notice_if_idle();
                });
            }
        })
        .detach();
    }

    fn probe_usage_quota_cli_action(
        &mut self,
        account_id: String,
        account_label: String,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.action_busy = true;
        self.set_usage_banner(
            SemanticTone::Info,
            format!("正在对「{account_label}」执行回环断代理负测与受控 CLI 额度探测…"),
            cx,
        );

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = account_id.clone();
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    dispatcher("ProbeUsageQuotaCli", json!({ "account_id": req_id }))
                })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((tone, err_msg)) =
                        parse_action_error(&res, "受控代理 CLI 额度探测未完成。")
                    {
                        let is_auth_err = matches!(
                            &res,
                            Ok(val) if val.pointer("/error/code").and_then(Value::as_str)
                                == Some("QUOTA_CLI_NOT_SIGNED_IN")
                        );
                        panel.usage.last_cli_auth_required = is_auth_err;
                        if is_auth_err {
                            panel.reload_cli_integration(cx);
                        }
                        panel.set_usage_banner(tone, err_msg, cx);
                    } else {
                        panel.usage.last_cli_auth_required = false;
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.ledger = ledger;
                        }
                        panel.reload_cli_integration(cx);
                        let msg = format!(
                            "已完成「{account_label} ({account_id})」受控代理 CLI 额度探测并更新快照。"
                        );
                        panel
                            .state
                            .push_activity("受控额度探测", SemanticTone::Success, msg.clone());
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    panel.clear_close_notice_if_idle();
                });
            }
        })
        .detach();
    }

    fn toggle_capsule_slot(
        &mut self,
        slot_key: &'static str,
        checked: bool,
        cx: &mut Context<Self>,
    ) {
        let mut next = Vec::with_capacity(CAPSULE_SLOT_OPTIONS.len());
        for (key, _) in CAPSULE_SLOT_OPTIONS {
            let keep = if key == slot_key {
                checked
            } else {
                self.usage.overlay_slots.iter().any(|s| s == key)
            };
            if keep {
                next.push(key.to_string());
            }
        }
        self.usage.overlay_slots = next;
        cx.notify();
    }

    fn save_capsule_settings_action(&mut self, cx: &mut Context<Self>) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        let compact_raw = self
            .usage_inputs
            .compact_warn_pct
            .read(cx)
            .value()
            .to_string();
        let ttl_raw = self.usage_inputs.ttl_warn_sec.read(cx).value().to_string();
        let ttl_override_raw = self
            .usage_inputs
            .ttl_override_sec
            .read(cx)
            .value()
            .to_string();
        let probe_interval_raw = self
            .usage_inputs
            .quota_probe_interval_min
            .read(cx)
            .value()
            .to_string();
        let (compact_pct, ttl_sec) = match validate_capsule_thresholds(&compact_raw, &ttl_raw) {
            Ok(pair) => pair,
            Err(err) => {
                self.set_usage_banner(SemanticTone::Danger, err, cx);
                return;
            }
        };
        let ttl_override = match validate_ttl_override_sec(&ttl_override_raw) {
            Ok(v) => v,
            Err(err) => {
                self.set_usage_banner(SemanticTone::Danger, err, cx);
                return;
            }
        };
        let probe_interval_min = match validate_quota_probe_interval_min(&probe_interval_raw) {
            Ok(v) => v,
            Err(err) => {
                self.set_usage_banner(SemanticTone::Danger, err, cx);
                return;
            }
        };

        let overlay_enabled = self.usage.overlay_enabled;
        let quota_auto_cli = self.usage.ledger.quota_auto_cli;
        let mut ordered_slots = Vec::new();
        for (key, _) in CAPSULE_SLOT_OPTIONS {
            if self.usage.overlay_slots.iter().any(|s| s == key) {
                ordered_slots.push(key.to_string());
            }
        }

        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let updates = vec![
            ("usage.overlay_enabled", json!(overlay_enabled)),
            ("usage.overlay_slots", json!(ordered_slots.clone())),
            ("usage.compact_warn_pct", json!(compact_pct)),
            ("usage.ttl_warn_sec", json!(ttl_sec)),
            ("usage.ttl_override_sec", json!(ttl_override)),
            ("usage.quota_auto_cli", json!(quota_auto_cli)),
            ("usage.quota_probe_interval_min", json!(probe_interval_min)),
        ];

        cx.spawn(async move |this, cx| {
            let outcome = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    for (key, value) in updates {
                        let res = dispatcher(
                            "UpdateSettings",
                            json!({ "key": key, "value": value }),
                        );
                        if let Some(err) = parse_action_error(&res, "保存设置失败。") {
                            return Err(err);
                        }
                    }
                    let _ = dispatcher("GetUsageOverlay", json!({}));
                    Ok(())
                })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    match outcome {
                        Ok(()) => {
                            panel.usage.compact_warn_pct = compact_pct;
                            panel.usage.ttl_warn_sec = ttl_sec;
                            panel.usage.ttl_override_sec = ttl_override;
                            panel.usage.quota_probe_interval_min = probe_interval_min;
                            panel.usage.overlay_slots = ordered_slots;
                            let ttl_mode_text = if ttl_override == 0 {
                                "自动拟合".to_string()
                            } else {
                                format!("自定义 {ttl_override}s")
                            };
                            let probe_text = if probe_interval_min == 0 {
                                "关闭".to_string()
                            } else {
                                format!("每 {probe_interval_min}m")
                            };
                            let msg = format!(
                                "已保存后台定时探测与胶囊偏好（定时探测: {probe_text} · 胶囊: {} · 槽位 {} 项 · 压缩预警 {}% · TTL 预警 {}s · TTL 模式 {}）。",
                                if overlay_enabled { "开启" } else { "关闭" },
                                panel.usage.overlay_slots.len(),
                                compact_pct,
                                ttl_sec,
                                ttl_mode_text
                            );
                            panel
                                .state
                                .push_activity("保存胶囊设置", SemanticTone::Success, msg.clone());
                            panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        }
                        Err((tone, err_msg)) => {
                            panel.set_usage_banner(tone, err_msg, cx);
                        }
                    }
                    panel.clear_close_notice_if_idle();
                });
            }
        })
        .detach();
    }

    pub(crate) fn set_usage_quota_solo_claimed_action(
        &mut self,
        snapshot_id: String,
        solo_claimed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() || self.state.startup_error || snapshot_id.trim().is_empty() {
            return;
        }
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = snapshot_id.trim().to_string();
        cx.spawn(async move |this, cx| {
            let reply = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher(
                    "SetUsageQuotaSoloClaimed",
                    json!({
                        "snapshot_id": req_id,
                        "solo_claimed": solo_claimed,
                    }),
                )
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    match parse_action_error(&reply, "更新快照独用标定标记失败。") {
                        Some((tone, msg)) => {
                            panel.set_usage_banner(tone, msg, cx);
                        }
                        None => {
                            if let Ok(val) = reply
                                && let Some(data) = val.get("data")
                                && let Ok(ledger) =
                                    serde_json::from_value::<UsageLedger>(data.clone())
                            {
                                panel.usage.dashboard.ledger = Some(ledger.clone());
                                panel.usage.ledger = ledger;
                            }
                            let label = if solo_claimed {
                                "已将快照标记为独用窗口样本。"
                            } else {
                                "已取消该快照的独用窗口样本标记。"
                            };
                            panel.set_usage_banner(SemanticTone::Success, label, cx);
                        }
                    }
                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn open_reset_usage_ledger_modal(&mut self, cx: &mut Context<Self>) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.reset_ledger_modal = Some(UsageResetLedgerModal {
            clear_quota_snapshots: true,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn submit_reset_usage_ledger_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.usage.reset_ledger_modal.clone() else {
            return;
        };
        if modal.submitting || self.usage.is_busy() || self.state.startup_error {
            return;
        }
        let clear_snaps = modal.clear_quota_snapshots;
        self.usage.action_busy = true;
        if let Some(m) = self.usage.reset_ledger_modal.as_mut() {
            m.submitting = true;
            m.error = None;
        }
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let reply = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    dispatcher(
                        "ResetUsageLedger",
                        json!({
                            "confirm": "RESET_USAGE_LEDGER",
                            "clear_quota_snapshots": clear_snaps,
                        }),
                    )
                })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    match parse_action_error(&reply, "清空并重设记账起点失败。") {
                        Some((_, msg)) => {
                            if let Some(m) = panel.usage.reset_ledger_modal.as_mut() {
                                m.submitting = false;
                                m.error = Some(msg.clone());
                            }
                            panel.set_usage_banner(SemanticTone::Danger, msg, cx);
                        }
                        None => {
                            let mut msg = "用量账本已清空并重设记账起点（账号档案与设置已保留）。".to_string();
                            if let Ok(val) = reply
                                && let Some(data) = val.get("data")
                            {
                                if let Some(backup_dir) =
                                    data.get("backup_dir").and_then(Value::as_str)
                                {
                                    let sessions = data
                                        .get("cleared_sessions")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0);
                                    let steps = data
                                        .get("cleared_steps")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0);
                                    msg = format!(
                                        "已清空 {sessions} 个会话 / {steps} 步并重设记账起点；旧账本已备份至 {backup_dir}。"
                                    );
                                }
                                if let Some(ledger_val) = data.get("ledger")
                                    && let Ok(ledger) =
                                        serde_json::from_value::<UsageLedger>(ledger_val.clone())
                                {
                                    panel.usage.dashboard.ledger = Some(ledger.clone());
                                    panel.usage.ledger = ledger;
                                }
                            }
                            panel.usage.reset_ledger_modal = None;
                            panel.state.push_activity(
                                "重设账本起点",
                                SemanticTone::Warning,
                                msg.clone(),
                            );
                            panel.set_usage_banner(SemanticTone::Success, msg, cx);
                            panel.clear_close_notice_if_idle();
                            panel.reload_usage_dashboard(true, cx);
                            return;
                        }
                    }
                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn add_pricing_override_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usage.is_busy() {
            return;
        }
        let pat = self.usage_inputs.price_pattern.read(cx).value().to_string();
        let inp = self.usage_inputs.price_input.read(cx).value().to_string();
        let cw = self
            .usage_inputs
            .price_cache_write
            .read(cx)
            .value()
            .to_string();
        let cr = self
            .usage_inputs
            .price_cache_read
            .read(cx)
            .value()
            .to_string();
        let out = self.usage_inputs.price_output.read(cx).value().to_string();

        let row = match validate_price_override_row(&pat, &inp, &cw, &cr, &out) {
            Ok(r) => r,
            Err(err) => {
                self.set_usage_banner(SemanticTone::Danger, err, cx);
                return;
            }
        };

        let pattern_label = row.model_pattern.clone();
        if let Some(existing) = self
            .usage
            .ledger
            .pricing_overrides
            .iter_mut()
            .find(|item| item.model_pattern.eq_ignore_ascii_case(&row.model_pattern))
        {
            *existing = row;
        } else {
            self.usage.ledger.pricing_overrides.push(row);
        }

        for field in [
            &self.usage_inputs.price_pattern,
            &self.usage_inputs.price_input,
            &self.usage_inputs.price_cache_write,
            &self.usage_inputs.price_cache_read,
            &self.usage_inputs.price_output,
        ] {
            field.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.set_usage_banner(
            SemanticTone::Info,
            format!("已加入离线价目覆盖项「{pattern_label}」，请点击「保存价目与汇率」写入配置。"),
            cx,
        );
    }

    fn remove_pricing_override_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.usage.is_busy() || index >= self.usage.ledger.pricing_overrides.len() {
            return;
        }
        let removed = self.usage.ledger.pricing_overrides.remove(index);
        self.set_usage_banner(
            SemanticTone::Info,
            format!(
                "已从草稿移除「{}」，点击「保存价目与汇率」写入配置。",
                removed.model_pattern
            ),
            cx,
        );
    }

    fn save_usage_pricing_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        let rate_raw = self.usage_inputs.usd_cny_rate.read(cx).value().to_string();
        let rate = match validate_usd_cny_rate(&rate_raw) {
            Ok(v) => v,
            Err(err) => {
                self.set_usage_banner(SemanticTone::Danger, err, cx);
                return;
            }
        };

        let mut overrides = self.usage.ledger.pricing_overrides.clone();
        let pat = self.usage_inputs.price_pattern.read(cx).value().to_string();
        let inp = self.usage_inputs.price_input.read(cx).value().to_string();
        let cw = self
            .usage_inputs
            .price_cache_write
            .read(cx)
            .value()
            .to_string();
        let cr = self
            .usage_inputs
            .price_cache_read
            .read(cx)
            .value()
            .to_string();
        let out = self.usage_inputs.price_output.read(cx).value().to_string();
        let has_pending_row = [&pat, &inp, &cw, &cr, &out]
            .iter()
            .any(|s| !s.trim().is_empty());

        if has_pending_row {
            match validate_price_override_row(&pat, &inp, &cw, &cr, &out) {
                Ok(pending) => {
                    if let Some(existing) = overrides
                        .iter_mut()
                        .find(|i| i.model_pattern.eq_ignore_ascii_case(&pending.model_pattern))
                    {
                        *existing = pending;
                    } else {
                        overrides.push(pending);
                    }
                    for field in [
                        &self.usage_inputs.price_pattern,
                        &self.usage_inputs.price_input,
                        &self.usage_inputs.price_cache_write,
                        &self.usage_inputs.price_cache_read,
                        &self.usage_inputs.price_output,
                    ] {
                        field.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                }
                Err(err) => {
                    self.set_usage_banner(SemanticTone::Danger, err, cx);
                    return;
                }
            }
        }

        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let count = overrides.len();
        let payload = json!({
            "usd_cny_rate": rate,
            "overrides": overrides,
        });
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || { dispatcher("SaveUsagePricing", payload) })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((tone, err_msg)) =
                        parse_action_error(&res, "保存离线价目与汇率失败。")
                    {
                        panel.set_usage_banner(tone, err_msg, cx);
                    } else {
                        if let Ok(val) = &res
                            && let Some(ledger) = parse_returned_ledger(val)
                        {
                            panel.usage.ledger = ledger;
                        }
                        let msg = format!(
                            "已保存离线静态汇率（1 USD = {rate:.2} CNY）与 {count} 条模型价目覆盖（纯本地折算）。"
                        );
                        panel
                            .state
                            .push_activity("保存离线价目", SemanticTone::Success, msg.clone());
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    panel.clear_close_notice_if_idle();
                });
            }
        })
        .detach();
    }

    fn rebuild_usage_index_from_settings(&mut self, cx: &mut Context<Self>) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.action_busy = true;
        self.set_usage_banner(
            SemanticTone::Info,
            "正在后台重建本地只读用量索引，请稍候…",
            cx,
        );

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("RebuildUsageIndex", json!({}))
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((tone, err_msg)) = parse_action_error(&res, "重建用量索引失败。")
                    {
                        panel.set_usage_banner(tone, err_msg, cx);
                        panel.clear_close_notice_if_idle();
                    } else {
                        let summary = res
                            .ok()
                            .and_then(|v| {
                                let d = v.get("data")?;
                                let sessions = d.get("indexed_sessions")?.as_u64()?;
                                let ms = d.get("duration_ms")?.as_u64()?;
                                Some(format!(
                                    "已重建本地用量索引（共 {sessions} 个会话 · 耗时 {ms} ms）。"
                                ))
                            })
                            .unwrap_or_else(|| "已重建本地用量索引。".to_string());
                        panel.state.push_activity(
                            "重建用量索引",
                            SemanticTone::Success,
                            summary.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, summary, cx);
                        panel.clear_close_notice_if_idle();
                        panel.reload_usage_dashboard(true, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn export_usage_redacted_action(&mut self, format: &'static str, cx: &mut Context<Self>) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.action_busy = true;
        self.set_usage_banner(
            SemanticTone::Info,
            format!(
                "正在导出脱敏 {} 用量报表（不含任何对话正文与凭据）…",
                format.to_uppercase()
            ),
            cx,
        );

        let dispatcher = self.settings_dispatcher.clone();
        let range = self.usage.filters.range.clone();
        let account_id = self.usage.filters.account_id.clone();
        let root = self.root.clone();
        let payload = if account_id.trim().is_empty() {
            json!({ "format": format, "range": range })
        } else {
            json!({ "format": format, "range": range, "account_id": account_id })
        };

        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("ExportUsage", payload)
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some((tone, err_msg)) =
                        parse_action_error(&res, "导出脱敏用量数据失败。")
                    {
                        panel.set_usage_banner(tone, err_msg, cx);
                    } else if let Ok(val) = &res {
                        let raw_path = val
                            .pointer("/data/path")
                            .and_then(Value::as_str)
                            .unwrap_or("data/usage/exports");
                        let rows = val
                            .pointer("/data/rows")
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        let safe_rel = to_project_relative(raw_path, root.as_deref());
                        panel.usage.last_export_path = Some(safe_rel.clone());
                        let msg = format!(
                            "已导出脱敏 {}（{} 行，零正文/零凭据）：{}",
                            format.to_uppercase(),
                            rows,
                            safe_rel
                        );
                        panel.state.push_activity(
                            "导出脱敏用量",
                            SemanticTone::Success,
                            msg.clone(),
                        );
                        panel.set_usage_banner(SemanticTone::Success, msg, cx);
                    }
                    panel.clear_close_notice_if_idle();
                });
            }
        })
        .detach();
    }

    fn render_single_account_card(
        &self,
        account: &UsageAccountSummary,
        active_id: &str,
        usd_cny_rate: f64,
        busy: bool,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono = cx.theme().mono_font_family.clone();
        let is_active = !active_id.is_empty() && account.id == active_id;
        let acct_id = account.id.clone();
        let acct_label = if account.label.trim().is_empty() {
            account.id.clone()
        } else {
            account.label.clone()
        };
        let cny_est = account.attributed_cost_usd_est * usd_cny_rate;

        let family_block: Option<AnyElement> = (account.is_family_pool
            || account.is_currently_solo
            || !account.family_share_models.is_empty())
        .then(|| {
            let models_for_formula = |fid: &str| -> Vec<&UsageCalibrationEstimate> {
                account
                    .family_share_models
                    .iter()
                    .filter(|m| m.formula_id == fid)
                    .collect()
            };
            let has_formula = |fid: &str| -> bool {
                fid == "builtin_default" || !models_for_formula(fid).is_empty()
            };
            let track_a_id = if has_formula("manual_reference") {
                "manual_reference"
            } else {
                "builtin_default"
            };
            let default_formula = if has_formula("solo_window_calibrated") {
                "solo_window_calibrated"
            } else if has_formula("solo_5h_derived_weekly") {
                "solo_5h_derived_weekly"
            } else {
                track_a_id
            };
            let mut formula_tabs: Vec<(&'static str, &'static str)> = vec![(
                track_a_id,
                if track_a_id == "manual_reference" {
                    "参考周池（手动）"
                } else {
                    "参考周池（默认）"
                },
            )];
            formula_tabs.push(("solo_window_calibrated", "本账号独享反推"));
            if has_formula("solo_5h_derived_weekly") {
                formula_tabs.push(("solo_5h_derived_weekly", "本账号 5h 推演周池"));
            }
            let ref_pool_usd = account.effective_manual_weekly_pool_usd;
            let ref_pool_tag = if account.manual_weekly_pool_usd.is_some() {
                format!("手动周池参考 ${ref_pool_usd:.0}")
            } else {
                format!("默认周池参考 ${ref_pool_usd:.0}")
            };
            let selected_formula = if self.usage.session_only_calibration.contains(&acct_id) {
                "solo_5h_derived_weekly".into()
            } else {
                self.usage.selected_calibration_formula.get(&acct_id)
                    .map(String::as_str).unwrap_or(default_formula).to_string()
            };

            let effective_formula = if has_formula(&selected_formula) {
                selected_formula.clone()
            } else {
                default_formula.to_string()
            };

            let acct_for_tabs = acct_id.clone();
            let switcher_row = h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .flex_wrap()
                .child(
                    h_flex()
                        .id(SharedString::from(format!("usage-calib-tabs-{acct_id}")))
                        .p(px(2.))
                        .gap(px(2.))
                        .rounded(px(6.))
                        .bg(palette.surface_subtle)
                        .border_1()
                        .border_color(palette.hairline)
                        .children(formula_tabs.into_iter().map(|(fid, flabel)| {
                            let available = has_formula(fid);
                            let selected = effective_formula == fid;
                            let aid = acct_for_tabs.clone();
                            let fid_owned = fid.to_string();
                            Button::new(SharedString::from(format!(
                                "btn-usage-calib-{acct_id}-{fid}"
                            )))
                            .accessibility_id(SharedString::from(format!(
                                "usage.account.{acct_id}.calibration.{fid}"
                            )))
                            .label(flabel)
                            .selected(selected)
                            .toggled(selected)
                            .disabled(!available || busy)
                            .ghost()
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(5.))
                            .when(selected, |b| {
                                b.bg(palette.accent_soft)
                                    .border_1()
                                    .border_color(palette.accent)
                                    .text_color(palette.accent_text)
                            })
                            .when(!available, |b| b.text_color(palette.text_disabled))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if fid_owned == "solo_5h_derived_weekly" {
                                    this.usage.session_only_calibration.insert(aid.clone());
                                } else {
                                    this.usage.session_only_calibration.remove(&aid);
                                    this.usage.selected_calibration_formula.insert(aid.clone(), fid_owned.clone());
                                    this.queue_ui_preferences_save(cx);
                                }
                                cx.notify();
                            }))
                        })),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(palette.text_muted)
                        .child(if !has_formula("solo_window_calibrated") {
                            format!("{ref_pool_tag} · 登记本账号独享时段后自动生成反推周池")
                        } else {
                            format!("{ref_pool_tag} · 已启用本账号独享反推轨")
                        }),
                );

            let mut active_models = models_for_formula(&effective_formula);
            if effective_formula == "solo_window_calibrated"
                && !active_models
                    .iter()
                    .any(|m| m.window.eq_ignore_ascii_case("weekly"))
            {
                active_models.extend(models_for_formula("solo_5h_derived_weekly"));
            }
            let rows_el: AnyElement = if !active_models.is_empty() {
                let mut rows = Vec::with_capacity(active_models.len());
                for m in &active_models {
                    let share = resolve_display_family_share(account, m);
                    let row_budget = if share.budget_pct.is_finite() && share.budget_pct > 0.0 {
                        share.budget_pct
                    } else {
                        account.share_budget_pct
                    };
                    let win_key = if m.window.eq_ignore_ascii_case("weekly") {
                        "weekly"
                    } else {
                        "5h"
                    };
                    let bucket_opt = (!m.bucket.trim().is_empty()).then_some(m.bucket.as_str());
                    rows.push(
                        v_flex()
                            .w_full()
                            .gap(px(2.))
                            .child(render_family_share_window_row(
                                &acct_id,
                                win_key,
                                bucket_opt,
                                row_budget,
                                &share,
                                Some(m),
                                palette,
                                mono.clone(),
                            ))
                            .when(m.contamination_warning, |col| {
                                col.child(
                                    h_flex()
                                        .id(SharedString::from(format!(
                                            "usage-calib-contamination-{acct_id}-{win_key}"
                                        )))
                                        .role(Role::Alert)
                                        .test_support()
                                        .self_start()
                                        .px(px(6.))
                                        .py(px(1.))
                                        .gap(px(4.))
                                        .rounded(px(4.))
                                        .bg(palette.warning_bg)
                                        .items_center()
                                        .child(
                                            Icon::new(LucideIcon::TriangleAlert)
                                                .size(px(11.))
                                                .text_color(palette.warning_fg),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.warning_fg)
                                                .child("已排除异常样本"),
                                        ),
                                )
                            }),
                    );
                }
                let group_aria = if account.is_currently_solo {
                    format!("独享直信额度窗口（共 {} 个窗口）", rows.len())
                } else if !account.is_family_pool {
                    format!("本账号额度与反推窗口（共 {} 个窗口）", rows.len())
                } else {
                    format!("家庭共享池份额估算（共 {} 个窗口）", rows.len())
                };
                v_flex()
                    .id(SharedString::from(format!("usage-family-bar-{acct_id}")))
                    .accessibility_id(SharedString::from(format!(
                        "usage.account.{acct_id}.family_share"
                    )))
                    .role(Role::Group)
                    .aria_label(group_aria)
                    .test_support()
                    .w_full()
                    .gap(px(5.))
                    .children(rows)
                    .into_any_element()
            } else {
                let shares = account.resolved_family_shares();
                if shares.is_empty() {
                    let waiting_line = format!(
                        "待获取 ≥2 次同窗口官方快照后推算个人份额 — / {:.1}%",
                        account.share_budget_pct
                    );
                    v_flex()
                        .id(SharedString::from(format!("usage-family-bar-{acct_id}")))
                        .accessibility_id(SharedString::from(format!(
                            "usage.account.{acct_id}.family_share"
                        )))
                        .role(Role::Group)
                        .aria_label(waiting_line.clone())
                        .test_support()
                        .w_full()
                        .px(px(12.))
                        .py(px(7.))
                        .gap(px(4.))
                        .rounded(px(8.))
                        .bg(palette.surface_subtle)
                        .border_1()
                        .border_color(palette.hairline)
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_secondary)
                                        .child(waiting_line),
                                )
                                .child(render_precision_tag("estimated", palette)),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(5.))
                                .rounded(px(999.))
                                .bg(palette.hairline),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(palette.text_secondary)
                                .child("后台定时或点击「立即探测」获取同周期 ≥2 次官方快照后自动推算。"),
                        )
                        .into_any_element()
                } else {
                    let mut rows = Vec::with_capacity(shares.len());
                    for (win_key, bucket_opt, share) in shares {
                        let mut owned_share = share.clone();
                        if account.is_currently_solo {
                            enforce_exact_solo_share(&mut owned_share, account.share_budget_pct);
                        }
                        rows.push(render_family_share_window_row(
                            &acct_id,
                            win_key,
                            bucket_opt,
                            account.share_budget_pct,
                            &owned_share,
                            None,
                            palette,
                            mono.clone(),
                        ));
                    }
                    let group_aria = if account.is_currently_solo {
                        format!("独享直信额度窗口（共 {} 个窗口）", rows.len())
                    } else if !account.is_family_pool {
                        format!("本账号额度与反推窗口（共 {} 个窗口）", rows.len())
                    } else {
                        format!("家庭共享池份额估算（共 {} 个窗口）", rows.len())
                    };
                    v_flex()
                        .id(SharedString::from(format!("usage-family-bar-{acct_id}")))
                        .accessibility_id(SharedString::from(format!(
                            "usage.account.{acct_id}.family_share"
                        )))
                        .role(Role::Group)
                        .aria_label(group_aria)
                        .test_support()
                        .w_full()
                        .gap(px(5.))
                        .children(rows)
                        .into_any_element()
                }
            };

            v_flex()
                .w_full()
                .gap(px(5.))
                .child(switcher_row)
                .child(rows_el)
                .into_any_element()
        });

        let id_for_activate = acct_id.clone();
        let id_for_bind = acct_id.clone();
        let label_for_bind = acct_label.clone();
        let id_for_solo_toggle = acct_id.clone();
        let label_for_solo_toggle = acct_label.clone();
        let is_currently_solo = account.is_currently_solo;
        let has_solo_anomalies = !account.solo_anomalies.is_empty();
        let solo_anomalies_banner = has_solo_anomalies.then(|| {
            let alerts = &account.solo_anomalies;
            v_flex()
                .id(SharedString::from(format!("usage-solo-anomalies-{acct_id}")))
                .accessibility_id(SharedString::from(format!(
                    "usage.account.{acct_id}.solo_anomalies"
                )))
                .role(Role::Alert)
                .aria_label(format!("检测到 {} 条独享期异常扣额", alerts.len()))
                .test_support()
                .w_full()
                .px(px(10.))
                .py(px(7.))
                .gap(px(4.))
                .rounded(px(6.))
                .bg(palette.warning_bg)
                .border_1()
                .border_color(palette.warning_border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            Icon::new(LucideIcon::TriangleAlert)
                                .size(px(13.))
                                .text_color(palette.warning_fg)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.warning_fg)
                                .child(format!(
                                    "检测到 {} 次独享期间异常扣额（疑有他人并发使用，已自动从反推标定中剔除）",
                                    alerts.len()
                                )),
                        ),
                )
                .children(alerts.iter().take(3).map(|a| {
                    div()
                        .font_family(mono.clone())
                        .text_size(px(10.5))
                        .text_color(palette.danger_fg)
                        .child(format!(
                            "{} – {} · {}/{} 官方扣 {:.1}% · 本地 ${:.2} · {}",
                            format_utc8_datetime_compact(a.start_ms),
                            format_utc8_datetime_compact(a.end_ms),
                            a.bucket,
                            a.window,
                            a.quota_drop_pct,
                            a.local_cost_usd,
                            a.message
                        ))
                }))
        });

        let account_for_solo = account.clone();
        let id_for_probe = acct_id.clone();
        let label_for_probe = acct_label.clone();
        let account_for_edit = account.clone();
        let id_for_delete = acct_id.clone();
        let label_for_delete = acct_label.clone();

        let fp_short = fingerprint_short_display(&account.auto_match_fingerprint);
        let fp_bound = !account.auto_match_fingerprint.trim().is_empty() && fp_short != "未绑定";
        let fp_matched_current = fp_bound
            && self.usage.ledger.detected_fingerprint.as_deref()
                == Some(account.auto_match_fingerprint.as_str());

        let fp_badge = if fp_bound {
            let fp_text = format!("指纹 {fp_short}");
            div()
                .id(SharedString::from(format!("usage-fp-badge-{acct_id}")))
                .accessibility_id(SharedString::from(format!(
                    "usage.account.{acct_id}.fp_badge"
                )))
                .role(Role::Status)
                .aria_label(fp_text.clone())
                .test_support()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(palette.accent_soft)
                .border_1()
                .border_color(palette.info_border)
                .font_family(mono.clone())
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.accent_text)
                .child(fp_text)
                .into_any_element()
        } else {
            div()
                .id(SharedString::from(format!("usage-fp-badge-{acct_id}")))
                .accessibility_id(SharedString::from(format!(
                    "usage.account.{acct_id}.fp_badge"
                )))
                .role(Role::Status)
                .aria_label("指纹 未绑定")
                .test_support()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(palette.surface_subtle)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(11.))
                .text_color(palette.text_muted)
                .child("未绑定")
                .into_any_element()
        };

        let show_auto_probe_strip = is_active || fp_matched_current;
        let auto_probe_strip = show_auto_probe_strip.then(|| {
            let (tone, text) = format_auto_probe_status_summary(
                self.usage.ledger.auto_probe_status.as_ref(),
                self.usage.ledger.quota_auto_cli,
                self.usage.quota_probe_interval_min,
                current_epoch_ms(),
            );
            let fg = match tone {
                SemanticTone::Success => palette.success_fg,
                SemanticTone::Warning => palette.warning_fg,
                SemanticTone::Danger => palette.danger_fg,
                SemanticTone::Info => palette.info_fg,
                SemanticTone::Neutral => palette.text_muted,
            };
            h_flex()
                .id(SharedString::from(format!(
                    "usage-auto-probe-status-{acct_id}"
                )))
                .accessibility_id(SharedString::from(format!(
                    "usage.account.{acct_id}.auto_probe_status"
                )))
                .role(Role::Status)
                .aria_label(text.clone())
                .test_support()
                .w_full()
                .px(px(6.))
                .py(px(2.))
                .gap(px(5.))
                .rounded(px(4.))
                .bg(palette.surface_subtle)
                .items_center()
                .child(div().size(px(5.)).rounded(px(999.)).bg(fg).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(mono.clone())
                        .text_size(px(10.5))
                        .text_color(fg)
                        .child(text),
                )
        });

        v_flex()
            .id(SharedString::from(format!("usage-account-card-{acct_id}")))
            .role(Role::Region)
            .aria_label(format!("账号档案 {acct_label}"))
            .test_support()
            .w_full()
            .px(px(14.))
            .py(px(9.))
            .gap(px(6.))
            .rounded(px(8.))
            .bg(palette.surface)
            .border_1()
            .border_color(if is_active {
                palette.success_border
            } else {
                palette.hairline
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(5.))
                            .flex_wrap()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(acct_label),
                            )
                            .child(Self::render_status_badge(
                                SharedString::from(format!("usage-tier-badge-{acct_id}")),
                                if account.tier == "ultra" {
                                    SemanticTone::Info
                                } else {
                                    SemanticTone::Neutral
                                },
                                if account.is_family_pool {
                                    format!("{} 家庭池", tier_badge_text(&account.tier))
                                } else {
                                    format!("{} 独享", tier_badge_text(&account.tier))
                                },
                                palette,
                            ))
                            .when(is_active, |this| {
                                this.child(Self::render_status_badge(
                                    SharedString::from(format!("usage-active-badge-{acct_id}")),
                                    SemanticTone::Success,
                                    "当前账号",
                                    palette,
                                ))
                            })
                            .when(is_currently_solo, |this| {
                                this.child(Self::render_status_badge(
                                    SharedString::from(format!(
                                        "usage-solo-direct-badge-{acct_id}"
                                    )),
                                    SemanticTone::Success,
                                    "独享直信模式",
                                    palette,
                                ))
                            })
                            .child(fp_badge)
                            .when(fp_matched_current, |this| {
                                this.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "usage-fp-matched-badge-{acct_id}"
                                        )))
                                        .accessibility_id(SharedString::from(format!(
                                            "usage.account.{acct_id}.fp_matched"
                                        )))
                                        .role(Role::Status)
                                        .aria_label("已关联本机登录")
                                        .test_support()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(palette.success_bg)
                                        .text_size(px(10.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.success_fg)
                                        .child("已关联"),
                                )
                            })
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(palette.text_muted)
                                    .child(format!(
                                        "{} · ${:.2}/¥{:.0}",
                                        fmt_tokens_compact(account.attributed_tokens_total),
                                        account.attributed_cost_usd_est,
                                        cny_est
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.))
                            .flex_shrink_0()
                            .child(usage_btn(
                                SharedString::from(format!("btn-usage-activate-{acct_id}")),
                                SharedString::from(format!("usage.account.{acct_id}.activate")),
                                if is_active { "已激活" } else { "激活" },
                                PanelBtnStyle::Ghost,
                                !busy && !is_active,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.set_usage_active_account_action(
                                        id_for_activate.clone(),
                                        cx,
                                    );
                                }),
                            ))
                            .child(usage_btn(
                                SharedString::from(format!("btn-usage-account-bind-{acct_id}")),
                                SharedString::from(format!("usage.account.{acct_id}.bind_current")),
                                "绑定",
                                PanelBtnStyle::Secondary,
                                !busy,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.bind_usage_current_account_action(
                                        id_for_bind.clone(),
                                        label_for_bind.clone(),
                                        false,
                                        cx,
                                    );
                                }),
                            ))
                            .child(usage_btn(
                                SharedString::from(format!("btn-usage-probe-{acct_id}")),
                                SharedString::from(format!("usage.account.{acct_id}.probe_cli")),
                                "立即探测",
                                PanelBtnStyle::Primary,
                                !busy,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.probe_usage_quota_cli_action(
                                        id_for_probe.clone(),
                                        label_for_probe.clone(),
                                        cx,
                                    );
                                }),
                            ))
                            .when(account.is_family_pool || is_currently_solo, |this| {
                                let label = if is_currently_solo {
                                    "结束独享切回拼车"
                                } else {
                                    "开启持续独享"
                                };
                                let aid = id_for_solo_toggle.clone();
                                let alabel = label_for_solo_toggle.clone();
                                this.child(usage_btn(
                                    SharedString::from(format!("btn-usage-solo-toggle-{acct_id}")),
                                    SharedString::from(format!(
                                        "usage.account.{acct_id}.solo_toggle"
                                    )),
                                    label,
                                    if is_currently_solo {
                                        PanelBtnStyle::Secondary
                                    } else {
                                        PanelBtnStyle::Ghost
                                    },
                                    !busy,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        if is_currently_solo {
                                            this.close_active_solo_window_action(
                                                aid.clone(),
                                                alabel.clone(),
                                                cx,
                                            );
                                        } else {
                                            this.start_ongoing_solo_window_action(
                                                aid.clone(),
                                                alabel.clone(),
                                                cx,
                                            );
                                        }
                                    }),
                                ))
                            })
                            .child(usage_btn(
                                SharedString::from(format!("btn-usage-solo-window-{acct_id}")),
                                SharedString::from(format!("usage.account.{acct_id}.solo_window")),
                                "独享时段",
                                PanelBtnStyle::Secondary,
                                !busy,
                                palette,
                                cx.listener(move |this, _, window, cx| {
                                    this.open_solo_window_modal(
                                        account_for_solo.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                            ))
                            .child(usage_btn(
                                SharedString::from(format!("btn-usage-edit-{acct_id}")),
                                SharedString::from(format!("usage.account.{acct_id}.edit")),
                                "编辑",
                                PanelBtnStyle::Secondary,
                                !busy,
                                palette,
                                cx.listener(move |this, _, window, cx| {
                                    this.open_edit_usage_account_modal(
                                        account_for_edit.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                            ))
                            .child(usage_btn(
                                SharedString::from(format!("btn-usage-delete-{acct_id}")),
                                SharedString::from(format!("usage.account.{acct_id}.delete")),
                                "删除",
                                PanelBtnStyle::Danger,
                                !busy,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.delete_usage_account_action(
                                        id_for_delete.clone(),
                                        label_for_delete.clone(),
                                        cx,
                                    );
                                }),
                            )),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .border_t_1()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        h_flex()
                            .w_full()
                            .items_stretch()
                            .border_b_1()
                            .border_color(palette.hairline)
                            .child(render_quota_gauge_box(
                                &format!("usage-quota-gemini-5h-{acct_id}"),
                                format!("usage.account.{acct_id}.quota.gemini_5h"),
                                "Gemini",
                                false,
                                "5h",
                                account.resolved_quota("gemini", "5h"),
                                palette,
                                mono.clone(),
                            ))
                            .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
                            .child(render_quota_gauge_box(
                                &format!("usage-quota-gemini-weekly-{acct_id}"),
                                format!("usage.account.{acct_id}.quota.gemini_weekly"),
                                "Gemini",
                                false,
                                "周",
                                account.resolved_quota("gemini", "weekly"),
                                palette,
                                mono.clone(),
                            )),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_stretch()
                            .child(render_quota_gauge_box(
                                &format!("usage-quota-3p-5h-{acct_id}"),
                                format!("usage.account.{acct_id}.quota.3p_5h"),
                                "3P 模型",
                                true,
                                "5h",
                                account.resolved_quota("3p", "5h"),
                                palette,
                                mono.clone(),
                            ))
                            .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
                            .child(render_quota_gauge_box(
                                &format!("usage-quota-3p-weekly-{acct_id}"),
                                format!("usage.account.{acct_id}.quota.3p_weekly"),
                                "3P 模型",
                                true,
                                "周",
                                account.resolved_quota("3p", "weekly"),
                                palette,
                                mono,
                            )),
                    ),
            )
            .when_some(solo_anomalies_banner, |this, strip| this.child(strip))
            .when_some(auto_probe_strip, |this, strip| this.child(strip))
            .when_some(family_block, |this, block| this.child(block))
    }

    pub(crate) fn render_usage_accounts_section(
        &mut self,
        palette: PanelPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_usage_settings_inputs_if_needed(window, cx);

        let mono = cx.theme().mono_font_family.clone();
        let busy = self.usage.is_busy() || self.state.startup_error;
        let accounts = self.usage.ledger.accounts.clone();
        let active_id = self.usage.ledger.active_account_id.clone();
        let detected_fp = self.usage.ledger.detected_fingerprint.clone();
        let unclaimed_fps = self.usage.ledger.unclaimed_fingerprints.clone();
        let unattr_sessions = self.usage.ledger.unattributed_sessions;
        let unattr_tokens = self.usage.ledger.unattributed_tokens;
        let usd_cny_rate = self.usage.ledger.usd_cny_rate;
        let overlay_enabled = self.usage.overlay_enabled;
        let quota_auto_cli = self.usage.ledger.quota_auto_cli;
        let active_slots = self.usage.overlay_slots.clone();
        let pricing_overrides = self.usage.ledger.pricing_overrides.clone();
        let last_export_path = self.usage.last_export_path.clone();

        let show_cli_auth_guide = self.usage.last_cli_auth_required
            || self
                .cli_integration
                .as_ref()
                .is_some_and(|c| c.cli_auth_state == "not_signed_in");
        let cli_auth_guide = show_cli_auth_guide.then(|| {
            let login_cmd = self
                .cli_integration
                .as_ref()
                .map(|c| c.login_command.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "\"ag-cli.exe\" --ag-no-server login --no-browser".to_string());
            let pebrel_cmd = self
                .cli_integration
                .as_ref()
                .map(|c| c.pebrel_command.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "\"ag-cli.exe\"".to_string());
            let login_copy = login_cmd.clone();
            let pebrel_copy = pebrel_cmd.clone();
            v_flex()
                .id("usage-cli-auth-guide")
                .accessibility_id("usage.accounts.cli_auth_guide")
                .role(Role::Alert)
                .aria_label("便携 CLI 尚未完成授权引导")
                .test_support()
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .gap(px(6.))
                .rounded(px(6.))
                .bg(palette.warning_bg)
                .border_1()
                .border_color(palette.warning_border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    Icon::new(LucideIcon::TriangleAlert)
                                        .size(px(14.))
                                        .text_color(palette.warning_fg)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.warning_fg)
                                        .child("便携 CLI 尚未授权（桌面端与命令行凭据相互独立，首次需在受控代理下授权一次）"),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .flex_shrink_0()
                                .child(usage_btn(
                                    "btn-usage-cli-copy-login",
                                    "usage.accounts.cli_auth.copy_login",
                                    "复制登录命令",
                                    PanelBtnStyle::Primary,
                                    true,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.copy_cli_snippet(
                                            login_copy.clone(),
                                            "CLI 登录命令",
                                            cx,
                                        );
                                    }),
                                ))
                                .child(usage_btn(
                                    "btn-usage-cli-copy-pebrel",
                                    "usage.accounts.cli_auth.copy_pebrel",
                                    "复制 Pebrel 入口",
                                    PanelBtnStyle::Secondary,
                                    true,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.copy_cli_snippet(
                                            pebrel_copy.clone(),
                                            "Pebrel 入口命令",
                                            cx,
                                        );
                                    }),
                                )),
                        ),
                )
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(11.))
                        .text_color(palette.text_primary)
                        .child(format!("授权命令：{login_cmd}")),
                )
                .when_some(self.cli_copied_notice.as_ref(), |this, notice| {
                    this.child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.success_fg)
                            .child(notice.clone()),
                    )
                })
        });

        let unclaimed_banner = (!unclaimed_fps.is_empty()).then(|| {
            let count = unclaimed_fps.len();
            let has_accounts = !accounts.is_empty();
            v_flex()
                .id("usage-unclaimed-fingerprints-banner")
                .accessibility_id("usage.accounts.unclaimed_banner")
                .role(Role::Region)
                .aria_label(format!("发现 {count} 个待认领登录指纹"))
                .test_support()
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .gap(px(8.))
                .rounded(px(6.))
                .bg(palette.warning_bg)
                .border_1()
                .border_color(palette.warning_border)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Icon::new(LucideIcon::TriangleAlert)
                                .size(px(14.))
                                .text_color(palette.warning_fg)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.warning_fg)
                                .child(format!(
                                    "检测到 {count} 个未认领的 Antigravity 登录指纹（仅显示 8 位哈希短码，不含邮箱原文），可合并到既有账号或新建档案认领："
                                )),
                        ),
                )
                .children(unclaimed_fps.iter().enumerate().map(|(idx, fp)| {
                    let code = unclaimed_short_code(fp);
                    let is_current = detected_fp.as_deref() == Some(fp.fp_hash.as_str());
                    let fp_for_merge = fp.clone();
                    let fp_hash_for_create = fp.fp_hash.clone();
                    let stats_text = format!(
                        "{} 步 · {} Token",
                        fp.steps_count,
                        fmt_tokens_compact(fp.total_tokens)
                    );
                    h_flex()
                        .id(("usage-unclaimed-fp-row", idx))
                        .w_full()
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(palette.warning_border.opacity(0.5))
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.))
                                .flex_wrap()
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(palette.text_primary)
                                        .child(format!("短码 {code}")),
                                )
                                .when(is_current, |row| {
                                    row.child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .bg(palette.success_bg)
                                            .border_1()
                                            .border_color(palette.success_border)
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.success_fg)
                                            .child("当前登录"),
                                    )
                                })
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(11.5))
                                        .text_color(palette.text_secondary)
                                        .child(stats_text),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .flex_wrap()
                                .child(usage_btn(
                                    SharedString::from(format!(
                                        "btn-usage-unclaimed-merge-{code}"
                                    )),
                                    SharedString::from(format!("usage.unclaimed.{code}.merge")),
                                    "认领/合并到已有账号",
                                    PanelBtnStyle::Secondary,
                                    !busy && has_accounts,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.open_claim_fingerprint_modal(
                                            fp_for_merge.clone(),
                                            cx,
                                        );
                                    }),
                                ))
                                .child(usage_btn(
                                    SharedString::from(format!(
                                        "btn-usage-unclaimed-create-{code}"
                                    )),
                                    SharedString::from(format!("usage.unclaimed.{code}.create")),
                                    "新建账号认领",
                                    PanelBtnStyle::Primary,
                                    !busy,
                                    palette,
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_add_account_modal_with_fingerprint(
                                            fp_hash_for_create.clone(),
                                            window,
                                            cx,
                                        );
                                    }),
                                )),
                        )
                }))
        });

        // 1. Open matte Accounts & 3-Person Family Share Section (no nested outer box)
        let active_name = if active_id.is_empty() {
            "未归属".to_string()
        } else {
            accounts
                .iter()
                .find(|a| a.id == active_id)
                .map(|a| {
                    if a.label.trim().is_empty() {
                        a.id.clone()
                    } else {
                        a.label.clone()
                    }
                })
                .unwrap_or_else(|| active_id.clone())
        };
        let summary_rail = h_flex()
            .w_full()
            .pb(px(8.))
            .border_b_1()
            .border_color(palette.hairline)
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(14.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette.text_muted)
                                    .child("当前账号"),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(active_name),
                            ),
                    )
                    .child(div().w(px(1.)).h(px(24.)).bg(palette.hairline))
                    .child(
                        v_flex()
                            .id("usage-unattributed-pill")
                            .test_support()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette.text_muted)
                                    .child("未归属会话"),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if unattr_sessions > 0 {
                                        palette.warning_fg
                                    } else {
                                        palette.text_secondary
                                    })
                                    .child(format!(
                                        "{unattr_sessions} 个 · {}",
                                        fmt_tokens_compact(unattr_tokens)
                                    )),
                            ),
                    )
                    .child(div().w(px(1.)).h(px(24.)).bg(palette.hairline))
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette.text_muted)
                                    .child("待认领指纹"),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if unclaimed_fps.is_empty() {
                                        palette.text_secondary
                                    } else {
                                        palette.warning_fg
                                    })
                                    .child(format!("{} 个", unclaimed_fps.len())),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .when(!active_id.is_empty(), |this| {
                        this.child(usage_btn(
                            "btn-usage-clear-active-account",
                            "usage.accounts.clear_active",
                            "切回未归属",
                            PanelBtnStyle::Ghost,
                            !busy,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.set_usage_active_account_action(String::new(), cx);
                            }),
                        ))
                    })
                    .child(usage_btn(
                        "btn-usage-accounts-batch-assign",
                        "usage.accounts.batch_assign",
                        "批量补标",
                        PanelBtnStyle::Secondary,
                        !busy && !accounts.is_empty(),
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.open_batch_assign_modal(None, window, cx);
                        }),
                    ))
                    .child(usage_btn(
                        "btn-usage-add-account",
                        "usage.accounts.add",
                        "新增账号",
                        PanelBtnStyle::Primary,
                        !busy,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.open_add_usage_account_modal(window, cx);
                        }),
                    )),
            );

        let accounts_section = v_flex()
            .id("usage-accounts-section")
            .role(Role::Region)
            .aria_label("本地零凭据账号档案与家庭共享池")
            .test_support()
            .w_full()
            .gap(px(8.))
            .child(summary_rail)
            .when_some(cli_auth_guide, |this, guide| this.child(guide))
            .when_some(unclaimed_banner, |this, banner| this.child(banner))
            .child(if accounts.is_empty() {
                v_flex()
                    .id("usage-accounts-empty")
                    .role(Role::Status)
                    .aria_label("尚未登记本地账号档案")
                    .test_support()
                    .w_full()
                    .p(px(14.))
                    .gap(px(4.))
                    .rounded(px(8.))
                    .bg(palette.surface)
                    .border_1()
                    .border_color(palette.hairline)
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("尚未登记本地账号档案（当前会话均归入「未归属」）"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(palette.text_secondary)
                            .child("点击右上角「新增账号」可创建 Pro 独享或 Ultra 三人家庭组（33.3% 预算上限）档案。"),
                    )
                    .into_any_element()
            } else {
                let mut account_cards = Vec::with_capacity(accounts.len());
                for acc in &accounts {
                    account_cards.push(
                        self.render_single_account_card(
                            acc,
                            &active_id,
                            usd_cny_rate,
                            busy,
                            palette,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .children(account_cards)
                    .into_any_element()
            });

        // 2. App In-Window Capsule 6-Slot Checkboxes & Thresholds Section
        let capsule_section = v_flex()
            .id("usage-capsule-section")
            .role(Role::Region)
            .aria_label("桌面端内嵌用量胶囊与受控探测设置")
            .test_support()
            .w_full()
            .p(px(16.))
            .gap(px(12.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .flex_wrap()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("App 页面内嵌胶囊槽位与预警阈值"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child("独立 Shadow DOM 挂载，不触碰汉化宿主状态；关闭控制面板后胶囊仍按周期刷新"),
                            ),
                    )
                    .child(usage_btn(
                        "btn-usage-save-capsule",
                        "usage.capsule.save",
                        "保存胶囊设置",
                        PanelBtnStyle::Primary,
                        !busy,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.save_capsule_settings_action(cx);
                        }),
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(16.))
                    .flex_wrap()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(260.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(palette.surface_subtle)
                            .border_1()
                            .border_color(palette.hairline)
                            .items_center()
                            .child(
                                Switch::new("usage-switch-overlay-enabled")
                                    .checked(overlay_enabled)
                                    .disabled(busy)
                                    .label("启用桌面端内嵌用量胶囊")
                                    .accessibility_label("启用桌面端内嵌用量胶囊")
                                    .on_click(cx.listener(|this, checked, _, cx| {
                                        this.usage.overlay_enabled = *checked;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(260.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(palette.surface_subtle)
                            .border_1()
                            .border_color(palette.hairline)
                            .items_center()
                            .child(
                                Switch::new("usage-switch-quota-auto-cli")
                                    .checked(quota_auto_cli)
                                    .disabled(busy)
                                    .label("允许受控代理 CLI 自动额度探测")
                                    .accessibility_label("允许受控代理 CLI 自动额度探测")
                                    .on_click(cx.listener(|this, checked, _, cx| {
                                        this.usage.ledger.quota_auto_cli = *checked;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child({
                let cur_interval_raw = self
                    .usage_inputs
                    .quota_probe_interval_min
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                let interval_err = validate_quota_probe_interval_min(&cur_interval_raw).err();
                const INTERVAL_CHIPS: [(u64, &str); 5] = [
                    (0, "关闭"),
                    (5, "5m"),
                    (10, "10m"),
                    (15, "15m"),
                    (30, "30m"),
                ];
                v_flex()
                    .id("usage-probe-interval-block")
                    .w_full()
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(palette.hairline)
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .flex_wrap()
                            .child(
                                v_flex()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child("后台定时官方探测周期（分钟）"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(palette.text_muted)
                                            .child("关闭控制面板后由随 App 常驻的后台宿主按周期静默探测（0 关闭 / 1–60 分钟，默认 5m）"),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .children(INTERVAL_CHIPS.into_iter().map(|(mins, chip_label)| {
                                        let is_selected = cur_interval_raw == mins.to_string();
                                        let val_str = mins.to_string();
                                        Button::new(SharedString::from(format!(
                                            "usage-probe-interval-chip-{mins}"
                                        )))
                                        .accessibility_id(SharedString::from(format!(
                                            "usage.capsule.probe_interval.{mins}"
                                        )))
                                        .label(chip_label)
                                        .selected(is_selected)
                                        .toggled(is_selected)
                                        .disabled(busy)
                                        .ghost()
                                        .h(px(24.))
                                        .px(px(10.))
                                        .rounded(px(5.))
                                        .when(is_selected, |b| {
                                            b.bg(palette.accent_soft)
                                                .border_1()
                                                .border_color(palette.accent)
                                                .text_color(palette.accent_text)
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.usage_inputs
                                                .quota_probe_interval_min
                                                .update(cx, |s, cx| {
                                                    s.set_value(val_str.clone(), window, cx);
                                                });
                                            cx.notify();
                                        }))
                                    })),
                            ),
                    )
                    .child(
                        v_flex()
                            .w(px(280.))
                            .gap(px(4.))
                            .child(render_labeled_input(
                                "usage-input-quota-probe-interval-min",
                                "usage.capsule.quota_probe_interval_min",
                                "自定义探测周期（0–60 分钟，经 UpdateSettings 原子保存）",
                                None,
                                &self.usage_inputs.quota_probe_interval_min,
                                busy,
                                palette,
                            ))
                            .when_some(interval_err, |col, err| {
                                col.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(palette.danger_fg)
                                        .child(err),
                                )
                            }),
                    )
            })
            .child(
                v_flex()
                    .w_full()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_secondary)
                            .child("胶囊常驻展示槽位（勾选后即时同步至快照白名单）"),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(12.))
                            .flex_wrap()
                            .children(CAPSULE_SLOT_OPTIONS.into_iter().map(|(slot_key, slot_label)| {
                                let checked = active_slots.iter().any(|s| s == slot_key);
                                h_flex()
                                    .px(px(10.))
                                    .py(px(7.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(if checked {
                                        palette.border_strong
                                    } else {
                                        palette.hairline
                                    })
                                    .child(
                                        Checkbox::new(SharedString::from(format!(
                                            "usage-slot-{slot_key}"
                                        )))
                                        .accessibility_id(SharedString::from(format!(
                                            "usage.capsule.slot.{slot_key}"
                                        )))
                                        .accessibility_label(slot_label)
                                        .label(slot_label)
                                        .checked(checked)
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, next, _, cx| {
                                            this.toggle_capsule_slot(slot_key, *next, cx);
                                        })),
                                    )
                            })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.))
                    .child(
                        div().flex_1().child(render_labeled_input(
                            "usage-input-compact-warn-pct",
                            "usage.capsule.compact_warn_pct",
                            "上下文压缩预警百分比（1–100，默认 75）",
                            Some("达到该有效窗口占比时胶囊标黄提示执行 /compact"),
                            &self.usage_inputs.compact_warn_pct,
                            busy,
                            palette,
                        )),
                    )
                    .child(
                        div().flex_1().child(render_labeled_input(
                            "usage-input-ttl-warn-sec",
                            "usage.capsule.ttl_warn_sec",
                            "缓存 TTL 倒计时预警秒数（30–3600，默认 300）",
                            Some("剩余缓存存活时间低于该阈值时提醒及时续接对话避免冷写浪费"),
                            &self.usage_inputs.ttl_warn_sec,
                            busy,
                            palette,
                        )),
                    ),
            )
            .child({
                let cur_override_val = self
                    .usage_inputs
                    .ttl_override_sec
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                let is_manual = !cur_override_val.is_empty() && cur_override_val != "0";
                let parsed_err = validate_ttl_override_sec(&cur_override_val).err();
                v_flex()
                    .w_full()
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(palette.hairline)
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .flex_wrap()
                            .child(
                                v_flex()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child("缓存 TTL 模式（usage.ttl_override_sec）"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(palette.text_muted)
                                            .child("自动拟合（0）按历史样本安全估算；自定义（60–3600 秒）按固定时长倒计时"),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .child(
                                        Button::new("usage-ttl-mode-auto")
                                            .accessibility_id("usage.capsule.ttl_mode.auto")
                                            .label("自动拟合 (0)")
                                            .selected(!is_manual)
                                            .toggled(!is_manual)
                                            .disabled(busy)
                                            .ghost()
                                            .h(px(24.))
                                            .px(px(10.))
                                            .rounded(px(5.))
                                            .when(!is_manual, |b| {
                                                b.bg(palette.surface)
                                                    .border_1()
                                                    .border_color(palette.border_default)
                                                    .text_color(palette.text_primary)
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.usage_inputs
                                                    .ttl_override_sec
                                                    .update(cx, |s, cx| {
                                                        s.set_value("0", window, cx);
                                                    });
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("usage-ttl-mode-custom")
                                            .accessibility_id("usage.capsule.ttl_mode.custom")
                                            .label("自定义 (60–3600s)")
                                            .selected(is_manual)
                                            .toggled(is_manual)
                                            .disabled(busy)
                                            .ghost()
                                            .h(px(24.))
                                            .px(px(10.))
                                            .rounded(px(5.))
                                            .when(is_manual, |b| {
                                                b.bg(palette.surface)
                                                    .border_1()
                                                    .border_color(palette.border_default)
                                                    .text_color(palette.text_primary)
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let cur = this
                                                    .usage_inputs
                                                    .ttl_override_sec
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                if cur.is_empty() || cur == "0" {
                                                    this.usage_inputs
                                                        .ttl_override_sec
                                                        .update(cx, |s, cx| {
                                                            s.set_value("600", window, cx);
                                                        });
                                                }
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .when(is_manual, |col| {
                        col.child(
                            v_flex()
                                .w(px(300.))
                                .gap(px(4.))
                                .child(render_labeled_input(
                                    "usage-input-ttl-override-sec",
                                    "usage.capsule.ttl_override_sec",
                                    "自定义缓存 TTL 秒数（60–3600，默认预填 600 秒 = 10 分钟）",
                                    None,
                                    &self.usage_inputs.ttl_override_sec,
                                    busy,
                                    palette,
                                ))
                                .when_some(parsed_err, |c, err| {
                                    c.child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(palette.danger_fg)
                                            .child(err),
                                    )
                                }),
                        )
                    })
            });

        // 3. Offline Static Pricing & Exchange Rate Editor Section
        let pricing_section = v_flex()
            .id("usage-pricing-section")
            .role(Role::Region)
            .aria_label("离线静态参考价目与汇率编辑器")
            .test_support()
            .w_full()
            .p(px(16.))
            .gap(px(12.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .flex_wrap()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.text_primary)
                                            .child("离线静态参考价目与汇率"),
                                    )
                                    .child(render_precision_tag("estimated", palette)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child(
                                        "纯本地静态折算，不发起外网请求（单位：USD / 百万 Token）",
                                    ),
                            ),
                    )
                    .child(usage_btn(
                        "btn-usage-save-pricing",
                        "usage.pricing.save",
                        "保存价目与汇率",
                        PanelBtnStyle::Primary,
                        !busy,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.save_usage_pricing_action(window, cx);
                        }),
                    )),
            )
            .child(div().w(px(280.)).child(render_labeled_input(
                "usage-input-usd-cny-rate",
                "usage.pricing.usd_cny_rate",
                "离线 USD → CNY 参考汇率（0 < 汇率 <= 50，默认 7.20）",
                None,
                &self.usage_inputs.usd_cny_rate,
                busy,
                palette,
            )))
            .child(if pricing_overrides.is_empty() {
                div()
                    .w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(palette.surface_subtle)
                    .border_1()
                    .border_color(palette.hairline)
                    .text_size(px(12.))
                    .text_color(palette.text_muted)
                    .child("当前未配置自定义价目覆盖，使用内置模型离线静态参考单价。")
                    .into_any_element()
            } else {
                v_flex()
                    .w_full()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(palette.hairline)
                    .overflow_hidden()
                    .children(pricing_overrides.iter().enumerate().map(|(idx, row)| {
                        h_flex()
                            .id(("usage-price-override-row", idx))
                            .w_full()
                            .px(px(12.))
                            .py(px(8.))
                            .gap(px(10.))
                            .items_center()
                            .justify_between()
                            .bg(palette.surface_subtle)
                            .when(idx > 0, |r| r.border_t_1().border_color(palette.hairline))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono.clone())
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(row.model_pattern.clone()),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.5))
                                    .text_color(palette.text_secondary)
                                    .child(format!(
                                        "入 ${:.2} · 写 ${:.2} · 读 ${:.2} · 出 ${:.2} /M",
                                        row.input_per_m,
                                        row.cache_write_per_m,
                                        row.cache_read_per_m,
                                        row.output_per_m
                                    )),
                            )
                            .child(usage_btn(
                                SharedString::from(format!("btn-usage-price-del-{idx}")),
                                SharedString::from(format!("usage.pricing.delete.{idx}")),
                                "删除",
                                PanelBtnStyle::Ghost,
                                !busy,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.remove_pricing_override_row(idx, cx);
                                }),
                            ))
                    }))
                    .into_any_element()
            })
            .child(
                h_flex()
                    .w_full()
                    .items_end()
                    .gap(px(8.))
                    .flex_wrap()
                    .child(div().flex_1().min_w(px(180.)).child(render_labeled_input(
                        "usage-input-price-pattern",
                        "usage.pricing.add.pattern",
                        "新增/覆盖模型匹配式",
                        None,
                        &self.usage_inputs.price_pattern,
                        busy,
                        palette,
                    )))
                    .child(div().w(px(112.)).child(render_labeled_input(
                        "usage-input-price-input",
                        "usage.pricing.add.input",
                        "输入 ($/M)",
                        None,
                        &self.usage_inputs.price_input,
                        busy,
                        palette,
                    )))
                    .child(div().w(px(112.)).child(render_labeled_input(
                        "usage-input-price-cw",
                        "usage.pricing.add.cache_write",
                        "缓存写 ($/M)",
                        None,
                        &self.usage_inputs.price_cache_write,
                        busy,
                        palette,
                    )))
                    .child(div().w(px(112.)).child(render_labeled_input(
                        "usage-input-price-cr",
                        "usage.pricing.add.cache_read",
                        "缓存读 ($/M)",
                        None,
                        &self.usage_inputs.price_cache_read,
                        busy,
                        palette,
                    )))
                    .child(div().w(px(112.)).child(render_labeled_input(
                        "usage-input-price-output",
                        "usage.pricing.add.output",
                        "输出 ($/M)",
                        None,
                        &self.usage_inputs.price_output,
                        busy,
                        palette,
                    )))
                    .child(
                        usage_btn(
                            "btn-usage-add-price-row",
                            "usage.pricing.add.button",
                            "加入列表",
                            PanelBtnStyle::Secondary,
                            !busy,
                            palette,
                            cx.listener(|this, _, window, cx| {
                                this.add_pricing_override_row(window, cx);
                            }),
                        )
                        .h(px(32.)),
                    ),
            );

        // 4. Index Rebuild & Redacted Export (JSON / CSV) Section
        let maintenance_section = v_flex()
            .id("usage-maintenance-section")
            .role(Role::Region)
            .aria_label("用量索引维护与脱敏数据导出")
            .test_support()
            .w_full()
            .p(px(16.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .flex_wrap()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("增量索引重建与脱敏导出"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child("严格只读扫描宿主会话库；导出报表自动剥离全部对话正文、路径敏感段与任何凭据"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_wrap()
                            .child(usage_btn(
                                "btn-usage-settings-rebuild",
                                "usage.maintenance.rebuild_index",
                                "重建用量索引",
                                PanelBtnStyle::Secondary,
                                !busy,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.rebuild_usage_index_from_settings(cx);
                                }),
                            ))
                            .child(usage_btn(
                                "btn-usage-export-json",
                                "usage.maintenance.export_json",
                                "导出脱敏 JSON",
                                PanelBtnStyle::Secondary,
                                !busy,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.export_usage_redacted_action("json", cx);
                                }),
                            ))
                            .child(usage_btn(
                                "btn-usage-export-csv",
                                "usage.maintenance.export_csv",
                                "导出脱敏 CSV",
                                PanelBtnStyle::Secondary,
                                !busy,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.export_usage_redacted_action("csv", cx);
                                }),
                            ))
                            .child(usage_btn(
                                "btn-usage-open-reset-ledger",
                                "usage.maintenance.reset_ledger",
                                "清空并重设记账起点…",
                                PanelBtnStyle::Danger,
                                !busy,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.open_reset_usage_ledger_modal(cx);
                                }),
                            )),
                    ),
            )
            .when_some(last_export_path, |this, rel_path| {
                this.child(
                    h_flex()
                        .id("usage-last-export-path")
                        .role(Role::Status)
                        .aria_label(format!("最近导出路径 {rel_path}"))
                        .test_support()
                        .w_full()
                        .px(px(12.))
                        .py(px(8.))
                        .gap(px(8.))
                        .rounded(px(6.))
                        .bg(palette.info_bg)
                        .border_1()
                        .border_color(palette.info_border)
                        .items_center()
                        .child(
                            Icon::new(LucideIcon::ShieldCheck)
                                .size(px(14.))
                                .text_color(palette.info_fg)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(11.5))
                                .text_color(palette.info_fg)
                                .child(format!("最近脱敏导出：{rel_path}")),
                        ),
                )
            });

        let expand_snaps = self.usage.accounts_expand_snapshots;
        let expand_capsule = self.usage.accounts_expand_capsule;
        let expand_maint = self.usage.accounts_expand_maintenance;

        let snapshots_body = expand_snaps.then(|| {
            let family_ids: std::collections::BTreeSet<String> = accounts
                .iter()
                .filter(|a| a.is_family_pool)
                .map(|a| a.id.clone())
                .collect();
            let claimed_set: std::collections::BTreeSet<String> = self
                .usage
                .ledger
                .solo_claimed_snapshot_ids
                .iter()
                .cloned()
                .collect();
            let snaps = &self.usage.ledger.quota_snapshots;
            let solo_windows = &self.usage.ledger.solo_windows;
            let solo_windows_list = (!solo_windows.is_empty()).then(|| {
                v_flex()
                    .id("usage-solo-windows-list")
                    .w_full()
                    .px(px(8.))
                    .pt(px(8.))
                    .gap(px(5.))
                    .child(
                        div()
                            .px(px(2.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_secondary)
                            .child(format!(
                                "已登记独享时段（{} 段，用于 WLS 线性池容标定）",
                                solo_windows.len()
                            )),
                    )
                    .children(solo_windows.iter().enumerate().map(|(idx, sw)| {
                        let wid = sw.id.clone();
                        let acct_name = fmt_account_display(&sw.account_id, &accounts);
                        let range_str = format_solo_window_range(sw);
                        let note_str = if sw.note.trim().is_empty() {
                            "—".to_string()
                        } else {
                            sw.note.trim().to_string()
                        };
                        h_flex()
                            .id(("usage-solo-window-row", idx))
                            .w_full()
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(palette.surface)
                            .border_1()
                            .border_color(palette.hairline)
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(8.))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child(acct_name),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_size(px(11.5))
                                            .text_color(palette.accent_text)
                                            .child(range_str),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(palette.text_muted)
                                            .child(note_str),
                                    ),
                            )
                            .child(usage_btn(
                                SharedString::from(format!("btn-usage-solo-win-del-{wid}")),
                                SharedString::from(format!("usage.solo_window.{wid}.remove")),
                                "删除",
                                PanelBtnStyle::Ghost,
                                !busy,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.remove_solo_window_action(wid.clone(), cx);
                                }),
                            ))
                    }))
            });
            if snaps.is_empty() && solo_windows.is_empty() {
                div()
                    .w_full()
                    .px(px(12.))
                    .py(px(10.))
                    .text_size(px(12.))
                    .text_color(palette.text_muted)
                    .child("暂无历史额度快照或独享时段记录。")
                    .into_any_element()
            } else {
                v_flex()
                    .id("usage-snapshots-list")
                    .w_full()
                    .when_some(solo_windows_list, |col, list| col.child(list))
                    .px(px(8.))
                    .py(px(8.))
                    .gap(px(6.))
                    .children(snaps.iter().enumerate().map(|(idx, snap)| {
                        let is_family = family_ids.contains(&snap.account_id);
                        let is_claimed = claimed_set.contains(&snap.id);
                        let snap_id = snap.id.clone();
                        let acct_name = fmt_account_display(&snap.account_id, &accounts);
                        let bucket_name = if snap.bucket.eq_ignore_ascii_case("3p") {
                            "3P"
                        } else {
                            "Gemini"
                        };
                        let win_name = if snap.window.eq_ignore_ascii_case("weekly") {
                            "周窗口"
                        } else {
                            "5h 窗口"
                        };
                        let reset_text = snap
                            .reset_time_iso
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("—");
                        h_flex()
                            .id(("usage-snapshot-row", idx))
                            .w_full()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(6.))
                            .bg(palette.surface)
                            .border_1()
                            .border_color(palette.hairline)
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .flex_wrap()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child(format!(
                                                "{acct_name} · {bucket_name} {win_name}"
                                            )),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_size(px(12.))
                                            .text_color(palette.accent_text)
                                            .child(format!("剩余 {:.1}%", snap.remaining_pct)),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_size(px(11.5))
                                            .text_color(palette.text_muted)
                                            .child(format!("{} · 重置 {reset_text}", snap.source)),
                                    ),
                            )
                            .child(self.render_snapshot_delete(&snap.id, palette, cx))
                            .when(is_family, |row| {
                                row.child(
                                    Checkbox::new(SharedString::from(format!(
                                        "chk-usage-snap-solo-{snap_id}"
                                    )))
                                    .accessibility_id(SharedString::from(format!(
                                        "usage.snapshot.{snap_id}.solo_claimed"
                                    )))
                                    .label("独用窗口样本")
                                    .checked(is_claimed)
                                    .disabled(busy)
                                    .small()
                                    .on_click(cx.listener(move |this, next: &bool, _, cx| {
                                        this.set_usage_quota_solo_claimed_action(
                                            snap_id.clone(),
                                            *next,
                                            cx,
                                        );
                                    })),
                                )
                            })
                    }))
                    .into_any_element()
            }
        });

        let capsule_body =
            expand_capsule.then(|| div().pt(px(8.)).pb(px(12.)).child(capsule_section));
        let maint_body = expand_maint.then(|| {
            v_flex()
                .w_full()
                .pt(px(8.))
                .pb(px(12.))
                .gap(px(12.))
                .child(pricing_section)
                .child(maintenance_section)
        });

        v_flex()
            .id("usage-accounts-root")
            .test_support()
            .w_full()
            .pb(px(6.))
            .gap(px(8.))
            .child(accounts_section)
            .child(
                v_flex()
                    .w_full()
                    .border_t_1()
                    .border_color(palette.hairline)
                    .child(Self::render_usage_disclosure_row(
                        "usage-disclosure-snapshots",
                        "usage.disclosure.snapshots",
                        LucideIcon::FileText,
                        "快照历史与独用窗口标记",
                        "查看或删除单条额度快照，并为家庭池标记独用窗口标定样本",
                        expand_snaps,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.usage.accounts_expand_snapshots =
                                !this.usage.accounts_expand_snapshots;
                            this.queue_ui_preferences_save(cx);
                            cx.notify();
                        }),
                    ))
                    .when(
                        expand_snaps && self.usage.snapshot_delete.succeeded(),
                        |section| {
                            section.child(
                                div()
                                    .id("usage-snapshot-delete-success")
                                    .test_support()
                                    .role(Role::Status)
                                    .aria_label("已删除这条额度快照，并更新账本。")
                                    .text_size(px(12.))
                                    .text_color(palette.success_fg)
                                    .px(px(12.))
                                    .child("已删除这条额度快照，并更新账本。"),
                            )
                        },
                    )
                    .when_some(snapshots_body, |this, body| this.child(body))
                    .child(div().w_full().h(px(1.)).bg(palette.hairline))
                    .child(Self::render_usage_disclosure_row(
                        "usage-disclosure-capsule",
                        "usage.disclosure.capsule",
                        LucideIcon::SlidersHorizontal,
                        "后台定时探测与胶囊偏好",
                        "配置后台探测周期、内嵌胶囊槽位、预警阈值与自定义缓存 TTL",
                        expand_capsule,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.usage.accounts_expand_capsule =
                                !this.usage.accounts_expand_capsule;
                            this.queue_ui_preferences_save(cx);
                            cx.notify();
                        }),
                    ))
                    .when_some(capsule_body, |this, body| this.child(body))
                    .child(div().w_full().h(px(1.)).bg(palette.hairline))
                    .child(Self::render_usage_disclosure_row(
                        "usage-disclosure-maintenance",
                        "usage.disclosure.maintenance",
                        LucideIcon::Settings2,
                        "价目表与账本维护",
                        "编辑离线参考汇率/价目、脱敏导出或清空重设记账起点",
                        expand_maint,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.usage.accounts_expand_maintenance =
                                !this.usage.accounts_expand_maintenance;
                            this.queue_ui_preferences_save(cx);
                            cx.notify();
                        }),
                    ))
                    .when_some(maint_body, |this, body| this.child(body))
                    .child(div().w_full().h(px(1.)).bg(palette.hairline)),
            )
            .into_any_element()
    }

    pub(crate) fn render_usage_modals(
        &mut self,
        palette: PanelPalette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(modal) = self.usage.solo_window_modal.clone() {
            let start_raw = self
                .usage_inputs
                .solo_window_start
                .read(cx)
                .value()
                .to_string();
            let end_raw = self
                .usage_inputs
                .solo_window_end
                .read(cx)
                .value()
                .to_string();
            let note_raw = self
                .usage_inputs
                .solo_window_note
                .read(cx)
                .value()
                .to_string();
            let mono = cx.theme().mono_font_family.clone();
            let validation = validate_solo_window_submission(
                &modal.start_mode,
                &start_raw,
                modal.unbounded,
                &end_raw,
                &note_raw,
            );
            let live_err = if (modal.start_mode != "fingerprint_zero"
                && !start_raw.trim().is_empty())
                || (!modal.unbounded && !end_raw.trim().is_empty())
                || !note_raw.trim().is_empty()
            {
                validation.as_ref().err().cloned()
            } else {
                None
            };
            let is_editing = modal.editing_window_id.is_some();
            let is_fp_zero = modal.start_mode == "fingerprint_zero";
            let is_unbounded = modal.unbounded;
            let shown_error = modal.error.clone().or(live_err);
            let can_submit = !modal.submitting && validation.is_ok();
            let existing_windows: Vec<_> = self
                .usage
                .ledger
                .solo_windows
                .iter()
                .filter(|w| w.account_id == modal.account_id)
                .cloned()
                .collect();

            const PRESETS: [(&str, &str); 4] = [
                ("today_dawn", "今日凌晨 01:00–06:00"),
                ("yesterday_dawn", "昨日凌晨 01:00–06:00"),
                ("last_2h", "近 2 小时"),
                ("last_4h", "近 4 小时"),
            ];

            let dialog = v_flex()
                .id("usage-modal-solo-window")
                .role(Role::Dialog)
                .aria_label(format!("标记独享时段 · {}", modal.account_label))
                .accessibility_id("usage.modal.solo_window.dialog")
                .test_support()
                .w(px(560.))
                .max_h(px(640.))
                .rounded(px(10.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border_strong)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(14.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child(if is_editing {
                                    "编辑独享时段（线性反推与直信）"
                                } else {
                                    "标记独享时段（线性反推与直信）"
                                }),
                        )
                        .child(Self::render_status_badge(
                            "usage-modal-solo-window-account-badge",
                            SemanticTone::Info,
                            modal.account_label.clone(),
                            palette,
                        )),
                )
                .child(
                    v_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(18.))
                        .py(px(14.))
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.text_secondary)
                                .child("登记确认只有本机在用的时间段（支持指纹零点起点、持续独享不限时或任意长周期），后端仅采纳官方 CLI 快照执行反推标定并自动拦截异常扣额。"),
                        )
                        .when_some(shown_error, |this, err_text| {
                            this.child(
                                h_flex()
                                    .id("usage-modal-solo-window-error")
                                    .role(Role::Alert)
                                    .aria_label(err_text.clone())
                                    .test_support()
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(6.))
                                    .bg(palette.danger_bg)
                                    .border_1()
                                    .border_color(palette.danger_border)
                                    .items_center()
                                    .child(
                                        Icon::new(LucideIcon::CircleAlert)
                                            .size(px(14.))
                                            .text_color(palette.danger_fg)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(11.5))
                                            .text_color(palette.danger_fg)
                                            .child(err_text),
                                    ),
                            )
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(6.))
                                .flex_wrap()
                                .children(PRESETS.into_iter().map(|(pkey, plabel)| {
                                    usage_btn(
                                        SharedString::from(format!(
                                            "btn-usage-solo-preset-{pkey}"
                                        )),
                                        SharedString::from(format!(
                                            "usage.modal.solo_window.preset.{pkey}"
                                        )),
                                        plabel,
                                        PanelBtnStyle::Secondary,
                                        !modal.submitting,
                                        palette,
                                        cx.listener(move |this, _, window, cx| {
                                            let (s, e, n) =
                                                compute_solo_window_preset(pkey, current_epoch_ms());
                                            this.usage_inputs
                                                .solo_window_start
                                                .update(cx, |inp, cx| inp.set_value(s, window, cx));
                                            this.usage_inputs
                                                .solo_window_end
                                                .update(cx, |inp, cx| inp.set_value(e, window, cx));
                                            this.usage_inputs
                                                .solo_window_note
                                                .update(cx, |inp, cx| inp.set_value(n, window, cx));
                                            if let Some(m) =
                                                this.usage.solo_window_modal.as_mut()
                                            {
                                                m.start_mode = "exact".into();
                                                m.unbounded = false;
                                                m.error = None;
                                            }
                                            cx.notify();
                                        }),
                                    )
                                })),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .flex_wrap()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.text_secondary)
                                                .child("起点模式"),
                                        )
                                        .child(usage_btn(
                                            "btn-usage-solo-start-exact",
                                            "usage.modal.solo_window.start_mode.exact",
                                            "自定义时间",
                                            if !is_fp_zero {
                                                PanelBtnStyle::Primary
                                            } else {
                                                PanelBtnStyle::Secondary
                                            },
                                            !modal.submitting,
                                            palette,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(m) = this.usage.solo_window_modal.as_mut() {
                                                    m.start_mode = "exact".into();
                                                    m.error = None;
                                                }
                                                cx.notify();
                                            }),
                                        ))
                                        .child(usage_btn(
                                            "btn-usage-solo-start-fp-zero",
                                            "usage.modal.solo_window.start_mode.fingerprint_zero",
                                            "指纹零点时刻",
                                            if is_fp_zero {
                                                PanelBtnStyle::Primary
                                            } else {
                                                PanelBtnStyle::Secondary
                                            },
                                            !modal.submitting,
                                            palette,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(m) = this.usage.solo_window_modal.as_mut() {
                                                    m.start_mode = "fingerprint_zero".into();
                                                    m.error = None;
                                                }
                                                cx.notify();
                                            }),
                                        )),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.text_secondary)
                                                .child("终点模式"),
                                        )
                                        .child(usage_btn(
                                            "btn-usage-solo-end-unbounded",
                                            "usage.modal.solo_window.end_mode.unbounded",
                                            "持续独享（无限）",
                                            if is_unbounded {
                                                PanelBtnStyle::Primary
                                            } else {
                                                PanelBtnStyle::Secondary
                                            },
                                            !modal.submitting,
                                            palette,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(m) = this.usage.solo_window_modal.as_mut() {
                                                    m.unbounded = true;
                                                    m.error = None;
                                                }
                                                cx.notify();
                                            }),
                                        ))
                                        .child(usage_btn(
                                            "btn-usage-solo-end-custom",
                                            "usage.modal.solo_window.end_mode.custom",
                                            "自定义结束时间",
                                            if !is_unbounded {
                                                PanelBtnStyle::Primary
                                            } else {
                                                PanelBtnStyle::Secondary
                                            },
                                            !modal.submitting,
                                            palette,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(m) = this.usage.solo_window_modal.as_mut() {
                                                    m.unbounded = false;
                                                    m.error = None;
                                                }
                                                cx.notify();
                                            }),
                                        )),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .gap(px(10.))
                                .child(div().flex_1().child(render_labeled_input(
                                    "usage-input-solo-start",
                                    "usage.modal.solo_window.start",
                                    if is_fp_zero {
                                        "开始时间（自动采用当前指纹零点时刻）"
                                    } else {
                                        "开始时间（UTC+8 或 ISO-8601）"
                                    },
                                    None,
                                    &self.usage_inputs.solo_window_start,
                                    modal.submitting || is_fp_zero,
                                    palette,
                                )))
                                .child(div().flex_1().child(render_labeled_input(
                                    "usage-input-solo-end",
                                    "usage.modal.solo_window.end",
                                    if is_unbounded {
                                        "结束时间（持续独享中，暂不封口）"
                                    } else {
                                        "结束时间（UTC+8 或 ISO-8601）"
                                    },
                                    None,
                                    &self.usage_inputs.solo_window_end,
                                    modal.submitting || is_unbounded,
                                    palette,
                                ))),
                        )
                        .child(render_labeled_input(
                            "usage-input-solo-note",
                            "usage.modal.solo_window.note",
                            "备注（可选，最多 120 字，请勿填写邮箱或凭据）",
                            None,
                            &self.usage_inputs.solo_window_note,
                            modal.submitting,
                            palette,
                        ))
                        .child(
                            v_flex()
                                .w_full()
                                .pt(px(8.))
                                .border_t_1()
                                .border_color(palette.hairline)
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_secondary)
                                        .child(format!(
                                            "当前账号已登记独享时段（{} 段）",
                                            existing_windows.len()
                                        )),
                                )
                                .child(if existing_windows.is_empty() {
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(palette.text_muted)
                                        .child("暂无已登记时段；保存后自动参与池容拟合。")
                                        .into_any_element()
                                } else {
                                    v_flex()
                                        .w_full()
                                        .gap(px(4.))
                                        .children(existing_windows.into_iter().map(|sw| {
                                            let wid = sw.id.clone();
                                            let wid_edit = sw.id.clone();
                                            let sw_for_edit = sw.clone();
                                            let acct_label_edit = modal.account_label.clone();
                                            let range_s = format_solo_window_range(&sw);
                                            h_flex()
                                                .id(SharedString::from(format!(
                                                    "usage-modal-solo-row-{wid}"
                                                )))
                                                .w_full()
                                                .px(px(10.))
                                                .py(px(6.))
                                                .rounded(px(6.))
                                                .bg(palette.surface_subtle)
                                                .border_1()
                                                .border_color(palette.hairline)
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.))
                                                .child(
                                                    h_flex()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .items_center()
                                                        .gap(px(8.))
                                                        .child(
                                                            div()
                                                                .font_family(mono.clone())
                                                                .text_size(px(11.5))
                                                                .text_color(palette.text_primary)
                                                                .child(range_s),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(px(11.5))
                                                                .text_color(palette.text_muted)
                                                                .child(sw.note),
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap(px(4.))
                                                        .flex_shrink_0()
                                                        .child(usage_btn(
                                                            SharedString::from(format!(
                                                                "btn-usage-solo-window-edit-{wid_edit}"
                                                            )),
                                                            SharedString::from(format!(
                                                                "usage.modal.solo_window.edit.{wid_edit}"
                                                            )),
                                                            "编辑",
                                                            PanelBtnStyle::Ghost,
                                                            !modal.submitting,
                                                            palette,
                                                            cx.listener(move |this, _, window, cx| {
                                                                this.load_solo_window_for_edit(
                                                                    sw_for_edit.clone(),
                                                                    acct_label_edit.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            }),
                                                        ))
                                                        .child(usage_btn(
                                                            SharedString::from(format!(
                                                                "btn-usage-solo-window-del-{wid}"
                                                            )),
                                                            SharedString::from(format!(
                                                                "usage.modal.solo_window.remove.{wid}"
                                                            )),
                                                            "删除",
                                                            PanelBtnStyle::Ghost,
                                                            !modal.submitting,
                                                            palette,
                                                            cx.listener(move |this, _, _, cx| {
                                                                this.remove_solo_window_action(
                                                                    wid.clone(),
                                                                    cx,
                                                                );
                                                            }),
                                                        )),
                                                )
                                        }))
                                        .into_any_element()
                                }),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .bg(palette.surface_subtle)
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(usage_btn(
                            "btn-usage-solo-window-cancel",
                            "usage.modal.solo_window.cancel",
                            "关闭",
                            PanelBtnStyle::Ghost,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| this.close_usage_modals(cx)),
                        ))
                        .when(is_editing, |this| {
                            this.child(usage_btn(
                                "btn-usage-solo-window-cancel-edit",
                                "usage.modal.solo_window.cancel_edit",
                                "取消编辑",
                                PanelBtnStyle::Secondary,
                                !modal.submitting,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(m) = this.usage.solo_window_modal.as_mut() {
                                        m.editing_window_id = None;
                                        m.error = None;
                                    }
                                    cx.notify();
                                }),
                            ))
                        })
                        .child(usage_btn(
                            "btn-usage-solo-window-submit",
                            "usage.modal.solo_window.submit",
                            if modal.submitting {
                                "保存中…"
                            } else if is_editing {
                                "保存修改"
                            } else {
                                "添加独享时段"
                            },
                            PanelBtnStyle::Primary,
                            can_submit,
                            palette,
                            cx.listener(|this, _, _, cx| this.submit_add_solo_window_modal(cx)),
                        )),
                );

            return Some(
                div()
                    .id("usage-solo-window-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui_kit::black().opacity(0.55))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_usage_modals(cx)),
                    )
                    .child(dialog)
                    .into_any_element(),
            );
        }

        if let Some(modal) = self.usage.account_modal.clone() {
            let id_raw = self.usage_inputs.account_id.read(cx).value().to_string();
            let label_raw = self.usage_inputs.account_label.read(cx).value().to_string();
            let share_raw = self
                .usage_inputs
                .account_share_pct
                .read(cx)
                .value()
                .to_string();
            let weekly_pool_raw = self
                .usage_inputs
                .account_weekly_pool_usd
                .read(cx)
                .value()
                .to_string();
            let tier = self.usage_inputs.account_tier.clone();
            let is_family = self.usage_inputs.account_family_pool;
            let pending_fp = self.usage_inputs.account_auto_match_fp.clone();
            let mono = cx.theme().mono_font_family.clone();

            let validation =
                validate_usage_account_form(&id_raw, &label_raw, &tier, is_family, &share_raw);
            let fp_validation = validate_auto_match_fingerprint(&pending_fp);
            let pool_validation = if is_family {
                parse_manual_weekly_pool_usd(&weekly_pool_raw)
            } else {
                Ok(None)
            };
            let has_user_input = !id_raw.trim().is_empty() || !label_raw.trim().is_empty();
            let live_err = if has_user_input {
                validation.as_ref().err().cloned()
            } else {
                None
            }
            .or_else(|| pool_validation.as_ref().err().cloned())
            .or_else(|| fp_validation.as_ref().err().cloned());
            let shown_error = modal.error.clone().or(live_err);
            let can_submit = !modal.submitting
                && validation.is_ok()
                && pool_validation.is_ok()
                && fp_validation.is_ok();
            let pending_fp_badge = (!pending_fp.trim().is_empty())
                .then(|| format!("待绑定指纹：{}", fingerprint_short_display(&pending_fp)));

            let dialog = v_flex()
                .id("usage-modal-account")
                .role(Role::Dialog)
                .aria_label(if modal.is_edit {
                    "编辑本地账号档案"
                } else {
                    "新增本地账号档案"
                })
                .accessibility_id("usage.modal.account.dialog")
                .test_support()
                .w(px(520.))
                .max_h(px(660.))
                .rounded(px(10.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border_strong)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // Header
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(14.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child(if modal.is_edit {
                                    "编辑本地账号档案"
                                } else {
                                    "新增本地账号档案"
                                }),
                        )
                        .child(Self::render_status_badge(
                            "usage-modal-account-badge",
                            SemanticTone::Neutral,
                            "零凭据本地档案",
                            palette,
                        )),
                )
                // Body
                .child(
                    v_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(18.))
                        .py(px(14.))
                        .gap(px(12.))
                        .when_some(shown_error, |this, err_text| {
                            this.child(
                                h_flex()
                                    .id("usage-modal-account-error")
                                    .role(Role::Alert)
                                    .aria_label(err_text.clone())
                                    .test_support()
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(6.))
                                    .bg(palette.danger_bg)
                                    .border_1()
                                    .border_color(palette.danger_border)
                                    .items_center()
                                    .child(
                                        Icon::new(LucideIcon::CircleAlert)
                                            .size(px(14.))
                                            .text_color(palette.danger_fg)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(11.5))
                                            .text_color(palette.danger_fg)
                                            .child(err_text),
                                    ),
                            )
                        })
                        .when_some(pending_fp_badge, |this, fp_badge_text| {
                            this.child(
                                h_flex()
                                    .id("usage-modal-account-fp-badge")
                                    .accessibility_id("usage.modal.account.fp_badge")
                                    .role(Role::Status)
                                    .aria_label(fp_badge_text.clone())
                                    .test_support()
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(7.))
                                    .gap(px(8.))
                                    .rounded(px(6.))
                                    .bg(palette.accent_soft)
                                    .border_1()
                                    .border_color(palette.info_border)
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                Icon::new(LucideIcon::ShieldCheck)
                                                    .size(px(14.))
                                                    .text_color(palette.accent_text)
                                                    .flex_shrink_0(),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono.clone())
                                                    .text_size(px(12.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(palette.accent_text)
                                                    .child(fp_badge_text),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(palette.text_secondary)
                                            .child("仅存 16 位哈希前缀，零凭据"),
                                    ),
                            )
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(8.))
                                .bg(palette.surface_subtle)
                                .border_1()
                                .border_color(palette.hairline)
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(palette.text_secondary)
                                        .child("快捷档案预设："),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(usage_btn(
                                            "btn-usage-preset-family-3p",
                                            "usage.modal.account.preset_family_3p",
                                            "三人家庭组 (33.3%)",
                                            PanelBtnStyle::Secondary,
                                            !modal.submitting,
                                            palette,
                                            cx.listener(|this, _, window, cx| {
                                                this.apply_family_three_person_preset(window, cx);
                                            }),
                                        ))
                                        .child(usage_btn(
                                            "btn-usage-preset-solo",
                                            "usage.modal.account.preset_solo",
                                            "独享账号 (100%)",
                                            PanelBtnStyle::Ghost,
                                            !modal.submitting,
                                            palette,
                                            cx.listener(|this, _, window, cx| {
                                                this.apply_solo_account_preset(window, cx);
                                            }),
                                        )),
                                ),
                        )
                        .child(render_labeled_input(
                            "usage-input-account-id",
                            "usage.modal.account.id",
                            "账号标识 ID（1–64 位 ASCII [A-Za-z0-9_-]，严禁填邮箱或口令）",
                            if modal.is_edit {
                                Some("编辑既有档案时保持 ID 不变，以免已归属会话断开关联。")
                            } else {
                                Some("例如 ultra-family 或 pro-solo；不可使用保留词 unattributed。")
                            },
                            &self.usage_inputs.account_id,
                            modal.submitting || modal.is_edit,
                            palette,
                        ))
                        .child(render_labeled_input(
                            "usage-input-account-label",
                            "usage.modal.account.label",
                            "账号显示名称（必填）",
                            None,
                            &self.usage_inputs.account_label,
                            modal.submitting,
                            palette,
                        ))
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_secondary)
                                        .child("套餐参考档位"),
                                )
                                .child(
                                    h_flex()
                                        .p(px(2.))
                                        .gap(px(2.))
                                        .rounded(px(6.))
                                        .bg(palette.surface_subtle)
                                        .border_1()
                                        .border_color(palette.hairline)
                                        .children(
                                            [
                                                ("pro", "Pro", "usage.modal.account.tier.pro"),
                                                (
                                                    "ultra",
                                                    "Ultra",
                                                    "usage.modal.account.tier.ultra",
                                                ),
                                                (
                                                    "custom",
                                                    "自定义",
                                                    "usage.modal.account.tier.custom",
                                                ),
                                            ]
                                            .into_iter()
                                            .map(
                                                |(t_key, t_label, a11y)| {
                                                    usage_segment_pill(
                                                        SharedString::from(format!(
                                                            "usage-account-tier-{t_key}"
                                                        )),
                                                        a11y,
                                                        t_label,
                                                        tier == t_key,
                                                        !modal.submitting,
                                                        palette,
                                                        cx,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.usage_inputs.account_tier =
                                                                t_key.to_string();
                                                            if let Some(m) =
                                                                this.usage.account_modal.as_mut()
                                                            {
                                                                m.error = None;
                                                            }
                                                            cx.notify();
                                                        }),
                                                    )
                                                },
                                            ),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .px(px(12.))
                                .py(px(9.))
                                .rounded(px(8.))
                                .bg(palette.surface_subtle)
                                .border_1()
                                .border_color(palette.hairline)
                                .items_center()
                                .child(
                                    Switch::new("usage-switch-account-family-pool")
                                        .checked(is_family)
                                        .disabled(modal.submitting)
                                        .label("属于多人家庭共享池（启用个人份额预算警戒条）")
                                        .accessibility_label("属于多人家庭共享池")
                                        .on_click(cx.listener(|this, checked, window, cx| {
                                            this.usage_inputs.account_family_pool = *checked;
                                            let cur = this
                                                .usage_inputs
                                                .account_share_pct
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_string();
                                            if *checked
                                                && (cur.is_empty()
                                                    || cur == "100"
                                                    || cur == "100.0")
                                            {
                                                this.usage_inputs
                                                    .account_share_pct
                                                    .update(cx, |s, cx| {
                                                        s.set_value("33.3", window, cx)
                                                    });
                                            } else if !*checked && cur == "33.3" {
                                                this.usage_inputs
                                                    .account_share_pct
                                                    .update(cx, |s, cx| {
                                                        s.set_value("100.0", window, cx)
                                                    });
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(render_labeled_input(
                            "usage-input-account-share-pct",
                            "usage.modal.account.share_pct",
                            "个人份额预算上限百分比（0.0–100.0）",
                            Some("三人家庭组默认推荐 33.3%；达到预算 80% 标黄提醒，超出标红告警。"),
                            &self.usage_inputs.account_share_pct,
                            modal.submitting,
                            palette,
                        ))
                        .when(is_family, |this| {
                            let default_pool = default_weekly_pool_usd_for_tier(&tier);
                            this.child(render_labeled_input(
                                "usage-input-account-weekly-pool-usd",
                                "usage.modal.account.weekly_pool_usd",
                                "周额度等价 API 参考值（USD，可选）",
                                Some(&format!(
                                    "留空使用当前档位内置默认值（${default_pool:.0}）；用于拼车模式「参考周池」估算轨。"
                                )),
                                &self.usage_inputs.account_weekly_pool_usd,
                                modal.submitting,
                                palette,
                            ))
                        }),
                )
                // Pinned 1px-top-hairline Footer (GL-02: strictly outside scrolling body)
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .bg(palette.surface_subtle)
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(usage_btn(
                            "btn-usage-account-cancel",
                            "usage.modal.account.cancel",
                            "取消",
                            PanelBtnStyle::Ghost,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| this.close_usage_modals(cx)),
                        ))
                        .child(usage_btn(
                            "btn-usage-account-submit",
                            "usage.modal.account.submit",
                            if modal.submitting {
                                "保存中…"
                            } else {
                                "保存账号"
                            },
                            PanelBtnStyle::Primary,
                            can_submit,
                            palette,
                            cx.listener(|this, _, _, cx| this.submit_usage_account_modal(cx)),
                        )),
                );

            return Some(
                div()
                    .id("usage-account-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui_kit::black().opacity(0.55))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_usage_modals(cx)),
                    )
                    .child(dialog)
                    .into_any_element(),
            );
        }

        None
    }

    pub(crate) fn render_usage_v11_modals(
        &self,
        palette: PanelPalette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut overlays = Vec::new();

        if let Some(modal) = self.usage.bind_conflict_modal.clone() {
            let acct_id = modal.account_id.clone();
            let acct_label = modal.account_label.clone();
            let confirm_id = acct_id.clone();
            let confirm_label = acct_label.clone();

            let dialog = v_flex()
                .id("usage-modal-bind-conflict")
                .role(Role::Dialog)
                .aria_label(format!("确认覆盖绑定当前登录指纹 · {acct_label}"))
                .accessibility_id("usage.modal.bind_conflict.dialog")
                .test_support()
                .w(px(480.))
                .max_h(px(520.))
                .rounded(px(10.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border_strong)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(14.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child("确认覆盖绑定当前登录指纹"),
                        )
                        .child(Self::render_status_badge(
                            "usage-modal-bind-conflict-badge",
                            SemanticTone::Warning,
                            "指纹冲突",
                            palette,
                        )),
                )
                .child(
                    v_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(18.))
                        .py(px(14.))
                        .gap(px(12.))
                        .when_some(modal.error.clone(), |this, err_text| {
                            this.child(
                                h_flex()
                                    .id("usage-modal-bind-conflict-error")
                                    .role(Role::Alert)
                                    .aria_label(err_text.clone())
                                    .test_support()
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(6.))
                                    .bg(palette.danger_bg)
                                    .border_1()
                                    .border_color(palette.danger_border)
                                    .items_center()
                                    .child(
                                        Icon::new(LucideIcon::CircleAlert)
                                            .size(px(14.))
                                            .text_color(palette.danger_fg)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(11.5))
                                            .text_color(palette.danger_fg)
                                            .child(err_text),
                                    ),
                            )
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .px(px(12.))
                                .py(px(10.))
                                .gap(px(8.))
                                .rounded(px(6.))
                                .bg(palette.warning_bg)
                                .border_1()
                                .border_color(palette.warning_border)
                                .items_start()
                                .child(
                                    Icon::new(LucideIcon::TriangleAlert)
                                        .size(px(15.))
                                        .text_color(palette.warning_fg)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.))
                                        .line_height(px(18.))
                                        .text_color(palette.warning_fg)
                                        .child(modal.conflict_message),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(palette.text_secondary)
                                .child(format!(
                                    "目标本地账号：「{acct_label}」（{acct_id}）。确认覆盖后将解除原账号上的该登录指纹绑定，并迁移至当前账号（仅存 16 位哈希前缀，不保存邮箱或凭据）。"
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .bg(palette.surface_subtle)
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(usage_btn(
                            "btn-usage-bind-conflict-cancel",
                            "usage.modal.bind_conflict.cancel",
                            "取消",
                            PanelBtnStyle::Ghost,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| this.close_bind_conflict_modal(cx)),
                        ))
                        .child(usage_btn(
                            "btn-usage-bind-conflict-confirm",
                            "usage.modal.bind_conflict.confirm",
                            if modal.submitting {
                                "绑定中…"
                            } else {
                                "确认覆盖绑定"
                            },
                            PanelBtnStyle::Warning,
                            !modal.submitting,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.bind_usage_current_account_action(
                                    confirm_id.clone(),
                                    confirm_label.clone(),
                                    true,
                                    cx,
                                );
                            }),
                        )),
                );

            overlays.push(
                div()
                    .id("usage-bind-conflict-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui_kit::black().opacity(0.55))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_bind_conflict_modal(cx)),
                    )
                    .child(dialog)
                    .into_any_element(),
            );
        }

        if let Some(modal) = self.usage.claim_fp_modal.clone() {
            let mono = cx.theme().mono_font_family.clone();
            let accounts = self.usage.ledger.accounts.clone();
            let can_submit = !modal.submitting
                && !modal.target_account_id.trim().is_empty()
                && !accounts.is_empty();
            let short_display = if modal.short_code.trim().is_empty() {
                fingerprint_short_display(&modal.fp_hash)
            } else {
                modal.short_code.clone()
            };

            let dialog = v_flex()
                .id("usage-modal-claim-fp")
                .role(Role::Dialog)
                .aria_label(format!("认领并合并待认领指纹 {short_display}"))
                .accessibility_id("usage.modal.claim_fp.dialog")
                .test_support()
                .w(px(500.))
                .max_h(px(600.))
                .rounded(px(10.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border_strong)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(14.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child("认领 / 合并待认领登录指纹"),
                        )
                        .child(
                            div()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(palette.accent_soft)
                                .border_1()
                                .border_color(palette.info_border)
                                .font_family(mono.clone())
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.accent_text)
                                .child(format!("短码 {short_display}")),
                        ),
                )
                .child(
                    v_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(18.))
                        .py(px(14.))
                        .gap(px(12.))
                        .when_some(modal.error.clone(), |this, err_text| {
                            this.child(
                                h_flex()
                                    .id("usage-modal-claim-fp-error")
                                    .role(Role::Alert)
                                    .aria_label(err_text.clone())
                                    .test_support()
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(6.))
                                    .bg(palette.danger_bg)
                                    .border_1()
                                    .border_color(palette.danger_border)
                                    .items_center()
                                    .child(
                                        Icon::new(LucideIcon::CircleAlert)
                                            .size(px(14.))
                                            .text_color(palette.danger_fg)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(11.5))
                                            .text_color(palette.danger_fg)
                                            .child(err_text),
                                    ),
                            )
                        })
                        .child(
                            v_flex()
                                .w_full()
                                .px(px(12.))
                                .py(px(9.))
                                .gap(px(4.))
                                .rounded(px(6.))
                                .bg(palette.surface_subtle)
                                .border_1()
                                .border_color(palette.hairline)
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child(format!(
                                            "短码 {short_display}  ·  {} 步  ·  {} Token",
                                            modal.steps_count,
                                            fmt_tokens_compact(modal.total_tokens)
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(palette.text_secondary)
                                        .child("认领后将把该 16 位哈希指纹绑定至目标账号，并将其名下草稿步骤合并归属（零凭据，不含邮箱原文）。"),
                                ),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_secondary)
                                        .child("选择目标本地账号档案"),
                                )
                                .child(if accounts.is_empty() {
                                    div()
                                        .w_full()
                                        .px(px(10.))
                                        .py(px(8.))
                                        .rounded(px(6.))
                                        .bg(palette.surface_subtle)
                                        .border_1()
                                        .border_color(palette.hairline)
                                        .text_size(px(12.))
                                        .text_color(palette.text_muted)
                                        .child("当前尚无可选本地账号，请关闭后点击「新建账号认领」。")
                                        .into_any_element()
                                } else {
                                    h_flex()
                                        .w_full()
                                        .p(px(4.))
                                        .gap(px(4.))
                                        .flex_wrap()
                                        .rounded(px(6.))
                                        .bg(palette.surface_subtle)
                                        .border_1()
                                        .border_color(palette.hairline)
                                        .children(accounts.iter().map(|acc| {
                                            let acc_id = acc.id.clone();
                                            let acc_label = if acc.label.trim().is_empty() {
                                                acc.id.clone()
                                            } else {
                                                acc.label.clone()
                                            };
                                            let selected = modal.target_account_id == acc.id;
                                            let click_id = acc_id.clone();
                                            usage_segment_pill(
                                                SharedString::from(format!(
                                                    "usage-claim-fp-acct-{acc_id}"
                                                )),
                                                SharedString::from(format!(
                                                    "usage.modal.claim_fp.account.{acc_id}"
                                                )),
                                                acc_label,
                                                selected,
                                                !modal.submitting,
                                                palette,
                                                cx,
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(m) =
                                                        this.usage.claim_fp_modal.as_mut()
                                                    {
                                                        m.target_account_id = click_id.clone();
                                                        m.error = None;
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                        }))
                                        .into_any_element()
                                }),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .bg(palette.surface_subtle)
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(usage_btn(
                            "btn-usage-claim-fp-cancel",
                            "usage.modal.claim_fp.cancel",
                            "取消",
                            PanelBtnStyle::Ghost,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| this.close_claim_fingerprint_modal(cx)),
                        ))
                        .child(usage_btn(
                            "btn-usage-claim-fp-submit",
                            "usage.modal.claim_fp.submit",
                            if modal.submitting {
                                "认领中…"
                            } else {
                                "确认认领合并"
                            },
                            PanelBtnStyle::Primary,
                            can_submit,
                            palette,
                            cx.listener(|this, _, _, cx| this.submit_claim_fingerprint_modal(cx)),
                        )),
                );

            overlays.push(
                div()
                    .id("usage-claim-fp-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui_kit::black().opacity(0.55))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_claim_fingerprint_modal(cx)),
                    )
                    .child(dialog)
                    .into_any_element(),
            );
        }

        if let Some(modal) = self.usage.batch_assign_modal.clone() {
            let accounts = self.usage.ledger.accounts.clone();
            let projects = self.usage.dashboard.available_projects.clone();
            let from_raw = self
                .usage_inputs
                .batch_from_date_input
                .read(cx)
                .value()
                .to_string();
            let to_raw = self
                .usage_inputs
                .batch_to_date_input
                .read(cx)
                .value()
                .to_string();
            let from_parsed = parse_yyyy_mm_dd_utc_ms(&from_raw, false);
            let to_parsed = parse_yyyy_mm_dd_utc_ms(&to_raw, true);
            let range_err = match (&from_parsed, &to_parsed) {
                (Ok(Some(f)), Ok(Some(t))) if f > t => {
                    Some("起始日期不能晚于结束日期。".to_string())
                }
                _ => None,
            };
            let live_err = from_parsed
                .as_ref()
                .err()
                .map(|e| format!("起始日期：{e}"))
                .or_else(|| to_parsed.as_ref().err().map(|e| format!("结束日期：{e}")))
                .or(range_err.clone());
            let shown_error = modal.error.clone().or(live_err);
            let has_any_scope = !modal.project_id.trim().is_empty()
                || from_parsed.as_ref().ok().copied().flatten().is_some()
                || to_parsed.as_ref().ok().copied().flatten().is_some();
            let can_submit = !modal.submitting
                && !modal.target_account_id.trim().is_empty()
                && !accounts.is_empty()
                && from_parsed.is_ok()
                && to_parsed.is_ok()
                && range_err.is_none()
                && has_any_scope;

            let dialog = v_flex()
                .id("usage-modal-batch-assign")
                .role(Role::Dialog)
                .aria_label("批量补标历史会话归属")
                .accessibility_id("usage.modal.batch_assign.dialog")
                .test_support()
                .w(px(540.))
                .max_h(px(660.))
                .rounded(px(10.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border_strong)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(14.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child("批量补标历史会话归属"),
                        )
                        .child(Self::render_status_badge(
                            "usage-modal-batch-assign-badge",
                            SemanticTone::Neutral,
                            "按条件安全补标",
                            palette,
                        )),
                )
                .child(
                    v_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(18.))
                        .py(px(14.))
                        .gap(px(12.))
                        .when_some(shown_error, |this, err_text| {
                            this.child(
                                h_flex()
                                    .id("usage-modal-batch-assign-error")
                                    .role(Role::Alert)
                                    .aria_label(err_text.clone())
                                    .test_support()
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(6.))
                                    .bg(palette.danger_bg)
                                    .border_1()
                                    .border_color(palette.danger_border)
                                    .items_center()
                                    .child(
                                        Icon::new(LucideIcon::CircleAlert)
                                            .size(px(14.))
                                            .text_color(palette.danger_fg)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(11.5))
                                            .text_color(palette.danger_fg)
                                            .child(err_text),
                                    ),
                            )
                        })
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_secondary)
                                        .child("目标本地账号（必填）"),
                                )
                                .child(if accounts.is_empty() {
                                    div()
                                        .w_full()
                                        .px(px(10.))
                                        .py(px(8.))
                                        .rounded(px(6.))
                                        .bg(palette.surface_subtle)
                                        .border_1()
                                        .border_color(palette.hairline)
                                        .text_size(px(12.))
                                        .text_color(palette.text_muted)
                                        .child("请先在账号页新增至少一个本地账号档案。")
                                        .into_any_element()
                                } else {
                                    h_flex()
                                        .w_full()
                                        .p(px(4.))
                                        .gap(px(4.))
                                        .flex_wrap()
                                        .rounded(px(6.))
                                        .bg(palette.surface_subtle)
                                        .border_1()
                                        .border_color(palette.hairline)
                                        .children(accounts.iter().map(|acc| {
                                            let acc_id = acc.id.clone();
                                            let acc_label = if acc.label.trim().is_empty() {
                                                acc.id.clone()
                                            } else {
                                                acc.label.clone()
                                            };
                                            let selected = modal.target_account_id == acc.id;
                                            let click_id = acc_id.clone();
                                            usage_segment_pill(
                                                SharedString::from(format!(
                                                    "usage-batch-acct-{acc_id}"
                                                )),
                                                SharedString::from(format!(
                                                    "usage.modal.batch_assign.account.{acc_id}"
                                                )),
                                                acc_label,
                                                selected,
                                                !modal.submitting,
                                                palette,
                                                cx,
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(m) =
                                                        this.usage.batch_assign_modal.as_mut()
                                                    {
                                                        m.target_account_id = click_id.clone();
                                                        m.error = None;
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                        }))
                                        .into_any_element()
                                }),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_secondary)
                                        .child("限定项目范围（可选，须与日期至少择一）"),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .p(px(4.))
                                        .gap(px(4.))
                                        .flex_wrap()
                                        .rounded(px(6.))
                                        .bg(palette.surface_subtle)
                                        .border_1()
                                        .border_color(palette.hairline)
                                        .child(usage_segment_pill(
                                            "usage-batch-project-all",
                                            "usage.modal.batch_assign.project.all",
                                            "不限项目",
                                            modal.project_id.trim().is_empty(),
                                            !modal.submitting,
                                            palette,
                                            cx,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(m) =
                                                    this.usage.batch_assign_modal.as_mut()
                                                {
                                                    m.project_id.clear();
                                                    m.error = None;
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                        .children(projects.iter().enumerate().map(|(idx, opt)| {
                                            let pid = opt.project_id.clone();
                                            let label = if opt.label.trim().is_empty() {
                                                opt.project_id.clone()
                                            } else {
                                                opt.label.clone()
                                            };
                                            let selected = modal.project_id == opt.project_id;
                                            let click_pid = pid.clone();
                                            usage_segment_pill(
                                                SharedString::from(format!(
                                                    "usage-batch-project-{idx}"
                                                )),
                                                SharedString::from(format!(
                                                    "usage.modal.batch_assign.project.{pid}"
                                                )),
                                                label,
                                                selected,
                                                !modal.submitting,
                                                palette,
                                                cx,
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(m) =
                                                        this.usage.batch_assign_modal.as_mut()
                                                    {
                                                        m.project_id = click_pid.clone();
                                                        m.error = None;
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .gap(px(10.))
                                .child(div().flex_1().child(render_labeled_input(
                                    "usage-input-batch-from-date",
                                    "usage.modal.batch_assign.from_date",
                                    "起始日期（YYYY-MM-DD，可选）",
                                    Some("按 UTC 00:00:00.000 起算"),
                                    &self.usage_inputs.batch_from_date_input,
                                    modal.submitting,
                                    palette,
                                )))
                                .child(div().flex_1().child(render_labeled_input(
                                    "usage-input-batch-to-date",
                                    "usage.modal.batch_assign.to_date",
                                    "结束日期（YYYY-MM-DD，可选）",
                                    Some("按 UTC 23:59:59.999 截止"),
                                    &self.usage_inputs.batch_to_date_input,
                                    modal.submitting,
                                    palette,
                                ))),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .px(px(12.))
                                .py(px(9.))
                                .gap(px(4.))
                                .rounded(px(6.))
                                .bg(palette.surface_subtle)
                                .border_1()
                                .border_color(palette.hairline)
                                .child(
                                    Checkbox::new("usage-batch-only-unattributed")
                                        .accessibility_id(
                                            "usage.modal.batch_assign.only_unattributed",
                                        )
                                        .accessibility_label("仅覆盖历史未归属")
                                        .label("仅覆盖历史未归属")
                                        .checked(modal.only_unattributed)
                                        .disabled(modal.submitting)
                                        .on_click(cx.listener(|this, checked, _, cx| {
                                            if let Some(m) =
                                                this.usage.batch_assign_modal.as_mut()
                                            {
                                                m.only_unattributed = *checked;
                                                m.error = None;
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(palette.text_muted)
                                        .child("默认勾选以保护已有归属的历史步骤；取消勾选将改写匹配条件内的全部归属。"),
                                ),
                        )
                        .when(!has_any_scope, |this| {
                            this.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(palette.text_muted)
                                    .child("提示：须至少选择一个项目范围或填写起始/结束日期之一，才可执行批量补标。"),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .bg(palette.surface_subtle)
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(usage_btn(
                            "btn-usage-batch-assign-cancel",
                            "usage.modal.batch_assign.cancel",
                            "取消",
                            PanelBtnStyle::Ghost,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| this.close_batch_assign_modal(cx)),
                        ))
                        .child(usage_btn(
                            "btn-usage-batch-assign-submit",
                            "usage.modal.batch_assign.submit",
                            if modal.submitting {
                                "补标中…"
                            } else {
                                "执行批量补标"
                            },
                            PanelBtnStyle::Primary,
                            can_submit,
                            palette,
                            cx.listener(|this, _, _, cx| this.submit_batch_assign_modal(cx)),
                        )),
                );

            overlays.push(
                div()
                    .id("usage-batch-assign-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui_kit::black().opacity(0.55))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_batch_assign_modal(cx)),
                    )
                    .child(dialog)
                    .into_any_element(),
            );
        }

        if let Some(modal) = self.usage.adjust_attribution_modal.clone() {
            let snap_opt = self.resolve_selected_session_snapshot();
            let segments = snap_opt
                .as_ref()
                .map(|s| s.account_segments.clone())
                .unwrap_or_default();
            let total_steps = snap_opt
                .as_ref()
                .map(|s| {
                    if !s.step_series.is_empty() {
                        s.step_series.len() as u64
                    } else {
                        s.turns.iter().map(|t| t.steps.len() as u64).sum()
                    }
                })
                .unwrap_or(0);
            let subagent_count = snap_opt.as_ref().map(|s| s.subagent_count).unwrap_or(0);
            let mode = modal.mode;
            let sid_for_restore = modal.session_id.clone();

            let mut target_options: Vec<(String, String)> =
                vec![("unattributed".to_string(), "未归属".to_string())];
            for acc in &self.usage.ledger.accounts {
                target_options.push((
                    acc.id.clone(),
                    fmt_account_display(&acc.id, &self.usage.ledger.accounts),
                ));
            }

            let dialog = v_flex()
                .id("usage-modal-adjust-attribution")
                .role(Role::Dialog)
                .aria_label("调整会话账号归属与补标")
                .accessibility_id("usage.modal.adjust_attribution.dialog")
                .test_support()
                .w(px(540.))
                .max_h(px(640.))
                .rounded(px(10.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border_strong)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(14.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child("调整归属 / 补标"),
                        )
                        .child(usage_btn(
                            "btn-usage-adjust-close",
                            "usage.modal.adjust_attribution.close",
                            "关闭",
                            PanelBtnStyle::Ghost,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.usage.adjust_attribution_modal = None;
                                cx.notify();
                            }),
                        )),
                )
                .child(
                    v_flex()
                        .w_full()
                        .p(px(18.))
                        .gap(px(12.))
                        .overflow_y_scrollbar()
                        .child(
                            h_flex()
                                .id("usage-adjust-mode-tabs")
                                .p(px(2.))
                                .gap(px(2.))
                                .rounded(px(6.))
                                .bg(palette.surface_subtle)
                                .border_1()
                                .border_color(palette.hairline)
                                .children(
                                    [
                                        (AttributionRangeMode::StepRange, "按步数区间", "btn-usage-adjust-mode-range"),
                                        (AttributionRangeMode::Segment, "按已有阶段", "btn-usage-adjust-mode-seg"),
                                        (AttributionRangeMode::WholeSession, "整条会话", "btn-usage-adjust-mode-whole"),
                                    ]
                                    .into_iter()
                                    .map(|(m, label, id)| {
                                        let active = mode == m;
                                        Button::new(id)
                                            .label(label)
                                            .selected(active)
                                            .toggled(active)
                                            .disabled(modal.submitting)
                                            .ghost()
                                            .flex_1()
                                            .h(px(28.))
                                            .rounded(px(5.))
                                            .when(active, |b| {
                                                b.bg(palette.surface)
                                                    .border_1()
                                                    .border_color(palette.border_default)
                                                    .text_color(palette.text_primary)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(st) =
                                                    this.usage.adjust_attribution_modal.as_mut()
                                                {
                                                    st.mode = m;
                                                    st.error = None;
                                                    cx.notify();
                                                }
                                            }))
                                    }),
                                ),
                        )
                        .when(mode == AttributionRangeMode::Segment, |col| {
                            col.child(if segments.is_empty() {
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child("当前会话暂无分段记录，请改用「按步数区间」或「整条会话」。")
                                    .into_any_element()
                            } else {
                                v_flex()
                                    .w_full()
                                    .gap(px(6.))
                                    .children(segments.iter().map(|seg| {
                                        let selected = modal.selected_segment_index
                                            == Some(seg.segment_index as usize);
                                        let s_idx = seg.segment_index as usize;
                                        let st = seg.start_step_idx;
                                        let en = seg.end_step_idx;
                                        let lbl = format!(
                                            "第 {st}–{en} 步 · {}（{} 步）",
                                            fmt_account_display(
                                                &seg.account_id,
                                                &self.usage.ledger.accounts
                                            ),
                                            seg.steps_count
                                        );
                                        Button::new(SharedString::from(format!(
                                            "btn-usage-adjust-seg-{s_idx}"
                                        )))
                                        .label(lbl)
                                        .selected(selected)
                                        .toggled(selected)
                                        .disabled(modal.submitting)
                                        .secondary()
                                        .w_full()
                                        .h(px(32.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(if selected {
                                            palette.accent
                                        } else {
                                            palette.hairline
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(m) =
                                                this.usage.adjust_attribution_modal.as_mut()
                                            {
                                                m.selected_segment_index = Some(s_idx);
                                                m.error = None;
                                            }
                                            this.usage_inputs
                                                .adjust_start_step
                                                .update(cx, |inp, cx| {
                                                    inp.set_value(st.to_string(), window, cx);
                                                });
                                            this.usage_inputs
                                                .adjust_end_step
                                                .update(cx, |inp, cx| {
                                                    inp.set_value(en.to_string(), window, cx);
                                                });
                                            cx.notify();
                                        }))
                                    }))
                                    .into_any_element()
                            })
                        })
                        .when(
                            matches!(
                                mode,
                                AttributionRangeMode::StepRange | AttributionRangeMode::Segment
                            ),
                            |col| {
                                col.child(
                                    h_flex()
                                        .w_full()
                                        .gap(px(10.))
                                        .child(div().flex_1().child(render_labeled_input(
                                            "usage-input-adjust-start",
                                            "usage.modal.adjust_attribution.start_step",
                                            "起始步号",
                                            None,
                                            &self.usage_inputs.adjust_start_step,
                                            modal.submitting,
                                            palette,
                                        )))
                                        .child(div().flex_1().child(render_labeled_input(
                                            "usage-input-adjust-end",
                                            "usage.modal.adjust_attribution.end_step",
                                            "结束步号",
                                            None,
                                            &self.usage_inputs.adjust_end_step,
                                            modal.submitting,
                                            palette,
                                        ))),
                                )
                            },
                        )
                        .when(mode == AttributionRangeMode::WholeSession, |col| {
                            col.child(
                                v_flex()
                                    .w_full()
                                    .p(px(10.))
                                    .gap(px(6.))
                                    .rounded(px(6.))
                                    .bg(palette.warning_bg)
                                    .border_1()
                                    .border_color(palette.warning_border)
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.warning_fg)
                                            .child(format!(
                                                "影响范围预览：将修改 {total_steps} 步{}",
                                                if modal.cascade_subagents && subagent_count > 0 {
                                                    format!(" + {subagent_count} 个下属子 Agent")
                                                } else {
                                                    String::new()
                                                }
                                            )),
                                    )
                                    .when(subagent_count > 0, |c| {
                                        c.child(
                                            Checkbox::new("chk-usage-adjust-cascade")
                                                .label(format!(
                                                    "同时应用到下属 {subagent_count} 个子 Agent"
                                                ))
                                                .checked(modal.cascade_subagents)
                                                .disabled(modal.submitting)
                                                .small()
                                                .on_click(cx.listener(
                                                    |this, next: &bool, _, cx| {
                                                        if let Some(m) = this
                                                            .usage
                                                            .adjust_attribution_modal
                                                            .as_mut()
                                                        {
                                                            m.cascade_subagents = *next;
                                                            this.usage.assign_cascade_subagents = *next;
                                                            this.queue_ui_preferences_save(cx);
                                                            cx.notify();
                                                        }
                                                    },
                                                )),
                                        )
                                    }),
                            )
                        })
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_secondary)
                                        .child("目标账号归属"),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .gap(px(6.))
                                        .flex_wrap()
                                        .children(target_options.into_iter().map(|(aid, lbl)| {
                                            let is_sel = modal.target_account_id == aid;
                                            let aid_click = aid.clone();
                                            Button::new(SharedString::from(format!(
                                                "btn-usage-adjust-target-{aid}"
                                            )))
                                            .label(lbl)
                                            .selected(is_sel)
                                            .toggled(is_sel)
                                            .disabled(modal.submitting)
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(if is_sel {
                                                palette.accent
                                            } else {
                                                palette.hairline
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(m) =
                                                    this.usage.adjust_attribution_modal.as_mut()
                                                {
                                                    m.target_account_id = aid_click.clone();
                                                    m.error = None;
                                                    cx.notify();
                                                }
                                            }))
                                        })),
                                ),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .pt(px(10.))
                                .border_t_1()
                                .border_color(palette.hairline)
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_secondary)
                                        .child("按原始指纹 / 基线还原"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(palette.text_muted)
                                        .child("清除该会话的手动覆盖记录，按每步采集时记录的登录指纹与账本启用基线精确还原归属。"),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.))
                                        .child(if modal.restore_confirming {
                                            usage_btn(
                                                "btn-usage-adjust-restore-confirm",
                                                "usage.modal.adjust_attribution.restore_confirm",
                                                "确认按指纹/基线还原",
                                                PanelBtnStyle::Warning,
                                                !modal.submitting,
                                                palette,
                                                cx.listener(move |this, _, _, cx| {
                                                    let cascade = this
                                                        .usage
                                                        .adjust_attribution_modal
                                                        .as_ref()
                                                        .map(|m| m.cascade_subagents)
                                                        .unwrap_or(true);
                                                    this.restore_usage_session_attribution(
                                                        sid_for_restore.clone(),
                                                        cascade,
                                                        cx,
                                                    );
                                                }),
                                            )
                                        } else {
                                            usage_btn(
                                                "btn-usage-adjust-restore",
                                                "usage.modal.adjust_attribution.restore",
                                                "按原始指纹/基线还原",
                                                PanelBtnStyle::Secondary,
                                                !modal.submitting,
                                                palette,
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(m) = this
                                                        .usage
                                                        .adjust_attribution_modal
                                                        .as_mut()
                                                    {
                                                        m.restore_confirming = true;
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                        }),
                                ),
                        )
                        .when_some(modal.error.clone(), |col, err| {
                            col.child(
                                div()
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded(px(6.))
                                    .bg(palette.danger_bg)
                                    .text_size(px(12.))
                                    .text_color(palette.danger_fg)
                                    .child(err),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .justify_end()
                        .gap(px(8.))
                        .child(usage_btn(
                            "btn-usage-adjust-cancel",
                            "usage.modal.adjust_attribution.cancel",
                            "取消",
                            PanelBtnStyle::Ghost,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.usage.adjust_attribution_modal = None;
                                cx.notify();
                            }),
                        ))
                        .child(usage_btn(
                            "btn-usage-adjust-submit",
                            "usage.modal.adjust_attribution.submit",
                            if modal.submitting {
                                "提交中…"
                            } else {
                                "确认调整归属"
                            },
                            PanelBtnStyle::Primary,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.submit_adjust_attribution_modal(cx);
                            }),
                        )),
                );

            overlays.push(
                div()
                    .id("usage-adjust-attribution-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui_kit::black().opacity(0.55))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this
                                .usage
                                .adjust_attribution_modal
                                .as_ref()
                                .is_some_and(|m| !m.submitting)
                            {
                                this.usage.adjust_attribution_modal = None;
                                cx.notify();
                            }
                        }),
                    )
                    .child(dialog)
                    .into_any_element(),
            );
        }

        if let Some(modal) = self.usage.reset_ledger_modal.clone() {
            let dialog = v_flex()
                .id("usage-modal-reset-ledger")
                .role(Role::Dialog)
                .aria_label("清空并重设记账起点确认")
                .accessibility_id("usage.modal.reset_ledger.dialog")
                .test_support()
                .w(px(480.))
                .rounded(px(10.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.danger_border)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(14.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Icon::new(LucideIcon::TriangleAlert)
                                .size(px(16.))
                                .text_color(palette.danger_fg),
                        )
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.danger_fg)
                                .child("清空并重设记账起点"),
                        ),
                )
                .child(
                    v_flex()
                        .w_full()
                        .p(px(18.))
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .line_height(px(19.))
                                .text_color(palette.text_primary)
                                .child("此操作将自动把当前账本完整备份至 data/usage/backups/reset-<ts>/，保留所有账号档案、指纹绑定与价目设置，并将记账起点重设为当前时刻。"),
                        )
                        .child(
                            Checkbox::new("chk-usage-reset-clear-snapshots")
                                .accessibility_id("usage.modal.reset_ledger.clear_snapshots")
                                .label("同时清空历史额度快照（默认勾选）")
                                .checked(modal.clear_quota_snapshots)
                                .disabled(modal.submitting)
                                .on_click(cx.listener(|this, next: &bool, _, cx| {
                                    if let Some(m) = this.usage.reset_ledger_modal.as_mut() {
                                        m.clear_quota_snapshots = *next;
                                        cx.notify();
                                    }
                                })),
                        )
                        .when_some(modal.error.clone(), |col, err| {
                            col.child(
                                div()
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded(px(6.))
                                    .bg(palette.danger_bg)
                                    .text_size(px(12.))
                                    .text_color(palette.danger_fg)
                                    .child(err),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(18.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .justify_end()
                        .gap(px(8.))
                        .child(usage_btn(
                            "btn-usage-reset-ledger-cancel",
                            "usage.modal.reset_ledger.cancel",
                            "取消",
                            PanelBtnStyle::Ghost,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.usage.reset_ledger_modal = None;
                                cx.notify();
                            }),
                        ))
                        .child(usage_btn(
                            "btn-usage-reset-ledger-confirm",
                            "usage.modal.reset_ledger.confirm",
                            if modal.submitting {
                                "备份并清空中…"
                            } else {
                                "确认备份并清空"
                            },
                            PanelBtnStyle::Danger,
                            !modal.submitting,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.submit_reset_usage_ledger_modal(cx);
                            }),
                        )),
                );

            overlays.push(
                div()
                    .id("usage-reset-ledger-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui_kit::black().opacity(0.55))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this
                                .usage
                                .reset_ledger_modal
                                .as_ref()
                                .is_some_and(|m| !m.submitting)
                            {
                                this.usage.reset_ledger_modal = None;
                                cx.notify();
                            }
                        }),
                    )
                    .child(dialog)
                    .into_any_element(),
            );
        }

        overlays
    }
}
