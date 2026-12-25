use crate::{
    model::{
        UsageDashboard, UsageFilters, UsageLedger, UsageSessionDetail, UsageSubView,
        fmt_account_display, fmt_opt_ms_sec, fmt_opt_tps, fmt_tokens_compact, precision_badge_text,
    },
    panel::{ControlPanelView, PanelBtnStyle},
    state::{Page, SemanticTone},
    theme::PanelPalette,
};
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName as LucideIcon,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _,
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        live_region::LiveRegion,
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const ALLOWED_OVERLAY_SLOTS: [&str; 6] = [
    "ctx_pct",
    "cache_pct",
    "tps",
    "ttft",
    "account",
    "family_share",
];

fn extract_reply_error(res: &Result<Value, String>, fallback: &str) -> Option<String> {
    match res {
        Err(transport_err) => Some(if transport_err.trim().is_empty() {
            fallback.to_string()
        } else {
            transport_err.clone()
        }),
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
                let suggestion = err_obj
                    .get("suggestion")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if suggestion.is_empty() {
                    Some(format!("{msg}（{code}）"))
                } else {
                    Some(format!("{msg}（{code}） {suggestion}"))
                }
            } else {
                let msg = val
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or(fallback);
                Some(msg.to_string())
            }
        }
    }
}

/// Strips explicit `null` entries inside JSON objects for `#[serde(default)]` structs so that
/// non-`Option` fields with `#[serde(default)]` fall back cleanly to defaults while `Option<T>`
/// fields still deserialize to `None`.
fn scrub_null_object_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            for v in map.values_mut() {
                scrub_null_object_keys(v);
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                scrub_null_object_keys(item);
            }
        }
        _ => {}
    }
}

pub(crate) fn usage_range_display_label(range: &str) -> &'static str {
    match range {
        "today" => "今日",
        "24h" => "近 24 小时",
        "7d" => "近 7 天",
        "30d" => "近 30 天",
        "all" => "全部",
        _ => "自定义",
    }
}

fn try_parse_ledger_owned(mut raw: Value) -> Option<UsageLedger> {
    let obj = raw.as_object()?;
    if obj.is_empty() || !obj.contains_key("active_account_id") {
        return None;
    }
    scrub_null_object_keys(&mut raw);
    serde_json::from_value::<UsageLedger>(raw).ok()
}

fn parse_dashboard_value(mut data: Value) -> Result<(UsageDashboard, Option<UsageLedger>), String> {
    let embedded_ledger = data
        .as_object_mut()
        .and_then(|obj| obj.remove("ledger"))
        .and_then(try_parse_ledger_owned);
    scrub_null_object_keys(&mut data);
    let dashboard = serde_json::from_value::<UsageDashboard>(data)
        .map_err(|e| format!("用量仪表盘数据格式异常：{e}"))?;
    Ok((dashboard, embedded_ledger))
}

fn parse_session_detail_value(mut data: Value) -> Result<Option<UsageSessionDetail>, String> {
    let Some(obj) = data.as_object() else {
        return Ok(None);
    };
    if obj.is_empty() {
        return Ok(None);
    }
    scrub_null_object_keys(&mut data);
    serde_json::from_value::<UsageSessionDetail>(data)
        .map(Some)
        .map_err(|e| format!("会话详情数据格式异常：{e}"))
}

fn build_dashboard_query_payload(
    filters: &UsageFilters,
    speed_mode: &str,
    force_refresh: bool,
) -> Value {
    let mut payload = json!({
        "range": filters.range,
        "model": filters.model,
        "account_id": filters.account_id,
        "workspace": filters.workspace,
        "search": filters.search,
        "speed_mode": speed_mode,
        "force_refresh": force_refresh,
    });
    if let Some(obj) = payload.as_object_mut() {
        let lifecycle = filters.lifecycle_state.trim();
        if !lifecycle.is_empty() && !lifecycle.eq_ignore_ascii_case("all") {
            obj.insert("lifecycle_state".to_string(), json!(lifecycle));
        }
        let tag = filters.tag.trim();
        if !tag.is_empty() {
            obj.insert("tag".to_string(), json!(tag));
        }
        if filters.include_excluded {
            obj.insert("include_excluded".to_string(), json!(true));
        }
    }
    payload
}

impl ControlPanelView {
    fn accounts_probe_timer_active(&self) -> bool {
        self.state.page == Page::Usage
            && self.usage.sub_view == UsageSubView::Accounts
            && self.usage.loaded
            && self.usage.ledger.quota_auto_cli
            && self.usage.quota_probe_interval_min > 0
            && self
                .usage
                .ledger
                .auto_probe_status
                .as_ref()
                .and_then(|s| s.next_due_ms)
                .is_some_and(|d| d > 0)
    }

    pub fn refresh_usage_ledger_quietly(&mut self, now_ms: u64, cx: &mut Context<Self>) {
        if !self.usage.should_auto_refresh_accounts_ledger(now_ms) {
            return;
        }
        self.usage.accounts_quiet_refreshing = true;
        self.usage.record_auto_probe_refresh_attempt(now_ms);

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("GetUsageLedger", json!({}))
            })
            .await;

            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    panel.usage.accounts_quiet_refreshing = false;
                    if let Ok(mut val) = res
                        && val.get("ok").and_then(Value::as_bool) == Some(true)
                        && let Some(data) = val.as_object_mut().and_then(|o| o.remove("data"))
                        && let Some(ledger) = try_parse_ledger_owned(data)
                    {
                        panel.usage.apply_refreshed_ledger(ledger);
                    }
                    panel.sync_usage_ttl_timer(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn sync_usage_ttl_views(&self, palette: PanelPalette, cx: &mut Context<Self>) {
        let base_ttl = self.usage.dashboard.active_context.ttl_remaining_sec;
        let loaded_at = self.usage.dashboard_loaded_at;
        let src = self.usage.dashboard.active_context.ttl_source.as_str();
        let warn_sec = self.usage.ttl_warn_sec;
        self.usage_ttl_overview_view.update(cx, |view, cx| {
            view.sync(base_ttl, loaded_at, src, warn_sec, palette, cx);
        });
        self.usage_ttl_cache_view.update(cx, |view, cx| {
            view.sync(base_ttl, loaded_at, src, warn_sec, palette, cx);
        });
    }

    /// Starts or cancels the lightweight 1-second TTL countdown ticker (Overview) and
    /// the 5-second auto-probe countdown & quiet ledger refresher (Accounts).
    /// Leaving the page, hiding the window, or disabling the feature drops the tasks immediately.
    pub(crate) fn sync_usage_ttl_timer(&mut self, cx: &mut Context<Self>) {
        let should_run = self.window_visible
            && self.state.page == Page::Usage
            && self.usage.sub_view == UsageSubView::Overview
            && self
                .usage
                .effective_ttl_remaining_sec()
                .is_some_and(|sec| sec > 0);
        if !should_run {
            self._usage_ttl_timer = None;
        } else if self._usage_ttl_timer.is_none() {
            self._usage_ttl_timer = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let keep_going = match this.upgrade() {
                        Some(entity) => entity.update(cx, |panel, cx| {
                            let active = panel.window_visible
                                && panel.state.page == Page::Usage
                                && panel.usage.sub_view == UsageSubView::Overview
                                && panel
                                    .usage
                                    .effective_ttl_remaining_sec()
                                    .is_some_and(|sec| sec > 0);
                            if !active {
                                panel._usage_ttl_timer = None;
                            }
                            // Tick only the isolated child TTL pill entities (no root cx.notify()).
                            panel.usage_ttl_overview_view.update(cx, |v, cx| v.tick(cx));
                            panel.usage_ttl_cache_view.update(cx, |v, cx| v.tick(cx));
                            active
                        }),
                        None => false,
                    };
                    if !keep_going {
                        break;
                    }
                }
            }));
        }

        if !self.window_visible || !self.accounts_probe_timer_active() {
            self.accounts_probe_timer_gen = self.accounts_probe_timer_gen.wrapping_add(1);
            self._accounts_probe_timer = None;
        } else if self._accounts_probe_timer.is_none() {
            self.accounts_probe_timer_gen = self.accounts_probe_timer_gen.wrapping_add(1);
            let timer_gen = self.accounts_probe_timer_gen;
            self._accounts_probe_timer = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                    let keep_going = match this.upgrade() {
                        Some(entity) => entity.update(cx, |panel, cx| {
                            if panel.accounts_probe_timer_gen != timer_gen {
                                return false;
                            }
                            let active =
                                panel.window_visible && panel.accounts_probe_timer_active();
                            if !active {
                                panel.accounts_probe_timer_gen =
                                    panel.accounts_probe_timer_gen.wrapping_add(1);
                                panel._accounts_probe_timer = None;
                                return false;
                            }
                            let now_ms = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
                                .unwrap_or(0);
                            if panel.usage.should_auto_refresh_accounts_ledger(now_ms) {
                                panel.refresh_usage_ledger_quietly(now_ms, cx);
                            } else {
                                cx.notify();
                            }
                            true
                        }),
                        None => false,
                    };
                    if !keep_going {
                        break;
                    }
                }
            }));
        }
    }

    pub fn set_usage_banner(
        &mut self,
        tone: SemanticTone,
        msg: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.usage.banner = Some((tone, msg.into()));
        cx.notify();
    }

    pub fn reload_usage_dashboard(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        if self.usage.loading || self.usage.snapshot_delete.is_submitting() {
            return;
        }
        self.usage.loading = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let filters = self.usage.query_filters();
        let speed_mode = self.usage.speed_mode.clone();
        let dashboard_payload = build_dashboard_query_payload(&filters, &speed_mode, force_refresh);

        cx.spawn(async move |this, cx| {
            let (dash_res, ledger_res, settings_res) =
                crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let d = dispatcher("GetUsageDashboard", dashboard_payload);
                    let has_embedded_ledger = d
                        .as_ref()
                        .ok()
                        .filter(|v| v.get("ok").and_then(Value::as_bool) == Some(true))
                        .and_then(|v| v.pointer("/data/ledger"))
                        .and_then(Value::as_object)
                        .is_some_and(|o| o.contains_key("active_account_id"));
                    let l = if has_embedded_ledger {
                        None
                    } else {
                        Some(dispatcher("GetUsageLedger", json!({})))
                    };
                    let s = dispatcher("GetSettings", json!({}));
                    (d, l, s)
                })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.loading = false;
                    if panel.state.page == Page::Usage
                        && (panel.usage.query_filters() != filters
                            || panel.usage.speed_mode != speed_mode)
                    {
                        panel.reload_usage_dashboard(false, cx);
                        return;
                    }

                    // 1. Sync `usage.*` overlay & warning threshold config from GetSettings if present.
                    if let Ok(settings_val) = &settings_res
                        && settings_val.get("ok").and_then(Value::as_bool) == Some(true)
                        && let Some(data) = settings_val.get("data")
                    {
                        let usage_cfg = data
                            .pointer("/requested/settings/usage")
                            .or_else(|| data.pointer("/effective/usage"))
                            .or_else(|| data.get("usage"));
                        if let Some(u) = usage_cfg.and_then(Value::as_object) {
                            if let Some(enabled) = u.get("overlay_enabled").and_then(Value::as_bool)
                            {
                                panel.usage.overlay_enabled = enabled;
                            }
                            if let Some(slots) = u.get("overlay_slots").and_then(Value::as_array) {
                                let parsed: Vec<String> = slots
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .filter(|s| ALLOWED_OVERLAY_SLOTS.contains(s))
                                    .map(String::from)
                                    .collect();
                                panel.usage.overlay_slots = parsed;
                            }
                            if let Some(warn_pct) =
                                u.get("compact_warn_pct").and_then(Value::as_u64)
                            {
                                panel.usage.compact_warn_pct = warn_pct.clamp(1, 100) as u8;
                            }
                            if let Some(ttl_sec) = u.get("ttl_warn_sec").and_then(Value::as_u64) {
                                panel.usage.ttl_warn_sec = ttl_sec.clamp(30, 3600);
                            }
                            if let Some(override_sec) =
                                u.get("ttl_override_sec").and_then(Value::as_u64)
                            {
                                panel.usage.ttl_override_sec =
                                    if (60..=3600).contains(&override_sec) {
                                        override_sec
                                    } else {
                                        0
                                    };
                            }
                            if let Some(interval_min) =
                                u.get("quota_probe_interval_min").and_then(Value::as_u64)
                            {
                                panel.usage.quota_probe_interval_min =
                                    if interval_min <= 60 { interval_min } else { 5 };
                            }
                        }
                    }

                    // 2. Parse GetUsageDashboard (consuming embedded ledger) and fallback ledger only if requested.
                    let explicit_ledger = match ledger_res {
                        Some(Ok(mut val))
                            if val.get("ok").and_then(Value::as_bool) == Some(true) =>
                        {
                            val.as_object_mut()
                                .and_then(|o| o.remove("data"))
                                .and_then(try_parse_ledger_owned)
                                .map(Ok)
                        }
                        Some(other) => extract_reply_error(&other, "读取账号账本失败。").map(Err),
                        None => None,
                    };
                    let mut ledger_err_opt: Option<String> = None;
                    let explicit_ledger_ok = match explicit_ledger {
                        Some(Ok(l)) => Some(l),
                        Some(Err(e)) => {
                            ledger_err_opt = Some(e);
                            None
                        }
                        None => None,
                    };

                    if let Some(err_msg) =
                        extract_reply_error(&dash_res, "读取用量统计失败，请检查本地索引或配置。")
                    {
                        if let Some(ledger) = explicit_ledger_ok {
                            panel.usage.ledger = ledger;
                        }
                        panel.usage.banner = Some((SemanticTone::Danger, err_msg));
                    } else if let Ok(mut val) = dash_res {
                        let raw_data = val
                            .as_object_mut()
                            .and_then(|o| o.remove("data"))
                            .unwrap_or_else(|| json!({}));
                        match parse_dashboard_value(raw_data) {
                            Ok((dashboard, embedded_ledger)) => {
                                panel.usage.dashboard = dashboard;
                                let ledger = explicit_ledger_ok.or(embedded_ledger);
                                let ledger_known = ledger.is_some();
                                if let Some(ledger) = ledger {
                                    panel.usage.apply_refreshed_ledger(ledger);
                                }
                                if panel.reconcile_usage_preferences(ledger_known, cx)
                                    && panel.state.page == Page::Usage
                                {
                                    panel.reload_usage_dashboard(false, cx);
                                    return;
                                }
                                panel.usage.dashboard_loaded_at = Some(Instant::now());
                                panel.usage.loaded = true;
                                let palette = PanelPalette::of(cx);
                                panel.sync_usage_ttl_views(palette, cx);
                                panel.sync_usage_ttl_timer(cx);
                                if matches!(panel.usage.banner, Some((SemanticTone::Danger, _))) {
                                    panel.usage.banner = None;
                                }

                                // Auto-select first session if none selected yet.
                                let needs_auto_select = panel
                                    .usage
                                    .selected_session_id
                                    .as_deref()
                                    .is_none_or(|s| s.trim().is_empty());
                                if needs_auto_select {
                                    let first_id = panel
                                        .usage
                                        .dashboard
                                        .sessions
                                        .iter()
                                        .find(|s| !s.session_id.trim().is_empty())
                                        .map(|s| s.session_id.clone())
                                        .or_else(|| {
                                            let active_id = panel
                                                .usage
                                                .dashboard
                                                .active_context
                                                .session_id
                                                .trim();
                                            (!active_id.is_empty()).then(|| active_id.to_string())
                                        });
                                    if let Some(sid) = first_id {
                                        panel.select_usage_session(sid, None, cx);
                                    }
                                }
                            }
                            Err(parse_err) => {
                                if let Some(ledger) = explicit_ledger_ok {
                                    panel.usage.ledger = ledger;
                                }
                                panel.usage.banner = Some((SemanticTone::Danger, parse_err));
                            }
                        }
                    }

                    if let Some(ledger_err) = ledger_err_opt
                        && panel.usage.banner.is_none()
                    {
                        panel.usage.banner = Some((SemanticTone::Warning, ledger_err));
                    }

                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn select_usage_session(
        &mut self,
        session_id: String,
        highlight_turn: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = session_id.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let session_changed = self.usage.selected_session_id.as_deref() != Some(trimmed.as_str());
        self.usage.selected_session_id = Some(trimmed.clone());
        if session_changed {
            self.usage.expanded_turns.clear();
            self.usage.curve_session_id = Some(trimmed.clone());
            self.usage.curve_viewport = crate::usage_state::SessionCurveViewport::default();
        }
        self.usage.highlighted_turn = highlight_turn;
        if let Some(turn) = highlight_turn {
            self.usage.expanded_turns.insert(turn);
        }
        self.usage.session_loading = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = trimmed;
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("GetUsageSession", json!({ "session_id": req_id }))
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.session_loading = false;
                    if let Some(err_msg) = extract_reply_error(&res, "读取会话钻取详情失败。")
                    {
                        panel.usage.banner = Some((SemanticTone::Danger, err_msg));
                    } else if let Ok(mut val) = res {
                        let raw_data = val
                            .as_object_mut()
                            .and_then(|o| o.remove("data"))
                            .unwrap_or_else(|| json!({}));
                        match parse_session_detail_value(raw_data) {
                            Ok(Some(detail)) => {
                                if panel.usage.selected_session_id.as_deref()
                                    == Some(detail.session_id.as_str())
                                    || detail.session_id.is_empty()
                                {
                                    if let Some(turn) = highlight_turn {
                                        panel.usage.expanded_turns.insert(turn);
                                    } else if panel.usage.expanded_turns.is_empty()
                                        && let Some(last_turn) =
                                            detail.turns.last().map(|t| t.turn_number)
                                    {
                                        panel.usage.expanded_turns.insert(last_turn);
                                    }
                                    for sub in &detail.subagents {
                                        let sid = sub.session_id.trim();
                                        let role = sub.role.trim();
                                        if !sid.is_empty() && !role.is_empty() {
                                            panel
                                                .usage
                                                .subagent_roles_by_id
                                                .insert(sid.to_string(), role.to_string());
                                        }
                                    }
                                    panel.usage.curve_cache = None;
                                    panel.usage.session_detail = Some(detail);
                                }
                            }
                            Ok(None) => {}
                            Err(parse_err) => {
                                panel.usage.banner = Some((SemanticTone::Danger, parse_err));
                            }
                        }
                    }
                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn jump_to_context_hog(
        &mut self,
        session_id: Option<String>,
        turn: u32,
        cx: &mut Context<Self>,
    ) {
        let range_changed = self.usage.active_range() != self.usage.sessions_range;
        self.usage.sub_view = UsageSubView::Sessions;
        self.usage.sessions_detail_tab = crate::usage_state::SessionDetailTab::Turns;
        self.record_page_preference(cx);
        self.queue_ui_preferences_save(cx);
        if range_changed && !self.state.startup_error {
            self.reload_usage_dashboard(false, cx);
        }
        self.usage.highlighted_turn = Some(turn);
        self.usage.expanded_turns.insert(turn);

        let target_sid = session_id
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let active = self.usage.dashboard.active_context.session_id.trim();
                (!active.is_empty()).then(|| active.to_string())
            })
            .or_else(|| self.usage.selected_session_id.clone());

        if let Some(sid) = target_sid {
            let already_loaded = self.usage.selected_session_id.as_deref() == Some(sid.as_str())
                && self
                    .usage
                    .session_detail
                    .as_ref()
                    .is_some_and(|d| d.session_id == sid);
            if !already_loaded && !self.usage.session_loading {
                self.select_usage_session(sid, Some(turn), cx);
                return;
            }
            self.usage.selected_session_id = Some(sid);
        }
        cx.notify();
    }

    fn trigger_usage_rebuild_index(&mut self, cx: &mut Context<Self>) {
        if self.usage.is_busy() || self.state.startup_error {
            return;
        }
        self.usage.action_busy = true;
        self.usage.banner = Some((
            SemanticTone::Info,
            "正在后台重建本地用量索引，请稍候…".to_string(),
        ));
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("RebuildUsageIndex", json!({}))
            })
            .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    if let Some(err_msg) = extract_reply_error(&res, "重建本地用量索引失败。")
                    {
                        panel.usage.banner = Some((SemanticTone::Danger, err_msg));
                        panel.clear_close_notice_if_idle();
                        cx.notify();
                    } else {
                        let summary = res
                            .ok()
                            .and_then(|v| {
                                let d = v.get("data")?;
                                let count = d.get("indexed_sessions")?.as_u64()?;
                                let ms = d.get("duration_ms")?.as_u64()?;
                                Some(format!("本地用量索引已重建（{count} 个会话 · {ms} ms）。"))
                            })
                            .unwrap_or_else(|| "本地用量索引已重建。".to_string());
                        panel.usage.banner = Some((SemanticTone::Success, summary.clone()));
                        panel
                            .state
                            .push_activity("重建索引", SemanticTone::Success, summary);
                        panel.clear_close_notice_if_idle();
                        panel.reload_usage_dashboard(true, cx);
                    }
                });
            }
        })
        .detach();
    }

    #[allow(dead_code)]
    fn set_usage_sub_view(&mut self, view: UsageSubView, cx: &mut Context<Self>) {
        if self.usage.sub_view != view {
            self.usage.sub_view = view;
            if view == UsageSubView::Accounts && self.cli_integration.is_none() {
                self.reload_cli_integration(cx);
            }
            cx.notify();
        }
    }

    fn set_usage_speed_mode(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        if self.usage.speed_mode != mode {
            self.usage.speed_mode = mode.to_string();
            self.queue_ui_preferences_save(cx);
            self.usage.dashboard.speed_mode = mode.to_string();
            cx.notify();
            if !self.usage.loading && !self.state.startup_error {
                self.reload_usage_dashboard(false, cx);
            }
        }
    }

    fn set_usage_range(&mut self, range: &'static str, cx: &mut Context<Self>) {
        let active = if self.usage.sub_view == UsageSubView::Sessions {
            &mut self.usage.sessions_range
        } else {
            &mut self.usage.filters.range
        };
        if active != range {
            *active = range.to_string();
            self.queue_ui_preferences_save(cx);
            cx.notify();
            if !self.usage.loading && !self.state.startup_error {
                self.reload_usage_dashboard(false, cx);
            }
        }
    }

    fn set_usage_account_filter(&mut self, account_id: String, cx: &mut Context<Self>) {
        if self.usage.filters.account_id != account_id {
            self.usage.filters.account_id = account_id;
            self.queue_ui_preferences_save(cx);
            cx.notify();
            if !self.usage.loading && !self.state.startup_error {
                self.reload_usage_dashboard(false, cx);
            }
        }
    }

    fn cycle_usage_model_filter(&mut self, cx: &mut Context<Self>) {
        let mut options = vec![String::new()];
        for m in &self.usage.dashboard.available_models {
            if !m.trim().is_empty() && !options.contains(m) {
                options.push(m.clone());
            }
        }
        let current_idx = options
            .iter()
            .position(|m| m == &self.usage.filters.model)
            .unwrap_or(0);
        let next = options[(current_idx + 1) % options.len()].clone();
        if self.usage.filters.model != next {
            self.usage.filters.model = next;
            self.queue_ui_preferences_save(cx);
            cx.notify();
            if !self.usage.loading && !self.state.startup_error {
                self.reload_usage_dashboard(false, cx);
            }
        }
    }

    fn cycle_usage_workspace_filter(&mut self, cx: &mut Context<Self>) {
        let mut options = vec![String::new()];
        for w in &self.usage.dashboard.available_workspaces {
            if !w.trim().is_empty() && !options.contains(w) {
                options.push(w.clone());
            }
        }
        let current_idx = options
            .iter()
            .position(|w| w == &self.usage.filters.workspace)
            .unwrap_or(0);
        let next = options[(current_idx + 1) % options.len()].clone();
        if self.usage.filters.workspace != next {
            self.usage.filters.workspace = next;
            self.queue_ui_preferences_save(cx);
            cx.notify();
            if !self.usage.loading && !self.state.startup_error {
                self.reload_usage_dashboard(false, cx);
            }
        }
    }

    pub fn set_usage_lifecycle_filter(&mut self, state: &str, cx: &mut Context<Self>) {
        let next = if state.trim().is_empty() {
            "all"
        } else {
            state.trim()
        };
        if self.usage.filters.lifecycle_state != next {
            self.usage.filters.lifecycle_state = next.to_string();
            self.queue_ui_preferences_save(cx);
            cx.notify();
            if !self.usage.loading && !self.state.startup_error {
                self.reload_usage_dashboard(false, cx);
            }
        }
    }

    pub fn set_usage_tag_filter(&mut self, tag: &str, cx: &mut Context<Self>) {
        let next = tag.trim();
        if self.usage.filters.tag != next {
            self.usage.filters.tag = next.to_string();
            self.queue_ui_preferences_save(cx);
            cx.notify();
            if !self.usage.loading && !self.state.startup_error {
                self.reload_usage_dashboard(false, cx);
            }
        }
    }

    pub fn toggle_usage_include_excluded(&mut self, cx: &mut Context<Self>) {
        self.usage.filters.include_excluded = !self.usage.filters.include_excluded;
        self.queue_ui_preferences_save(cx);
        cx.notify();
        if !self.usage.loading && !self.state.startup_error {
            self.reload_usage_dashboard(false, cx);
        }
    }

    fn reset_usage_filters(&mut self, cx: &mut Context<Self>) {
        let sessions = self.usage.sub_view == UsageSubView::Sessions;
        let mut defaults = UsageFilters::default();
        if sessions {
            defaults.range.clone_from(&self.usage.filters.range);
        }
        if self.usage.filters != defaults || (sessions && self.usage.sessions_range != "all") {
            self.usage.filters = defaults;
            if sessions {
                self.usage.sessions_range = "all".into();
            }
            self.queue_ui_preferences_save(cx);
            cx.notify();
            if !self.usage.loading && !self.state.startup_error {
                self.reload_usage_dashboard(false, cx);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_usage_segment_button(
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

    fn render_precision_pill(precision: &str, palette: PanelPalette) -> impl IntoElement + use<> {
        let is_exact = precision.eq_ignore_ascii_case("exact");
        let text = precision_badge_text(precision);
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
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(fg)
            .flex_shrink_0()
            .child(text)
    }

    fn render_usage_filter_bar(
        &self,
        palette: PanelPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = window;
        let busy = self.usage.loading;
        let current_range = self.usage.active_range();
        let current_acct = self.usage.filters.account_id.as_str();
        let current_lifecycle = if self.usage.filters.lifecycle_state.trim().is_empty() {
            "all"
        } else {
            self.usage.filters.lifecycle_state.trim()
        };
        let current_tag = self.usage.filters.tag.trim();
        let include_excluded = self.usage.filters.include_excluded;
        let mut defaults = UsageFilters::default();
        if self.usage.sub_view == UsageSubView::Sessions {
            defaults.range = "all".into();
        }
        let has_non_default = self.usage.query_filters() != defaults;

        let model_label = if self.usage.filters.model.is_empty() {
            "模型: 全部".to_string()
        } else {
            format!("模型: {}", self.usage.filters.model)
        };
        let workspace_label = if self.usage.filters.workspace.is_empty() {
            "工作区: 全部".to_string()
        } else {
            format!("工作区: {}", self.usage.filters.workspace)
        };

        let accounts_preview: Vec<(String, String)> = self
            .usage
            .ledger
            .accounts
            .iter()
            .take(3)
            .map(|a| {
                (
                    a.id.clone(),
                    fmt_account_display(&a.id, &self.usage.ledger.accounts),
                )
            })
            .collect();

        let mut tags_preview: Vec<String> = Vec::new();
        for raw in &self.usage.dashboard.available_tags {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !tags_preview.iter().any(|t| t == trimmed) {
                tags_preview.push(trimmed.to_string());
                if tags_preview.len() >= 5 {
                    break;
                }
            }
        }

        let exclude_toggle_variant = if include_excluded {
            ButtonCustomVariant::new(cx)
                .color(palette.accent_soft)
                .foreground(palette.accent_text)
                .hover(palette.accent_soft)
                .active(palette.elevated)
        } else {
            ButtonCustomVariant::new(cx)
                .color(palette.surface_subtle)
                .foreground(palette.text_secondary)
                .hover_foreground(palette.text_primary)
                .hover(palette.nav_active.opacity(0.65))
                .active(palette.nav_active)
        };

        v_flex()
            .id("usage-filter-bar")
            .w_full()
            .flex_shrink_0()
            .gap(px(6.))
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
                            .gap(px(8.))
                            .flex_wrap()
                            .child(
                                h_flex()
                                    .id("usage-range-group")
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .children(
                                        [
                                            (
                                                "today",
                                                "今日",
                                                "usage-range-today",
                                                "usage.filter.range.today",
                                            ),
                                            (
                                                "24h",
                                                "24h",
                                                "usage-range-24h",
                                                "usage.filter.range.24h",
                                            ),
                                            (
                                                "7d",
                                                "7天",
                                                "usage-range-7d",
                                                "usage.filter.range.7d",
                                            ),
                                            (
                                                "30d",
                                                "30天",
                                                "usage-range-30d",
                                                "usage.filter.range.30d",
                                            ),
                                            (
                                                "all",
                                                "全部",
                                                "usage-range-all",
                                                "usage.filter.range.all",
                                            ),
                                        ]
                                        .into_iter()
                                        .map(
                                            |(key, label, id, a11y)| {
                                                Self::render_usage_segment_button(
                                                    id,
                                                    a11y,
                                                    label,
                                                    current_range == key,
                                                    !busy,
                                                    palette,
                                                    cx,
                                                    cx.listener(move |this, _, _, cx| {
                                                        this.set_usage_range(key, cx);
                                                    }),
                                                )
                                            },
                                        ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .id("usage-account-filter-group")
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .child(Self::render_usage_segment_button(
                                        "usage-account-all",
                                        "usage.filter.account.all",
                                        "全部账号",
                                        current_acct.is_empty(),
                                        !busy,
                                        palette,
                                        cx,
                                        cx.listener(|this, _, _, cx| {
                                            this.set_usage_account_filter(String::new(), cx);
                                        }),
                                    ))
                                    .child(Self::render_usage_segment_button(
                                        "usage-account-unattributed",
                                        "usage.filter.account.unattributed",
                                        "未归属",
                                        current_acct.eq_ignore_ascii_case("unattributed"),
                                        !busy,
                                        palette,
                                        cx,
                                        cx.listener(|this, _, _, cx| {
                                            this.set_usage_account_filter(
                                                "unattributed".to_string(),
                                                cx,
                                            );
                                        }),
                                    ))
                                    .children(accounts_preview.into_iter().map(
                                        |(acct_id, acct_label)| {
                                            let is_sel = current_acct == acct_id;
                                            let id_for_el = SharedString::from(format!(
                                                "usage-account-{acct_id}"
                                            ));
                                            let a11y_id = SharedString::from(format!(
                                                "usage.filter.account.{acct_id}"
                                            ));
                                            Self::render_usage_segment_button(
                                                id_for_el,
                                                a11y_id,
                                                acct_label,
                                                is_sel,
                                                !busy,
                                                palette,
                                                cx,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.set_usage_account_filter(
                                                        acct_id.clone(),
                                                        cx,
                                                    );
                                                }),
                                            )
                                        },
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                Self::build_button_owned(
                                    "usage-filter-model",
                                    SharedString::from(model_label),
                                    PanelBtnStyle::Secondary,
                                    !busy,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| this.cycle_usage_model_filter(cx)),
                                )
                                .accessibility_id("usage.filter.model")
                                .h(px(28.)),
                            )
                            .child(
                                Self::build_button_owned(
                                    "usage-filter-workspace",
                                    SharedString::from(workspace_label),
                                    PanelBtnStyle::Secondary,
                                    !busy,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| {
                                        this.cycle_usage_workspace_filter(cx)
                                    }),
                                )
                                .accessibility_id("usage.filter.workspace")
                                .h(px(28.)),
                            )
                            .when(has_non_default, |this| {
                                this.child(
                                    Self::build_button(
                                        "btn-usage-filter-reset",
                                        "重置筛选",
                                        PanelBtnStyle::Ghost,
                                        !busy,
                                        palette,
                                        cx,
                                        cx.listener(|this, _, _, cx| this.reset_usage_filters(cx)),
                                    )
                                    .accessibility_id("usage.filter.reset")
                                    .h(px(28.)),
                                )
                            }),
                    ),
            )
            .child(
                h_flex()
                    .id("usage-filter-bar-v11")
                    .w_full()
                    .pt(px(5.))
                    .border_t_1()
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
                                h_flex()
                                    .id("usage-lifecycle-filter-group")
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .children(
                                        [
                                            (
                                                "all",
                                                "全部状态",
                                                "usage-lifecycle-all",
                                                "usage.filter.lifecycle.all",
                                            ),
                                            (
                                                "active",
                                                "运行中",
                                                "usage-lifecycle-active",
                                                "usage.filter.lifecycle.active",
                                            ),
                                            (
                                                "idle",
                                                "静止",
                                                "usage-lifecycle-idle",
                                                "usage.filter.lifecycle.idle",
                                            ),
                                            (
                                                "killed",
                                                "已中断",
                                                "usage-lifecycle-killed",
                                                "usage.filter.lifecycle.killed",
                                            ),
                                            (
                                                "archived_by_host",
                                                "反重力已归档",
                                                "usage-lifecycle-archived",
                                                "usage.filter.lifecycle.archived_by_host",
                                            ),
                                            (
                                                "deleted_by_host",
                                                "源库已删·账本保留",
                                                "usage-lifecycle-deleted",
                                                "usage.filter.lifecycle.deleted_by_host",
                                            ),
                                        ]
                                        .into_iter()
                                        .map(
                                            |(key, label, id, a11y)| {
                                                Self::render_usage_segment_button(
                                                    id,
                                                    a11y,
                                                    label,
                                                    current_lifecycle.eq_ignore_ascii_case(key),
                                                    !busy,
                                                    palette,
                                                    cx,
                                                    cx.listener(move |this, _, _, cx| {
                                                        this.set_usage_lifecycle_filter(key, cx);
                                                    }),
                                                )
                                            },
                                        ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .id("usage-tag-filter-group")
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .child(Self::render_usage_segment_button(
                                        "usage-tag-all",
                                        "usage.filter.tag.all",
                                        "全部标签",
                                        current_tag.is_empty(),
                                        !busy,
                                        palette,
                                        cx,
                                        cx.listener(|this, _, _, cx| {
                                            this.set_usage_tag_filter("", cx);
                                        }),
                                    ))
                                    .children(tags_preview.into_iter().map(|tag| {
                                        let is_sel = current_tag == tag;
                                        let btn_id = SharedString::from(format!("usage-tag-{tag}"));
                                        let a11y_id =
                                            SharedString::from(format!("usage.filter.tag.{tag}"));
                                        let label = SharedString::from(tag.clone());
                                        Self::render_usage_segment_button(
                                            btn_id,
                                            a11y_id,
                                            label,
                                            is_sel,
                                            !busy,
                                            palette,
                                            cx,
                                            cx.listener(move |this, _, _, cx| {
                                                this.set_usage_tag_filter(&tag, cx);
                                            }),
                                        )
                                    })),
                            ),
                    )
                    .child(
                        h_flex().items_center().gap(px(6.)).flex_shrink_0().child(
                            Button::new("usage-filter-include-excluded")
                                .accessibility_id("usage.filter.include_excluded")
                                .accessibility_label(if include_excluded {
                                    "已包含不计入总账的对话，点击切换为仅统计计入总账对话"
                                } else {
                                    "未包含不计入总账的对话，点击切换为显示全部对话"
                                })
                                .label("含不计入总账")
                                .custom(exclude_toggle_variant)
                                .selected(include_excluded)
                                .toggled(include_excluded)
                                .disabled(busy)
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(if include_excluded {
                                    palette.accent
                                } else {
                                    palette.hairline
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_usage_include_excluded(cx);
                                })),
                        ),
                    ),
            )
    }

    fn count_active_usage_filters(&self) -> usize {
        let f = &self.usage.filters;
        let mut count = 0;
        if !f.account_id.trim().is_empty() {
            count += 1;
        }
        if !f.model.trim().is_empty() {
            count += 1;
        }
        if !f.workspace.trim().is_empty() {
            count += 1;
        }
        let lc = f.lifecycle_state.trim();
        if !lc.is_empty() && !lc.eq_ignore_ascii_case("all") {
            count += 1;
        }
        if !f.tag.trim().is_empty() {
            count += 1;
        }
        if f.include_excluded {
            count += 1;
        }
        count
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_usage_disclosure_row(
        id: &'static str,
        a11y_id: &'static str,
        icon: LucideIcon,
        title: &'static str,
        hint: &'static str,
        expanded: bool,
        palette: PanelPalette,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let chevron = if expanded {
            LucideIcon::ChevronDown
        } else {
            LucideIcon::ChevronRight
        };
        Button::new(id)
            .accessibility_id(a11y_id)
            .accessibility_label(format!("{title}，{hint}"))
            .ghost()
            .w_full()
            .h(px(36.))
            .px(px(6.))
            .rounded(px(6.))
            .on_click(on_click)
            .child(
                h_flex()
                    .w_full()
                    .h_full()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        Icon::new(icon)
                            .size(px(16.))
                            .text_color(if expanded {
                                palette.accent_text
                            } else {
                                palette.text_secondary
                            })
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .whitespace_nowrap()
                            .flex_shrink_0()
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(palette.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(hint),
                    )
                    .child(
                        Icon::new(chevron)
                            .size(px(15.))
                            .text_color(palette.text_muted)
                            .flex_shrink_0(),
                    ),
            )
    }

    fn render_usage_focal_summary(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let kpis = &self.usage.dashboard.kpis;
        let ctx = &self.usage.dashboard.active_context;
        let mono = cx.theme().mono_font_family.clone();
        let is_decode = self.usage.speed_mode == "decode";

        let tokens_val = fmt_tokens_compact(kpis.total_tokens);
        let tokens_detail = format!(
            "{} 会话 · {} 请求",
            kpis.sessions_count, kpis.requests_count
        );

        let cache_val =
            if kpis.requests_count == 0 && kpis.total_tokens == 0 && kpis.cache_hit_rate == 0.0 {
                "—".to_string()
            } else {
                format!("{:.1}%", kpis.cache_hit_rate)
            };
        self.sync_usage_ttl_views(palette, cx);

        let cost_val = format!("${:.2}", kpis.cost_usd_est);
        let cost_detail = format!(
            "≈ ¥{:.2} · 省 ${:.2}",
            kpis.cost_cny_est, kpis.cache_saved_usd_est
        );

        let weighted_tps = if is_decode {
            kpis.tps_decode_weighted
        } else {
            kpis.tps_e2e_weighted
        };
        let speed_val = fmt_opt_tps(weighted_tps);
        let speed_detail = format!("首字 P50 {}", fmt_opt_ms_sec(kpis.ttft_p50_ms));

        let fill_pct = ctx.fill_pct.clamp(0.0, 100.0);
        let fill_ratio = (fill_pct / 100.0) as f32;
        let fill_color = if fill_pct >= self.usage.compact_warn_pct as f64 {
            palette.warning_fg
        } else {
            palette.accent
        };

        let tok_prec = if kpis.precision_tokens.eq_ignore_ascii_case("exact") {
            "exact"
        } else {
            "estimated"
        };
        let cost_prec = if kpis.precision_cost.eq_ignore_ascii_case("exact") {
            "exact"
        } else {
            "estimated"
        };

        v_flex()
            .id("usage-kpi-strip")
            .role(Role::Region)
            .aria_label("核心用量遥测指标条")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .pt(px(4.))
            .pb(px(14.))
            .gap(px(10.))
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .w_full()
                    .items_end()
                    .gap(px(28.))
                    .flex_wrap()
                    .child(
                        v_flex()
                            .id("usage-kpi-tokens")
                            .min_w(px(150.))
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(palette.text_secondary)
                                            .child("本期总 Token"),
                                    )
                                    .child(Self::render_precision_pill(tok_prec, palette)),
                            )
                            .child(
                                div()
                                    .id("usage-kpi-tokens-value")
                                    .test_support()
                                    .font_family(mono.clone())
                                    .text_size(px(26.))
                                    .line_height(px(30.))
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(tokens_val),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child(tokens_detail),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("usage-kpi-cost")
                            .min_w(px(128.))
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(palette.text_secondary)
                                            .child("等值成本"),
                                    )
                                    .child(Self::render_precision_pill(cost_prec, palette)),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(cost_val),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child(cost_detail),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("usage-kpi-cache")
                            .min_w(px(136.))
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child("缓存命中"),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(cache_val),
                            )
                            .child(self.usage_ttl_overview_view.clone()),
                    )
                    .child(
                        v_flex()
                            .id("usage-kpi-tps")
                            .min_w(px(136.))
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(palette.text_secondary)
                                            .child(if is_decode {
                                                "纯解码速率"
                                            } else {
                                                "端到端速率"
                                            }),
                                    )
                                    .child(
                                        Button::new("usage-speed-inline-toggle")
                                            .accessibility_id("usage.speed.toggle")
                                            .accessibility_label("切换端到端与纯解码速度口径")
                                            .ghost()
                                            .h(px(20.))
                                            .px(px(5.))
                                            .rounded(px(4.))
                                            .text_size(px(11.))
                                            .text_color(palette.accent_text)
                                            .label("切换")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let next = if this.usage.speed_mode == "decode" {
                                                    "e2e"
                                                } else {
                                                    "decode"
                                                };
                                                this.set_usage_speed_mode(next, cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(speed_val),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child(speed_detail),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .h(px(6.))
                            .rounded(px(999.))
                            .bg(palette.surface_subtle)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui_kit::relative(fill_ratio))
                                    .rounded(px(999.))
                                    .bg(fill_color),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono)
                            .text_size(px(12.))
                            .text_color(palette.text_secondary)
                            .whitespace_nowrap()
                            .child(format!(
                                "当前上下文 {} / {} ({:.1}%)",
                                fmt_tokens_compact(ctx.current_tokens),
                                fmt_tokens_compact(ctx.effective_limit),
                                fill_pct
                            )),
                    ),
            )
    }

    pub(crate) fn render_usage_page(
        &mut self,
        palette: PanelPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sub_view = self.usage.sub_view;
        let can_act = !self.usage.is_busy() && !self.state.startup_error;
        let busy = self.usage.loading;
        let index_stale = self.usage.dashboard.index_stale;
        let banner_snapshot = self.usage.banner.clone();
        let active_filter_count = self.count_active_usage_filters();
        let filter_btn_label = if active_filter_count > 0 {
            format!("筛选 ({active_filter_count})")
        } else {
            "筛选".to_string()
        };

        let header: AnyElement = match sub_view {
            UsageSubView::Overview => {
                let current_range = self.usage.filters.range.as_str();
                let filters_open = self.usage.overview_filters_open;
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("用量总览"),
                            )
                            .when(index_stale, |this| {
                                this.child(Self::render_status_badge(
                                    "usage-index-stale-badge",
                                    SemanticTone::Warning,
                                    "索引待更新",
                                    palette,
                                ))
                            })
                            .when(self.usage.loading, |this| {
                                this.child(Self::render_status_badge(
                                    "usage-loading-badge",
                                    SemanticTone::Info,
                                    "同步中",
                                    palette,
                                ))
                            })
                            .when(!index_stale && !self.usage.loading, |this| {
                                this.child(Self::render_status_badge(
                                    "usage-ready-badge",
                                    SemanticTone::Success,
                                    "账本就绪",
                                    palette,
                                ))
                            }),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_shrink_0()
                            .child(
                                h_flex()
                                    .id("usage-range-group")
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .children(
                                        [
                                            (
                                                "today",
                                                "今日",
                                                "usage-range-today",
                                                "usage.filter.range.today",
                                            ),
                                            (
                                                "7d",
                                                "7天",
                                                "usage-range-7d",
                                                "usage.filter.range.7d",
                                            ),
                                            (
                                                "30d",
                                                "30天",
                                                "usage-range-30d",
                                                "usage.filter.range.30d",
                                            ),
                                            (
                                                "all",
                                                "全部",
                                                "usage-range-all",
                                                "usage.filter.range.all",
                                            ),
                                        ]
                                        .into_iter()
                                        .map(
                                            |(key, label, id, a11y)| {
                                                Self::render_usage_segment_button(
                                                    id,
                                                    a11y,
                                                    label,
                                                    current_range == key,
                                                    !busy,
                                                    palette,
                                                    cx,
                                                    cx.listener(move |this, _, _, cx| {
                                                        this.set_usage_range(key, cx);
                                                    }),
                                                )
                                            },
                                        ),
                                    ),
                            )
                            .child(
                                Self::build_button_owned(
                                    "btn-usage-overview-filters",
                                    SharedString::from(filter_btn_label),
                                    if filters_open || active_filter_count > 0 {
                                        PanelBtnStyle::Primary
                                    } else {
                                        PanelBtnStyle::Secondary
                                    },
                                    true,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| {
                                        this.usage.overview_filters_open =
                                            !this.usage.overview_filters_open;
                                        this.queue_ui_preferences_save(cx);
                                        cx.notify();
                                    }),
                                )
                                .accessibility_id("usage.overview.filters_toggle")
                                .h(px(28.)),
                            )
                            .child(
                                Self::build_button(
                                    "btn-usage-refresh",
                                    "刷新",
                                    PanelBtnStyle::Secondary,
                                    can_act,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| {
                                        this.reload_usage_dashboard(true, cx);
                                    }),
                                )
                                .accessibility_id("usage.action.refresh")
                                .h(px(28.)),
                            ),
                    )
                    .into_any_element()
            }
            UsageSubView::Sessions => {
                let filters_open = self.usage.sessions_filters_open;
                let range_label = usage_range_display_label(&self.usage.sessions_range);
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("对话记录"),
                            )
                            .child(
                                Self::build_button_owned(
                                    "usage-sessions-range-badge",
                                    SharedString::from(format!("范围 · {range_label}")),
                                    PanelBtnStyle::Secondary,
                                    true,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| {
                                        this.usage.sessions_filters_open =
                                            !this.usage.sessions_filters_open;
                                        this.queue_ui_preferences_save(cx);
                                        cx.notify();
                                    }),
                                )
                                .accessibility_id("usage.sessions.range_badge")
                                .accessibility_label(format!(
                                    "当前时间范围：{range_label}，点击展开或收起筛选栏"
                                ))
                                .h(px(24.))
                                .px(px(8.)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child("交互式三同轴时序、生命周期时间轴与防误触归属调整"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_shrink_0()
                            .child(
                                Self::build_button_owned(
                                    "btn-usage-sessions-filters",
                                    SharedString::from(filter_btn_label),
                                    if filters_open || active_filter_count > 0 {
                                        PanelBtnStyle::Primary
                                    } else {
                                        PanelBtnStyle::Secondary
                                    },
                                    true,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| {
                                        this.usage.sessions_filters_open =
                                            !this.usage.sessions_filters_open;
                                        this.queue_ui_preferences_save(cx);
                                        cx.notify();
                                    }),
                                )
                                .accessibility_id("usage.sessions.filters_toggle")
                                .h(px(28.)),
                            )
                            .child(
                                Self::build_button(
                                    "btn-usage-batch-assign",
                                    "批量补标",
                                    PanelBtnStyle::Secondary,
                                    can_act,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, window, cx| {
                                        let project_id = this
                                            .resolve_selected_session_snapshot()
                                            .map(|s| s.project_id)
                                            .filter(|p| !p.trim().is_empty());
                                        this.open_batch_assign_modal(project_id, window, cx);
                                    }),
                                )
                                .accessibility_id("usage.action.batch_assign")
                                .h(px(28.)),
                            )
                            .child(
                                Self::build_button(
                                    "btn-usage-refresh",
                                    "刷新",
                                    PanelBtnStyle::Secondary,
                                    can_act,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| {
                                        this.reload_usage_dashboard(true, cx);
                                    }),
                                )
                                .accessibility_id("usage.action.refresh")
                                .h(px(28.)),
                            ),
                    )
                    .into_any_element()
            }
            UsageSubView::Accounts => h_flex()
                .w_full()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(20.))
                                .line_height(px(26.))
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child("账号与额度"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.text_muted)
                                .child("双池余量、家庭池多公式标定与账本偏好"),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(
                            Self::build_button(
                                "btn-usage-rebuild",
                                "重建索引",
                                PanelBtnStyle::Secondary,
                                can_act,
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.trigger_usage_rebuild_index(cx);
                                }),
                            )
                            .accessibility_id("usage.action.rebuild")
                            .h(px(28.)),
                        )
                        .child(
                            Self::build_button(
                                "btn-usage-refresh",
                                "刷新",
                                PanelBtnStyle::Secondary,
                                can_act,
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.reload_usage_dashboard(true, cx);
                                }),
                            )
                            .accessibility_id("usage.action.refresh")
                            .h(px(28.)),
                        ),
                )
                .into_any_element(),
        };

        let show_filter_drawer = match sub_view {
            UsageSubView::Overview => self.usage.overview_filters_open,
            UsageSubView::Sessions => self.usage.sessions_filters_open,
            UsageSubView::Accounts => false,
        };
        let filter_drawer = show_filter_drawer.then(|| {
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(8.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.hairline)
                .child(self.render_usage_filter_bar(palette, window, cx))
        });

        let live_banner: AnyElement = if let Some((tone, msg)) = banner_snapshot {
            let (bg, border, fg) = match tone {
                SemanticTone::Success => (
                    palette.success_bg,
                    palette.success_border,
                    palette.success_fg,
                ),
                SemanticTone::Warning => (
                    palette.warning_bg,
                    palette.warning_border,
                    palette.warning_fg,
                ),
                SemanticTone::Danger => {
                    (palette.danger_bg, palette.danger_border, palette.danger_fg)
                }
                SemanticTone::Info => (palette.info_bg, palette.info_border, palette.info_fg),
                SemanticTone::Neutral => (
                    palette.surface_subtle,
                    palette.border_default,
                    palette.text_secondary,
                ),
            };
            let icon = match tone {
                SemanticTone::Danger => LucideIcon::CircleAlert,
                SemanticTone::Warning => LucideIcon::TriangleAlert,
                _ => LucideIcon::Info,
            };
            let region = LiveRegion::new("usage-live-region", msg.clone())
                .when(tone == SemanticTone::Danger, |r| r.assertive())
                .flex_1()
                .min_w_0()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(fg);

            h_flex()
                .id("usage-banner")
                .role(Role::Alert)
                .aria_label(msg)
                .test_support()
                .w_full()
                .flex_shrink_0()
                .px(px(12.))
                .py(px(6.))
                .gap(px(8.))
                .rounded(px(6.))
                .bg(bg)
                .border_1()
                .border_color(border)
                .items_center()
                .child(Icon::new(icon).size(px(14.)).text_color(fg).flex_shrink_0())
                .child(region)
                .child(
                    Self::build_button(
                        "btn-usage-banner-dismiss",
                        "关闭",
                        PanelBtnStyle::Ghost,
                        true,
                        palette,
                        cx,
                        cx.listener(|this, _, _, cx| {
                            this.usage.banner = None;
                            cx.notify();
                        }),
                    )
                    .accessibility_id("usage.banner.dismiss")
                    .h(px(24.)),
                )
                .into_any_element()
        } else {
            let silent_status = if self.usage.loading {
                "正在同步用量统计数据"
            } else {
                ""
            };
            LiveRegion::new("usage-live-region", silent_status)
                .absolute()
                .size_0()
                .overflow_hidden()
                .into_any_element()
        };

        let sub_view_body: AnyElement = match sub_view {
            UsageSubView::Overview => {
                let focal = self.render_usage_focal_summary(palette, cx);
                let expand_ctx = self.usage.overview_expand_context;
                let expand_cache = self.usage.overview_expand_cache;
                let expand_models = self.usage.overview_expand_models;
                let trend = self.render_usage_trend_section(palette, cx);
                let ctx_body = expand_ctx.then(|| {
                    div()
                        .pt(px(8.))
                        .pb(px(12.))
                        .child(self.render_usage_context_disclosure_body(palette, cx))
                });
                let cache_body = expand_cache.then(|| {
                    div()
                        .pt(px(8.))
                        .pb(px(12.))
                        .child(self.render_usage_cache_disclosure_body(palette, cx))
                });
                let models_body = expand_models.then(|| {
                    div()
                        .pt(px(8.))
                        .pb(px(12.))
                        .child(self.render_usage_models_disclosure_body(palette, cx))
                });

                v_flex()
                    .id("usage-charts-section")
                    .accessibility_id("usage.charts.section")
                    .role(Role::Region)
                    .aria_label("用量总览分析区")
                    .test_support()
                    .w_full()
                    .gap(px(14.))
                    .child(focal)
                    .child(trend)
                    .child(
                        v_flex()
                            .w_full()
                            .border_t_1()
                            .border_color(palette.hairline)
                            .child(Self::render_usage_disclosure_row(
                                "usage-disclosure-context",
                                "usage.disclosure.context",
                                LucideIcon::Layers,
                                "上下文构成与高占用项",
                                "查看 10 分类占比、工具返回细拆与最高占用定位",
                                expand_ctx,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.usage.overview_expand_context =
                                        !this.usage.overview_expand_context;
                                    this.queue_ui_preferences_save(cx);
                                    cx.notify();
                                }),
                            ))
                            .when_some(ctx_body, |this, body| this.child(body))
                            .child(div().w_full().h(px(1.)).bg(palette.hairline))
                            .child(Self::render_usage_disclosure_row(
                                "usage-disclosure-cache",
                                "usage.disclosure.cache",
                                LucideIcon::ShieldCheck,
                                "缓存诊断与压缩建议",
                                "查看失效归因、TTL 存活曲线与压缩收益评估",
                                expand_cache,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.usage.overview_expand_cache =
                                        !this.usage.overview_expand_cache;
                                    this.queue_ui_preferences_save(cx);
                                    cx.notify();
                                }),
                            ))
                            .when_some(cache_body, |this, body| this.child(body))
                            .child(div().w_full().h(px(1.)).bg(palette.hairline))
                            .child(Self::render_usage_disclosure_row(
                                "usage-disclosure-models",
                                "usage.disclosure.models",
                                LucideIcon::Activity,
                                "模型排行与时段活跃",
                                "查看各模型耗时成本、24h 拥堵雷达与 52 周热力图",
                                expand_models,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.usage.overview_expand_models =
                                        !this.usage.overview_expand_models;
                                    this.queue_ui_preferences_save(cx);
                                    cx.notify();
                                }),
                            ))
                            .when_some(models_body, |this, body| this.child(body))
                            .child(div().w_full().h(px(1.)).bg(palette.hairline)),
                    )
                    .into_any_element()
            }
            UsageSubView::Sessions => self
                .render_usage_sessions_section(palette, window, cx)
                .into_any_element(),
            UsageSubView::Accounts => self
                .render_usage_accounts_section(palette, window, cx)
                .into_any_element(),
        };

        let modal_overlay = self
            .render_usage_modals(palette, window, cx)
            .map(IntoElement::into_any_element);
        let v11_modals = self.render_usage_v11_modals(palette, window, cx);

        let subview_container = if sub_view == UsageSubView::Sessions {
            v_flex()
                .id("usage-subview-container")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(sub_view_body)
                .into_any_element()
        } else {
            v_flex()
                .id("usage-subview-container")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .child(sub_view_body)
                .into_any_element()
        };

        v_flex()
            .id("page-usage")
            .test_support()
            .relative()
            .size_full()
            .min_h_0()
            .gap(px(10.))
            .child(header)
            .when_some(filter_drawer, |this, drawer| this.child(drawer))
            .child(live_banner)
            .child(subview_container)
            .when_some(modal_overlay, |this, modal| this.child(modal))
            .children(v11_modals)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_query_payload_omits_default_v11_filters_for_v10_compat() {
        let defaults = UsageFilters::default();
        let payload = build_dashboard_query_payload(&defaults, "e2e", false);
        let obj = payload.as_object().expect("object payload");
        assert!(!obj.contains_key("lifecycle_state"));
        assert!(!obj.contains_key("tag"));
        assert!(!obj.contains_key("include_excluded"));

        let custom = UsageFilters {
            lifecycle_state: "archived_by_host".to_string(),
            tag: "热点排查".to_string(),
            include_excluded: true,
            ..UsageFilters::default()
        };
        let payload2 = build_dashboard_query_payload(&custom, "decode", true);
        let obj2 = payload2.as_object().expect("object payload");
        assert_eq!(
            obj2.get("lifecycle_state").and_then(Value::as_str),
            Some("archived_by_host")
        );
        assert_eq!(obj2.get("tag").and_then(Value::as_str), Some("热点排查"));
        assert_eq!(
            obj2.get("include_excluded").and_then(Value::as_bool),
            Some(true)
        );
    }
}
