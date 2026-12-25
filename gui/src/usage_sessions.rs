use crate::{
    model::{
        AccountSegment, LifecycleEvent, SessionAnnotation, StepSeriesPoint, UsageAccountSummary,
        UsageContextHog, UsageFilters, UsageLedger, UsageOrchestratorRoles, UsageSessionDetail,
        UsageSessionModelUsed, UsageSessionSummary, UsageStepRow, UsageSubagentRow, UsageTurnRow,
        fingerprint_short_display, fmt_account_display, fmt_opt_ms_sec, fmt_opt_pct,
        fmt_opt_tokens, fmt_opt_tps, fmt_tokens_compact, format_native_session_heading,
        lifecycle_event_label, lifecycle_state_label, precision_badge_text, session_short_code,
        strip_leading_project_prefix,
    },
    panel::{ControlPanelView, PanelBtnStyle},
    settings_state::{ParsedEnvelope, parse_envelope},
    state::SemanticTone,
    theme::PanelPalette,
    usage_state::{
        AttributionRangeMode, FlatSessionTreeRow, SessionDetailTab, SessionTreeRowKind,
        UsageAdjustAttributionModal,
    },
};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName as LucideIcon,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::Input,
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::Instant,
};

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionHierarchyMeta {
    pub is_subagent: bool,
    pub primary_pill: &'static str,
    pub subagents_pill: Option<String>,
    pub fork_deduped_pill: Option<&'static str>,
}

pub(crate) fn is_unattributed_account(account_id: &str) -> bool {
    let trimmed = account_id.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unattributed")
}

pub(crate) fn normalize_account_id(account_id: &str) -> String {
    if is_unattributed_account(account_id) {
        "unattributed".to_string()
    } else {
        account_id.trim().to_string()
    }
}

#[cfg(test)]
pub(crate) fn session_hierarchy_meta(
    parent_session_id: Option<&str>,
    subagent_count: u32,
    is_fork_deduped: bool,
) -> SessionHierarchyMeta {
    let is_subagent = parent_session_id.is_some();
    let primary_pill = if is_subagent {
        "↳ 子代理"
    } else {
        "主会话"
    };
    let subagents_pill =
        (!is_subagent && subagent_count > 0).then(|| format!("含 {subagent_count} 个子代理"));
    let fork_deduped_pill = is_fork_deduped.then_some("分叉已去重");
    SessionHierarchyMeta {
        is_subagent,
        primary_pill,
        subagents_pill,
        fork_deduped_pill,
    }
}

pub(crate) fn session_matches_query(
    session: &UsageSessionSummary,
    query: &str,
    accounts: &[UsageAccountSummary],
) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    let account_label = fmt_account_display(&session.account_id, accounts).to_lowercase();
    if session.project_label.to_lowercase().contains(&needle)
        || session.title.to_lowercase().contains(&needle)
        || session.short_code.to_lowercase().contains(&needle)
        || session.workspace.to_lowercase().contains(&needle)
        || session.model_display.to_lowercase().contains(&needle)
        || session.session_id.to_lowercase().contains(&needle)
        || session.account_id.to_lowercase().contains(&needle)
        || account_label.contains(&needle)
    {
        return true;
    }
    if session
        .annotation
        .tags
        .iter()
        .any(|t| t.to_lowercase().contains(&needle))
    {
        return true;
    }
    if session.account_ids.iter().any(|aid| {
        aid.to_lowercase().contains(&needle)
            || fmt_account_display(aid, accounts)
                .to_lowercase()
                .contains(&needle)
    }) {
        return true;
    }
    session.account_segments.iter().any(|seg| {
        seg.account_id.to_lowercase().contains(&needle)
            || seg.account_label.to_lowercase().contains(&needle)
            || fmt_account_display(&seg.account_id, accounts)
                .to_lowercase()
                .contains(&needle)
    })
}

#[cfg(test)]
pub(crate) fn filter_usage_sessions<'a>(
    sessions: &'a [UsageSessionSummary],
    query: &str,
    accounts: &[UsageAccountSummary],
) -> Vec<&'a UsageSessionSummary> {
    sessions
        .iter()
        .filter(|s| session_matches_query(s, query, accounts))
        .collect()
}

pub(crate) fn session_matches_lifecycle_filter(
    lifecycle_state: &str,
    source_present: bool,
    filter_state: &str,
) -> bool {
    let target = filter_state.trim().to_ascii_lowercase();
    if target.is_empty() || target == "all" {
        return true;
    }
    let is_deleted = !source_present || lifecycle_state.eq_ignore_ascii_case("deleted_by_host");
    if target == "deleted_by_host" {
        is_deleted
    } else {
        !is_deleted && lifecycle_state.trim().eq_ignore_ascii_case(&target)
    }
}

pub(crate) fn filter_usage_sessions_v11<'a>(
    sessions: &'a [UsageSessionSummary],
    filters: &UsageFilters,
    accounts: &[UsageAccountSummary],
) -> Vec<&'a UsageSessionSummary> {
    let tag_needle = filters.tag.trim();
    let mut rows: Vec<&'a UsageSessionSummary> = sessions
        .iter()
        .filter(|s| {
            if !filters.include_excluded && s.annotation.exclude_from_totals {
                return false;
            }
            if !session_matches_lifecycle_filter(
                &s.lifecycle_state,
                s.source_present,
                &filters.lifecycle_state,
            ) {
                return false;
            }
            if !tag_needle.is_empty()
                && !s
                    .annotation
                    .tags
                    .iter()
                    .any(|t| t.trim().eq_ignore_ascii_case(tag_needle))
            {
                return false;
            }
            session_matches_query(s, &filters.search, accounts)
        })
        .collect();
    rows.sort_by_key(|s| !s.annotation.pinned);
    rows
}

pub(crate) fn distinct_account_count(
    primary_account_id: &str,
    account_ids: &[String],
    segments: &[AccountSegment],
) -> usize {
    let mut set = BTreeSet::new();
    for seg in segments {
        set.insert(normalize_account_id(&seg.account_id));
    }
    for aid in account_ids {
        set.insert(normalize_account_id(aid));
    }
    if set.is_empty() {
        set.insert(normalize_account_id(primary_account_id));
    }
    set.len()
}

pub(crate) fn timeline_event_matches_filter(ev: &LifecycleEvent, filter: &str) -> bool {
    let target = filter.trim().to_ascii_lowercase();
    match target.as_str() {
        "" | "all" => true,
        "account_switched" | "compacted" | "model_switched" => {
            ev.event_type.trim().eq_ignore_ascii_case(&target)
        }
        "lifecycle" => matches!(
            ev.event_type.trim().to_ascii_lowercase().as_str(),
            "created"
                | "forked"
                | "killed"
                | "archived_by_host"
                | "restored_by_host"
                | "deleted_by_host"
        ),
        _ => true,
    }
}

pub(crate) fn try_add_annotation_tag(
    tags: &mut Vec<String>,
    raw: &str,
) -> Result<(), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("标签不能为空。");
    }
    if trimmed.chars().count() > 32 {
        return Err("单个标签最多 32 个字符。");
    }
    if tags.len() >= 16 {
        return Err("最多可添加 16 个自定义标签。");
    }
    if tags
        .iter()
        .any(|existing| existing.trim().eq_ignore_ascii_case(trimmed))
    {
        return Err("该标签已存在。");
    }
    tags.push(trimmed.to_string());
    Ok(())
}

pub(crate) fn short_session_id(session_id: &str) -> String {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    if trimmed.chars().count() <= 12 {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(8).collect();
        format!("{prefix}…")
    }
}

pub(crate) fn display_workspace_short(workspace: &str) -> String {
    let trimmed = workspace.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    let normalized = trimmed.trim_end_matches(['/', '\\']);
    if let Some((_, base)) = normalized.rsplit_once(['/', '\\'])
        && !base.trim().is_empty()
    {
        return base.trim().to_string();
    }
    normalized.to_string()
}

pub(crate) fn hog_display_label(hog: &UsageContextHog) -> String {
    for candidate in [&hog.label, &hog.tool, &hog.category, &hog.detail] {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "上下文项".to_string()
}

pub(crate) fn format_hog_chip_text(hog: &UsageContextHog) -> String {
    format!(
        "#回合 T{} · {} +{}（{}）",
        hog.turn,
        hog_display_label(hog),
        fmt_tokens_compact(hog.tokens_est),
        precision_badge_text("estimated"),
    )
}

pub(crate) fn format_cost_inline(cost_usd_est: f64, usd_cny_rate: f64) -> String {
    let usd = if cost_usd_est.is_finite() && cost_usd_est >= 0.0 {
        cost_usd_est
    } else {
        0.0
    };
    let rate = if usd_cny_rate.is_finite() && usd_cny_rate > 0.0 {
        usd_cny_rate
    } else {
        7.20
    };
    let cny = usd * rate;
    if usd > 0.0 && usd < 0.01 {
        format!("${usd:.4} · ¥{cny:.2}")
    } else if cny >= 100.0 {
        format!("${usd:.2} · ¥{cny:.0}")
    } else if cny >= 10.0 {
        format!("${usd:.2} · ¥{cny:.1}")
    } else {
        format!("${usd:.2} · ¥{cny:.2}")
    }
}

pub(crate) fn resolve_tree_project_key(project_label: &str, workspace: &str) -> (String, String) {
    let label = if !project_label.trim().is_empty() {
        project_label.trim().to_string()
    } else {
        let short = display_workspace_short(workspace);
        if short == "—" {
            "未归类项目".to_string()
        } else {
            short
        }
    };
    (label.to_ascii_lowercase(), label)
}

/// Returns true when a subagent title is empty or an auto-generated placeholder like `"Turn 1"`.
pub(crate) fn is_generic_subagent_title(title: &str) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() || trimmed == "子代理" || trimmed == "未命名对话" {
        return true;
    }
    if let Some(rest) = trimmed
        .strip_prefix("Turn ")
        .or_else(|| trimmed.strip_prefix("turn "))
    {
        let num = rest.trim();
        return !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

/// Formats a concise, disambiguated subagent tree label (e.g. `research · 8894f1cd`) when the
/// session title is missing or a generic placeholder such as `"Turn 1"`.
pub(crate) fn format_subagent_tree_label(
    title: &str,
    role: Option<&str>,
    short_code: &str,
    session_id: &str,
    project_label: &str,
) -> String {
    let clean_title = strip_leading_project_prefix(project_label, title.trim());
    if !is_generic_subagent_title(clean_title) {
        return clean_title.to_string();
    }
    let code = session_short_code(short_code, session_id);
    let clean_role = role.map(str::trim).filter(|r| !r.is_empty());
    match (clean_role, code.as_str()) {
        (Some(r), "—") => r.to_string(),
        (Some(r), c) => format!("{r} · {c}"),
        (None, "—") => "子代理".to_string(),
        (None, c) => format!("子代理 · {c}"),
    }
}

/// Builds a flattened 3-level collapsible tree (`Project` -> `Conversation` -> `Subagent`)
/// carrying exact L/T connector flags so every visible row can render inside `uniform_list`.
pub(crate) fn build_flat_session_tree(
    filtered_rows: &[UsageSessionSummary],
    detail_parent_id: Option<&str>,
    detail_subagents: &[UsageSubagentRow],
    cached_subagent_roles: &BTreeMap<String, String>,
    selected_session_id: Option<&str>,
    collapsed_projects: &BTreeSet<String>,
    expanded_session_trees: &BTreeSet<String>,
) -> Vec<FlatSessionTreeRow> {
    if filtered_rows.is_empty() {
        return Vec::new();
    }
    let present_ids: BTreeSet<&str> = filtered_rows
        .iter()
        .map(|s| s.session_id.as_str())
        .collect();
    let mut children_by_parent: BTreeMap<&str, Vec<&UsageSessionSummary>> = BTreeMap::new();
    let mut roots: Vec<&UsageSessionSummary> = Vec::new();

    for s in filtered_rows {
        if let Some(pid) =
            s.parent_session_id.as_deref().map(str::trim).filter(|p| {
                !p.is_empty() && present_ids.contains(*p) && *p != s.session_id.as_str()
            })
        {
            children_by_parent.entry(pid).or_default().push(s);
        } else {
            roots.push(s);
        }
    }

    let mut project_order: Vec<(String, String)> = Vec::new();
    let mut roots_by_project: BTreeMap<String, Vec<&UsageSessionSummary>> = BTreeMap::new();
    for root in roots {
        let (key, label) = resolve_tree_project_key(&root.project_label, &root.workspace);
        if !roots_by_project.contains_key(&key) {
            project_order.push((key.clone(), label));
        }
        roots_by_project.entry(key).or_default().push(root);
    }

    let mut out = Vec::with_capacity(filtered_rows.len() + project_order.len());
    for (proj_key, proj_label) in project_order {
        let Some(convs) = roots_by_project.get(&proj_key) else {
            continue;
        };
        let proj_expanded = !collapsed_projects.contains(&proj_key);
        out.push(FlatSessionTreeRow {
            kind: SessionTreeRowKind::Project {
                key: proj_key.clone(),
                label: proj_label.clone(),
                expanded: proj_expanded,
                conversation_count: convs.len(),
            },
            depth: 0,
            is_last_sibling: false,
            parent_continues: false,
        });
        if !proj_expanded {
            continue;
        }

        let conv_total = convs.len();
        for (conv_idx, conv) in convs.iter().enumerate() {
            let is_last_conv = conv_idx + 1 == conv_total;
            let mut sub_rows: Vec<(String, String)> = Vec::new();
            let mut seen_sub_ids: BTreeSet<String> = BTreeSet::new();

            let mut detail_roles_by_id: BTreeMap<&str, &str> = BTreeMap::new();
            if detail_parent_id == Some(conv.session_id.as_str()) {
                for sub in detail_subagents {
                    let sub_id = sub.session_id.trim();
                    let role = sub.role.trim();
                    if !sub_id.is_empty() && !role.is_empty() {
                        detail_roles_by_id.insert(sub_id, role);
                    }
                }
            }

            if let Some(child_sessions) = children_by_parent.get(conv.session_id.as_str()) {
                for ch in child_sessions {
                    let resolved_role = detail_roles_by_id
                        .get(ch.session_id.as_str())
                        .copied()
                        .or_else(|| {
                            cached_subagent_roles
                                .get(ch.session_id.as_str())
                                .map(String::as_str)
                        });
                    let sub_name = format_subagent_tree_label(
                        &ch.title,
                        resolved_role,
                        &ch.short_code,
                        &ch.session_id,
                        &proj_label,
                    );
                    seen_sub_ids.insert(ch.session_id.clone());
                    sub_rows.push((ch.session_id.clone(), sub_name));
                }
            }
            if detail_parent_id == Some(conv.session_id.as_str()) {
                for sub in detail_subagents {
                    let sub_id = sub.session_id.trim().to_string();
                    if !sub_id.is_empty() && seen_sub_ids.contains(&sub_id) {
                        continue;
                    }
                    let role_name =
                        format_subagent_tree_label("", Some(&sub.role), "", &sub_id, &proj_label);
                    if !sub_id.is_empty() {
                        seen_sub_ids.insert(sub_id.clone());
                    }
                    sub_rows.push((sub_id, role_name));
                }
            }

            let has_subagents = !sub_rows.is_empty();
            let child_selected = selected_session_id
                .is_some_and(|sel| sub_rows.iter().any(|(id, _)| !id.is_empty() && id == sel));
            let conv_expanded = has_subagents
                && (expanded_session_trees.contains(&conv.session_id) || child_selected);
            let clean_title = strip_leading_project_prefix(
                &proj_label,
                if conv.title.trim().is_empty() {
                    "未命名对话"
                } else {
                    conv.title.trim()
                },
            )
            .to_string();
            let code = session_short_code(&conv.short_code, &conv.session_id);

            out.push(FlatSessionTreeRow {
                kind: SessionTreeRowKind::Conversation {
                    session_id: conv.session_id.clone(),
                    title: clean_title,
                    short_code: code,
                    has_subagents,
                    expanded: conv_expanded,
                },
                depth: 1,
                is_last_sibling: is_last_conv,
                parent_continues: false,
            });

            if conv_expanded {
                let sub_total = sub_rows.len();
                for (sub_idx, (sub_id, sub_name)) in sub_rows.into_iter().enumerate() {
                    out.push(FlatSessionTreeRow {
                        kind: SessionTreeRowKind::Subagent {
                            session_id: sub_id,
                            name: sub_name,
                        },
                        depth: 2,
                        is_last_sibling: sub_idx + 1 == sub_total,
                        parent_continues: !is_last_conv,
                    });
                }
            }
        }
    }
    out
}

pub(crate) fn step_tps_for_mode(step: &UsageStepRow, speed_mode: &str) -> Option<f64> {
    if speed_mode.eq_ignore_ascii_case("decode") {
        step.tps_decode
    } else {
        step.tps_e2e
    }
}

pub(crate) fn translate_filter_reason(reason: &str) -> String {
    match reason.trim() {
        "short_thinking_buffer" => "短思考缓冲 (降级 E2E)".to_string(),
        "buffered_tool_collapse" => "工具缓冲折叠".to_string(),
        "burst_artifact" => "突发伪影已过滤".to_string(),
        "implausible_latency" => "异常延迟已过滤".to_string(),
        "small_generation_sample" => "小样本仅 E2E".to_string(),
        "short_decode_duration" => "短解码仅 E2E".to_string(),
        other => other.to_string(),
    }
}

pub(crate) fn resolve_cache_badge_text(step: &UsageStepRow) -> Option<String> {
    if let Some(cause) = step.cache_cause_label.as_deref() {
        let trimmed = cause.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let event = step.cache_event.as_deref()?.trim();
    if event.is_empty() || event.eq_ignore_ascii_case("hit") || event.eq_ignore_ascii_case("none") {
        return None;
    }
    let label = match event {
        "ttl_expired" => "TTL 过期",
        "likely_ttl_expired" => "疑似 TTL 过期",
        "evicted" => "缓存淘汰",
        "prefix_mutated" => "前缀变更",
        "cold" | "cold_start" => "冷启动",
        other => other,
    };
    Some(label.to_string())
}

pub(crate) fn aggregate_turn_tokens(steps: &[UsageStepRow]) -> Option<u64> {
    let mut sum = 0u64;
    let mut any_present = false;
    for step in steps {
        if let Some(tokens) = step.total_tokens {
            sum = sum.saturating_add(tokens);
            any_present = true;
        }
    }
    any_present.then_some(sum)
}

pub(crate) struct SelectedSessionSnapshot {
    session_id: String,
    title: String,
    workspace: String,
    pub(crate) project_id: String,
    project_label: String,
    short_code: String,
    lifecycle_state: String,
    source_present: bool,
    account_id: String,
    account_ids: Vec<String>,
    pub(crate) account_segments: Vec<AccountSegment>,
    annotation: SessionAnnotation,
    lifecycle_events: Vec<LifecycleEvent>,
    pub(crate) step_series: Vec<StepSeriesPoint>,
    model_display: String,
    parent_session_id: Option<String>,
    pub(crate) subagent_count: u32,
    turns_count: u32,
    total_tokens: u64,
    cache_hit_rate: f64,
    avg_ttft_ms: Option<f64>,
    tps_e2e: Option<f64>,
    tps_decode: Option<f64>,
    cost_usd_est: f64,
    rollup_total_tokens: u64,
    rollup_cost_usd_est: f64,
    subagents: Vec<UsageSubagentRow>,
    pub(crate) turns: Vec<UsageTurnRow>,
    distinct_model_count: usize,
    models_used: Vec<UsageSessionModelUsed>,
    is_orchestrator: bool,
    orchestrator_roles: Option<UsageOrchestratorRoles>,
}

fn render_borderless_pill(label: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> impl IntoElement {
    let text = label.into();
    h_flex()
        .h(px(19.))
        .px(px(6.))
        .rounded(px(999.))
        .bg(bg)
        .items_center()
        .flex_shrink_0()
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .whitespace_nowrap()
                .child(text),
        )
}

fn lifecycle_pill_colors(
    lifecycle_state: &str,
    source_present: bool,
    palette: PanelPalette,
) -> (Hsla, Hsla) {
    if !source_present || lifecycle_state.eq_ignore_ascii_case("deleted_by_host") {
        return (palette.warning_bg, palette.warning_fg);
    }
    match lifecycle_state.trim().to_ascii_lowercase().as_str() {
        "active" => (palette.success_bg, palette.success_fg),
        "killed" => (palette.danger_bg, palette.danger_fg),
        "archived_by_host" => (palette.warning_bg, palette.warning_fg),
        _ => (palette.surface_subtle, palette.text_secondary),
    }
}

fn lifecycle_event_pill_colors(event_type: &str, palette: PanelPalette) -> (Hsla, Hsla) {
    match event_type.trim().to_ascii_lowercase().as_str() {
        "created" | "restored_by_host" => (palette.success_bg, palette.success_fg),
        "account_switched" => (palette.info_bg, palette.info_fg),
        "compacted" | "archived_by_host" | "deleted_by_host" => {
            (palette.warning_bg, palette.warning_fg)
        }
        "killed" => (palette.danger_bg, palette.danger_fg),
        "model_switched" => (palette.accent_soft, palette.accent_text),
        _ => (palette.surface_subtle, palette.text_secondary),
    }
}

fn render_soft_pill(
    label: impl Into<SharedString>,
    bg: Hsla,
    border: Hsla,
    fg: Hsla,
) -> impl IntoElement {
    let text = label.into();
    h_flex()
        .h(px(19.))
        .px(px(6.))
        .rounded(px(999.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .items_center()
        .flex_shrink_0()
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .whitespace_nowrap()
                .child(text),
        )
}

fn render_precision_pill(precision: &str, palette: PanelPalette) -> impl IntoElement + use<> {
    let is_exact = precision.eq_ignore_ascii_case("exact");
    let (bg, border, fg) = if is_exact {
        (palette.info_bg, palette.info_border, palette.info_fg)
    } else {
        (
            palette.surface_subtle,
            palette.border_default,
            palette.text_secondary,
        )
    };
    render_soft_pill(precision_badge_text(precision), bg, border, fg)
}

impl ControlPanelView {
    pub(crate) fn assign_usage_session_account(
        &mut self,
        session_id: String,
        account_id: String,
        cascade_subagents: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let sid = session_id.trim().to_string();
        if sid.is_empty() || self.usage.action_busy || self.usage.session_loading {
            return;
        }
        let target_account_id = normalize_account_id(&account_id);
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_sid = sid.clone();
        let req_aid = target_account_id.clone();

        cx.spawn(async move |this, cx| {
            let reply = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                let mut payload = json!({
                    "session_id": req_sid,
                    "account_id": req_aid,
                });
                if let Some(cascade) = cascade_subagents
                    && let Some(obj) = payload.as_object_mut()
                {
                    obj.insert("cascade_subagents".to_string(), json!(cascade));
                }
                dispatcher("AssignUsageSessionAccount", payload)
            })
            .await;

            let _ = this.update(cx, |panel, cx| {
                panel.usage.action_busy = false;
                match parse_envelope(reply) {
                    ParsedEnvelope::Ok { data, .. } => {
                        if let Ok(ledger) = serde_json::from_value::<UsageLedger>(data) {
                            panel.usage.dashboard.ledger = Some(ledger.clone());
                            panel.usage.ledger = ledger;
                        }
                        panel.usage.curve_cache = None;
                        for row in &mut panel.usage.dashboard.sessions {
                            if row.session_id == sid {
                                row.account_id = target_account_id.clone();
                            }
                        }
                        if let Some(detail) = panel.usage.session_detail.as_mut()
                            && (detail.session_id == sid || detail.session_id.is_empty())
                        {
                            detail.account_id = target_account_id.clone();
                        }
                        let account_label =
                            fmt_account_display(&target_account_id, &panel.usage.ledger.accounts);
                        panel.set_usage_banner(
                            SemanticTone::Success,
                            format!("已将会话归属更新为「{account_label}」。"),
                            cx,
                        );
                        panel.select_usage_session(sid, None, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_usage_banner(
                            SemanticTone::Danger,
                            format!("{}：{}", error.display_headline(), error.display_body()),
                            cx,
                        );
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_usage_banner(
                            SemanticTone::Danger,
                            format!("更新会话账号归属失败：{msg}"),
                            cx,
                        );
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn assign_usage_steps_account(
        &mut self,
        session_id: String,
        start_step_idx: i64,
        end_step_idx: i64,
        account_id: String,
        cx: &mut Context<Self>,
    ) {
        let sid = session_id.trim().to_string();
        if sid.is_empty() || self.usage.action_busy || self.usage.session_loading {
            return;
        }
        let target_account_id = normalize_account_id(&account_id);
        self.usage.action_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_sid = sid.clone();
        let req_aid = target_account_id.clone();

        cx.spawn(async move |this, cx| {
            let reply = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    dispatcher(
                        "AssignUsageStepsAccount",
                        json!({
                            "session_id": req_sid,
                            "start_step_idx": start_step_idx,
                            "end_step_idx": end_step_idx,
                            "account_id": req_aid,
                        }),
                    )
                })
                .await;

            let _ = this.update(cx, |panel, cx| {
                panel.usage.action_busy = false;
                match parse_envelope(reply) {
                    ParsedEnvelope::Ok { data, .. } => {
                        if let Ok(ledger) = serde_json::from_value::<UsageLedger>(data) {
                            panel.usage.dashboard.ledger = Some(ledger.clone());
                            panel.usage.ledger = ledger;
                        }
                        panel.usage.curve_cache = None;
                        let account_label =
                            fmt_account_display(&target_account_id, &panel.usage.ledger.accounts);
                        panel.set_usage_banner(
                            SemanticTone::Success,
                            format!(
                                "已将轨迹 #{start_step_idx}–#{end_step_idx} 归属更新为「{account_label}」。"
                            ),
                            cx,
                        );
                        panel.select_usage_session(sid, None, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_usage_banner(
                            SemanticTone::Danger,
                            format!("{}：{}", error.display_headline(), error.display_body()),
                            cx,
                        );
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_usage_banner(
                            SemanticTone::Danger,
                            format!("更新阶段账号归属失败：{msg}"),
                            cx,
                        );
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn open_adjust_attribution_modal(
        &mut self,
        snap: &SelectedSessionSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() || self.state.startup_error || snap.session_id.trim().is_empty() {
            return;
        }
        let default_mode = if !snap.account_segments.is_empty() {
            AttributionRangeMode::Segment
        } else {
            AttributionRangeMode::WholeSession
        };
        let first_seg = snap.account_segments.first();
        let start_val = first_seg
            .map(|s| s.start_step_idx.to_string())
            .or_else(|| snap.step_series.first().map(|p| p.step_idx.to_string()))
            .unwrap_or_else(|| "1".to_string());
        let end_val = first_seg
            .map(|s| s.end_step_idx.to_string())
            .or_else(|| snap.step_series.last().map(|p| p.step_idx.to_string()))
            .unwrap_or_else(|| start_val.clone());

        self.usage_inputs
            .adjust_start_step
            .update(cx, |input, cx| input.set_value(start_val, window, cx));
        self.usage_inputs
            .adjust_end_step
            .update(cx, |input, cx| input.set_value(end_val, window, cx));

        let default_target =
            if !snap.account_id.trim().is_empty() && !is_unattributed_account(&snap.account_id) {
                snap.account_id.trim().to_string()
            } else {
                self.usage
                    .ledger
                    .accounts
                    .first()
                    .map(|a| a.id.clone())
                    .unwrap_or_else(|| "unattributed".to_string())
            };
        self.usage.adjust_attribution_modal = Some(UsageAdjustAttributionModal {
            session_id: snap.session_id.clone(),
            mode: default_mode,
            target_account_id: default_target,
            selected_segment_index: first_seg.map(|s| s.segment_index as usize),
            cascade_subagents: self.usage.assign_cascade_subagents,
            restore_confirming: false,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_adjust_attribution_modal_for_segment(
        &mut self,
        session_id: String,
        seg_index: usize,
        start_step_idx: i64,
        end_step_idx: i64,
        current_account_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usage.is_busy() || self.state.startup_error || session_id.trim().is_empty() {
            return;
        }
        self.usage_inputs.adjust_start_step.update(cx, |input, cx| {
            input.set_value(start_step_idx.to_string(), window, cx)
        });
        self.usage_inputs.adjust_end_step.update(cx, |input, cx| {
            input.set_value(end_step_idx.to_string(), window, cx)
        });
        let default_target = if !current_account_id.trim().is_empty()
            && !is_unattributed_account(current_account_id)
        {
            current_account_id.trim().to_string()
        } else {
            self.usage
                .ledger
                .accounts
                .first()
                .map(|a| a.id.clone())
                .unwrap_or_else(|| "unattributed".to_string())
        };
        self.usage.adjust_attribution_modal = Some(UsageAdjustAttributionModal {
            session_id,
            mode: AttributionRangeMode::Segment,
            target_account_id: default_target,
            selected_segment_index: Some(seg_index),
            cascade_subagents: self.usage.assign_cascade_subagents,
            restore_confirming: false,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn submit_adjust_attribution_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.usage.adjust_attribution_modal.clone() else {
            return;
        };
        if modal.submitting || self.usage.action_busy || self.usage.session_loading {
            return;
        }
        let target_account_id = normalize_account_id(&modal.target_account_id);
        let sid = modal.session_id.clone();

        match modal.mode {
            AttributionRangeMode::WholeSession => {
                let cascade = modal.cascade_subagents;
                self.usage.adjust_attribution_modal = None;
                self.assign_usage_session_account(sid, target_account_id, Some(cascade), cx);
            }
            AttributionRangeMode::StepRange | AttributionRangeMode::Segment => {
                let start_raw = self
                    .usage_inputs
                    .adjust_start_step
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                let end_raw = self
                    .usage_inputs
                    .adjust_end_step
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                let (Ok(start_idx), Ok(end_idx)) =
                    (start_raw.parse::<i64>(), end_raw.parse::<i64>())
                else {
                    if let Some(m) = self.usage.adjust_attribution_modal.as_mut() {
                        m.error = Some("请输入合法的起止步号整数（如 1 到 120）。".to_string());
                    }
                    cx.notify();
                    return;
                };
                if start_idx < 0 || end_idx < start_idx {
                    if let Some(m) = self.usage.adjust_attribution_modal.as_mut() {
                        m.error = Some("步数区间非法：结束步号须大于等于起始步号。".to_string());
                    }
                    cx.notify();
                    return;
                }
                self.usage.adjust_attribution_modal = None;
                self.assign_usage_steps_account(sid, start_idx, end_idx, target_account_id, cx);
            }
        }
    }

    pub(crate) fn restore_usage_session_attribution(
        &mut self,
        session_id: String,
        cascade_subagents: bool,
        cx: &mut Context<Self>,
    ) {
        let sid = session_id.trim().to_string();
        if sid.is_empty() || self.usage.action_busy || self.usage.session_loading {
            return;
        }
        self.usage.action_busy = true;
        if let Some(m) = self.usage.adjust_attribution_modal.as_mut() {
            m.submitting = true;
            m.error = None;
        }
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_sid = sid.clone();
        cx.spawn(async move |this, cx| {
            let reply = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher(
                    "RestoreUsageSessionAttribution",
                    json!({
                        "session_id": req_sid,
                        "cascade_subagents": cascade_subagents,
                    }),
                )
            })
            .await;

            let _ = this.update(cx, |panel, cx| {
                panel.usage.action_busy = false;
                match parse_envelope(reply) {
                    ParsedEnvelope::Ok { data, .. } => {
                        if let Ok(ledger) = serde_json::from_value::<UsageLedger>(data) {
                            panel.usage.dashboard.ledger = Some(ledger.clone());
                            panel.usage.ledger = ledger;
                        }
                        panel.usage.curve_cache = None;
                        panel.usage.adjust_attribution_modal = None;
                        panel.set_usage_banner(
                            SemanticTone::Success,
                            "已按原始指纹与基线还原会话归属。",
                            cx,
                        );
                        panel.select_usage_session(sid, None, cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        let msg = format!("{}：{}", error.display_headline(), error.display_body());
                        if let Some(m) = panel.usage.adjust_attribution_modal.as_mut() {
                            m.submitting = false;
                            m.error = Some(msg.clone());
                        }
                        panel.set_usage_banner(SemanticTone::Danger, msg, cx);
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        let full = format!("还原会话归属失败：{msg}");
                        if let Some(m) = panel.usage.adjust_attribution_modal.as_mut() {
                            m.submitting = false;
                            m.error = Some(full.clone());
                        }
                        panel.set_usage_banner(SemanticTone::Danger, full, cx);
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn save_usage_session_annotation(
        &mut self,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        let sid = session_id.trim().to_string();
        if sid.is_empty() || self.usage.annotation_saving || self.usage.action_busy {
            return;
        }
        let note = self
            .usage_inputs
            .annotation_note_input
            .read(cx)
            .value()
            .to_string();
        if note.chars().count() > 500 {
            self.set_usage_banner(
                SemanticTone::Warning,
                "短备注最多 500 个字符，请精简后再保存。",
                cx,
            );
            return;
        }
        let tags = self.usage.annotation_tags.clone();
        if tags.len() > 16 || tags.iter().any(|t| t.chars().count() > 32) {
            self.set_usage_banner(
                SemanticTone::Warning,
                "标签数量或长度超出限制（最多 16 个，单个最多 32 字符）。",
                cx,
            );
            return;
        }
        let pinned = self.usage.annotation_pinned;
        let exclude = self.usage.annotation_exclude_from_totals;
        let cascade_subagents = self
            .resolve_selected_session_snapshot()
            .filter(|s| s.session_id == sid && s.subagent_count > 0)
            .map(|_| self.usage.annotation_cascade_subagents);

        self.usage.annotation_saving = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_sid = sid.clone();
        let req_tags = tags.clone();
        let req_note = note.clone();

        cx.spawn(async move |this, cx| {
            let reply = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                let mut payload = json!({
                    "session_id": req_sid,
                    "tags": req_tags,
                    "note": req_note,
                    "pinned": pinned,
                    "exclude_from_totals": exclude,
                });
                if let Some(cascade) = cascade_subagents
                    && let Some(obj) = payload.as_object_mut()
                {
                    obj.insert("cascade_subagents".to_string(), json!(cascade));
                }
                dispatcher("SaveUsageSessionAnnotation", payload)
            })
            .await;

            let _ = this.update(cx, |panel, cx| {
                panel.usage.annotation_saving = false;
                match parse_envelope(reply) {
                    ParsedEnvelope::Ok { data, .. } => {
                        let parsed = data
                            .get("annotation")
                            .cloned()
                            .and_then(|v| serde_json::from_value::<SessionAnnotation>(v).ok())
                            .or_else(|| serde_json::from_value::<SessionAnnotation>(data).ok())
                            .filter(|ann| {
                                ann.updated_at_ms > 0
                                    || ann.tags == tags
                                    || ann.note == note
                                    || ann.pinned == pinned
                                    || ann.exclude_from_totals == exclude
                            });
                        let saved = parsed.unwrap_or(SessionAnnotation {
                            tags: tags.clone(),
                            note: note.clone(),
                            pinned,
                            exclude_from_totals: exclude,
                            updated_at_ms: 0,
                        });
                        if let Some(detail) = panel.usage.session_detail.as_mut()
                            && (detail.session_id == sid || detail.session_id.is_empty())
                        {
                            detail.annotation = saved.clone();
                        }
                        for row in &mut panel.usage.dashboard.sessions {
                            if row.session_id == sid {
                                row.annotation = saved.clone();
                            }
                        }
                        panel.usage.annotation_session_id = Some(sid.clone());
                        panel.usage.annotation_tags = saved.tags;
                        panel.usage.annotation_pinned = saved.pinned;
                        panel.usage.annotation_exclude_from_totals = saved.exclude_from_totals;
                        panel.set_usage_banner(SemanticTone::Success, "已保存对话标记。", cx);
                        panel.reload_usage_dashboard(false, cx);
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_usage_banner(
                            SemanticTone::Danger,
                            format!("{}：{}", error.display_headline(), error.display_body()),
                            cx,
                        );
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_usage_banner(
                            SemanticTone::Danger,
                            format!("保存对话标记失败：{msg}"),
                            cx,
                        );
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn resolve_selected_session_snapshot(&self) -> Option<SelectedSessionSnapshot> {
        let selected_id = self
            .usage
            .selected_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                self.usage
                    .session_detail
                    .as_ref()
                    .map(|d| d.session_id.trim().to_string())
                    .filter(|s| !s.is_empty())
            })?;

        let detail_opt: Option<&UsageSessionDetail> =
            self.usage.session_detail.as_ref().filter(|d| {
                let d_id = d.session_id.trim();
                d_id.is_empty() || d_id == selected_id
            });
        let summary_opt: Option<&UsageSessionSummary> = self
            .usage
            .dashboard
            .sessions
            .iter()
            .find(|s| s.session_id == selected_id);

        if let Some(d) = detail_opt {
            let title = if !d.title.trim().is_empty() {
                d.title.clone()
            } else {
                summary_opt.map(|s| s.title.clone()).unwrap_or_default()
            };
            let workspace = if !d.workspace.trim().is_empty() {
                d.workspace.clone()
            } else {
                summary_opt.map(|s| s.workspace.clone()).unwrap_or_default()
            };
            let model_display = if !d.model_display.trim().is_empty() {
                d.model_display.clone()
            } else {
                summary_opt
                    .map(|s| s.model_display.clone())
                    .unwrap_or_default()
            };
            let parent_session_id = d
                .parent_session_id
                .clone()
                .or_else(|| summary_opt.and_then(|s| s.parent_session_id.clone()));
            let subagent_count = if d.subagent_count > 0 {
                d.subagent_count
            } else if !d.subagents.is_empty() {
                d.subagents.len() as u32
            } else {
                summary_opt.map_or(0, |s| s.subagent_count)
            };
            let turns_count = if d.turns_count > 0 {
                d.turns_count
            } else if !d.turns.is_empty() {
                d.turns.len() as u32
            } else {
                summary_opt.map_or(0, |s| s.turns_count)
            };

            let project_id = if !d.project_id.trim().is_empty() {
                d.project_id.clone()
            } else {
                summary_opt
                    .map(|s| s.project_id.clone())
                    .unwrap_or_default()
            };
            let project_label = if !d.project_label.trim().is_empty() {
                d.project_label.clone()
            } else {
                summary_opt
                    .map(|s| s.project_label.clone())
                    .unwrap_or_default()
            };
            let short_code = if !d.short_code.trim().is_empty() {
                d.short_code.clone()
            } else {
                summary_opt
                    .map(|s| s.short_code.clone())
                    .unwrap_or_default()
            };
            let lifecycle_state = if !d.lifecycle_state.trim().is_empty() {
                d.lifecycle_state.clone()
            } else {
                summary_opt
                    .map(|s| s.lifecycle_state.clone())
                    .unwrap_or_else(|| "idle".to_string())
            };
            let source_present = d.source_present && summary_opt.is_none_or(|s| s.source_present);
            let account_ids = summary_opt
                .map(|s| s.account_ids.clone())
                .unwrap_or_default();
            let account_segments = if !d.account_segments.is_empty() {
                d.account_segments.clone()
            } else {
                summary_opt
                    .map(|s| s.account_segments.clone())
                    .unwrap_or_default()
            };

            let rollup_total_tokens = if d.rollup_total_tokens > 0 {
                d.rollup_total_tokens
            } else if let Some(s) = summary_opt
                && s.rollup_total_tokens > 0
            {
                s.rollup_total_tokens
            } else {
                d.total_tokens.saturating_add(
                    d.subagents
                        .iter()
                        .fold(0u64, |acc, sub| acc.saturating_add(sub.total_tokens)),
                )
            };
            let rollup_cost_usd_est = if d.rollup_cost_usd_est > 0.0 {
                d.rollup_cost_usd_est
            } else if let Some(s) = summary_opt
                && s.rollup_cost_usd_est > 0.0
            {
                s.rollup_cost_usd_est
            } else {
                d.cost_usd_est
            };

            return Some(SelectedSessionSnapshot {
                session_id: selected_id,
                title,
                workspace,
                project_id,
                project_label,
                short_code,
                lifecycle_state,
                source_present,
                account_id: d.account_id.clone(),
                account_ids,
                account_segments,
                annotation: d.annotation.clone(),
                lifecycle_events: d.lifecycle_events.clone(),
                step_series: d.step_series.clone(),
                model_display,
                parent_session_id,
                subagent_count,
                turns_count,
                total_tokens: d.total_tokens,
                cache_hit_rate: d.cache_hit_rate,
                avg_ttft_ms: d
                    .avg_ttft_ms
                    .or_else(|| summary_opt.and_then(|s| s.avg_ttft_ms)),
                tps_e2e: d.tps_e2e.or_else(|| summary_opt.and_then(|s| s.tps_e2e)),
                tps_decode: d
                    .tps_decode
                    .or_else(|| summary_opt.and_then(|s| s.tps_decode)),
                cost_usd_est: d.cost_usd_est,
                rollup_total_tokens,
                rollup_cost_usd_est,
                subagents: d.subagents.clone(),
                turns: d.turns.clone(),
                distinct_model_count: if d.distinct_model_count > 0 {
                    d.distinct_model_count
                } else {
                    summary_opt
                        .map(|s| s.distinct_model_count)
                        .unwrap_or(d.models_used.len())
                },
                models_used: if !d.models_used.is_empty() {
                    d.models_used.clone()
                } else {
                    summary_opt
                        .map(|s| s.models_used.clone())
                        .unwrap_or_default()
                },
                is_orchestrator: d.is_orchestrator
                    || summary_opt.is_some_and(|s| s.is_orchestrator),
                orchestrator_roles: d
                    .orchestrator_roles
                    .clone()
                    .or_else(|| summary_opt.and_then(|s| s.orchestrator_roles.clone())),
            });
        }

        summary_opt.map(|s| SelectedSessionSnapshot {
            session_id: selected_id,
            title: s.title.clone(),
            workspace: s.workspace.clone(),
            project_id: s.project_id.clone(),
            project_label: s.project_label.clone(),
            short_code: s.short_code.clone(),
            lifecycle_state: s.lifecycle_state.clone(),
            source_present: s.source_present,
            account_id: s.account_id.clone(),
            account_ids: s.account_ids.clone(),
            account_segments: s.account_segments.clone(),
            annotation: s.annotation.clone(),
            lifecycle_events: Vec::new(),
            step_series: Vec::new(),
            model_display: s.model_display.clone(),
            parent_session_id: s.parent_session_id.clone(),
            subagent_count: s.subagent_count,
            turns_count: s.turns_count,
            total_tokens: s.total_tokens,
            cache_hit_rate: s.cache_hit_rate,
            avg_ttft_ms: s.avg_ttft_ms,
            tps_e2e: s.tps_e2e,
            tps_decode: s.tps_decode,
            cost_usd_est: s.cost_usd_est,
            rollup_total_tokens: if s.rollup_total_tokens > 0 {
                s.rollup_total_tokens
            } else {
                s.total_tokens
            },
            rollup_cost_usd_est: if s.rollup_cost_usd_est > 0.0 {
                s.rollup_cost_usd_est
            } else {
                s.cost_usd_est
            },
            subagents: Vec::new(),
            turns: Vec::new(),
            distinct_model_count: s.distinct_model_count,
            models_used: s.models_used.clone(),
            is_orchestrator: s.is_orchestrator,
            orchestrator_roles: s.orchestrator_roles.clone(),
        })
    }

    pub(crate) fn render_usage_sessions_section(
        &mut self,
        palette: PanelPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(snap) = self.resolve_selected_session_snapshot()
            && self.usage.annotation_session_id.as_deref() != Some(snap.session_id.as_str())
        {
            self.usage.annotation_session_id = Some(snap.session_id.clone());
            self.usage.annotation_tags = snap.annotation.tags.clone();
            self.usage.annotation_pinned = snap.annotation.pinned;
            self.usage.annotation_exclude_from_totals = snap.annotation.exclude_from_totals;
            let note_val = snap.annotation.note.clone();
            self.usage_inputs
                .annotation_note_input
                .update(cx, |input, cx| {
                    input.set_value(note_val, window, cx);
                });
            self.usage_inputs
                .annotation_tag_input
                .update(cx, |input, cx| {
                    input.set_value("", window, cx);
                });
        }

        let left_pane = self.render_sessions_left_pane(palette, window, cx);
        let right_pane = self.render_sessions_right_pane(palette, window, cx);

        v_flex()
            .id("usage-sessions-section")
            .role(Role::Region)
            .aria_label("会话钻取与上下文膨胀源定位")
            .accessibility_id("usage.sessions.section")
            .test_support()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .gap(px(12.))
                    .child(left_pane)
                    .child(right_pane),
            )
            .into_any_element()
    }

    fn render_context_hogs_quick_jump_bar(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hogs: Vec<UsageContextHog> = self
            .usage
            .session_detail
            .as_ref()
            .and_then(|d| d.context_breakdown.as_ref())
            .map(|c| &c.top_hogs)
            .unwrap_or(&self.usage.dashboard.active_context.top_hogs)
            .clone();

        let scope_sid = self
            .usage
            .selected_session_id
            .clone()
            .unwrap_or_else(|| self.usage.dashboard.active_context.session_id.clone());
        let highlighted_turn = self.usage.highlighted_turn;

        h_flex()
            .id("usage-context-hogs-bar")
            .role(Role::Region)
            .aria_label("上下文膨胀源快速定位栏")
            .accessibility_id("usage.sessions.hogs_bar")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .px(px(12.))
            .py(px(8.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .items_center()
            .flex_wrap()
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        div()
                            .size(px(6.))
                            .rounded(px(999.))
                            .bg(palette.accent)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("膨胀源快跳"),
                    )
                    .child(render_precision_pill("estimated", palette)),
            )
            .child(
                div()
                    .w(px(1.))
                    .h(px(14.))
                    .bg(palette.border_default)
                    .flex_shrink_0(),
            )
            .map(|bar| {
                if hogs.is_empty() {
                    bar.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(palette.text_muted)
                            .child(
                                "当前会话暂无显著上下文膨胀项（点击芯片可直接定位并展开对应回合）",
                            ),
                    )
                } else {
                    bar.children(hogs.into_iter().map(|hog| {
                        let hog_turn = hog.turn;
                        let hog_step = hog.step_index;
                        let chip_text = format_hog_chip_text(&hog);
                        let is_active = highlighted_turn == Some(hog_turn);
                        let domain_key = format!(
                            "{scope_sid}-t{hog_turn}-s{hog_step}-{}-{}-{}",
                            hog.tokens_est,
                            hog.category.trim(),
                            hog.label.trim()
                        );
                        let a11y_id = format!("usage.sessions.hog.t{hog_turn}.s{hog_step}");
                        let a11y_label = format!(
                            "定位到回合 #{} 膨胀源 {}，估算新增 {} Token",
                            hog_turn,
                            hog_display_label(&hog),
                            fmt_tokens_compact(hog.tokens_est)
                        );
                        let selected_sid = self.usage.selected_session_id.clone();

                        Button::new(SharedString::from(format!("usage-hog-chip-{domain_key}")))
                            .accessibility_id(a11y_id)
                            .accessibility_label(a11y_label)
                            .label(chip_text)
                            .secondary()
                            .small()
                            .compact()
                            .selected(is_active)
                            .toggled(is_active)
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(if is_active {
                                palette.accent
                            } else {
                                palette.border_default
                            })
                            .bg(if is_active {
                                palette.accent_soft
                            } else {
                                palette.surface_subtle
                            })
                            .text_color(if is_active {
                                palette.accent_text
                            } else {
                                palette.text_primary
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target_sid = this
                                    .usage
                                    .selected_session_id
                                    .clone()
                                    .or_else(|| selected_sid.clone());
                                this.jump_to_context_hog(target_sid, hog_turn, cx);
                                this.usage.expanded_turns.insert(hog_turn);
                                this.usage.highlighted_turn = Some(hog_turn);
                                cx.notify();
                            }))
                    }))
                }
            })
            .into_any_element()
    }

    fn render_sessions_left_pane(
        &self,
        palette: PanelPalette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let search_query = self
            .usage_inputs
            .session_search
            .read(cx)
            .value()
            .to_string();
        let total_count = self.usage.dashboard.sessions.len();
        let detail_parent_id = self
            .usage
            .session_detail
            .as_ref()
            .map(|d| d.session_id.as_str())
            .filter(|s| !s.trim().is_empty())
            .or(self.usage.selected_session_id.as_deref());
        let detail_subagents = self
            .usage
            .session_detail
            .as_ref()
            .map(|d| d.subagents.as_slice())
            .unwrap_or(&[]);
        let tree_sig = crate::usage_chart_cache::session_tree_signature(
            &self.usage.dashboard.sessions,
            &search_query,
            &self.usage.filters.lifecycle_state,
            &self.usage.filters.tag,
            detail_parent_id,
            detail_subagents,
            &self.usage.subagent_roles_by_id,
            self.usage.selected_session_id.as_deref(),
            &self.usage.collapsed_projects,
            &self.usage.expanded_session_trees,
        );
        let (filtered_count, any_filter_active, flat_rows) = {
            let mut cache = self.usage.session_tree_cache.borrow_mut();
            let hit = cache
                .as_ref()
                .filter(|c| c.signature == tree_sig && c.total_count == total_count);
            if let Some(c) = hit {
                (
                    c.filtered_count,
                    c.any_filter_active,
                    std::sync::Arc::clone(&c.flat_rows),
                )
            } else {
                let filtered_rows: Vec<UsageSessionSummary> = filter_usage_sessions_v11(
                    &self.usage.dashboard.sessions,
                    &self.usage.filters,
                    &self.usage.ledger.accounts,
                )
                .into_iter()
                .cloned()
                .collect();
                let filtered_count = filtered_rows.len();
                let any_filter_active = !search_query.trim().is_empty()
                    || !self
                        .usage
                        .filters
                        .lifecycle_state
                        .eq_ignore_ascii_case("all")
                    || !self.usage.filters.tag.trim().is_empty()
                    || filtered_count != total_count;
                let flat_rows: std::sync::Arc<[FlatSessionTreeRow]> =
                    std::sync::Arc::from(build_flat_session_tree(
                        &filtered_rows,
                        detail_parent_id,
                        detail_subagents,
                        &self.usage.subagent_roles_by_id,
                        self.usage.selected_session_id.as_deref(),
                        &self.usage.collapsed_projects,
                        &self.usage.expanded_session_trees,
                    ));
                *cache = Some(crate::usage_chart_cache::CachedSessionTree {
                    signature: tree_sig,
                    total_count,
                    filtered_count,
                    any_filter_active,
                    flat_rows: std::sync::Arc::clone(&flat_rows),
                });
                (filtered_count, any_filter_active, flat_rows)
            }
        };

        let list_body = if total_count == 0 {
            v_flex()
                .id("usage-sessions-empty-all")
                .role(Role::Status)
                .aria_label("当前筛选范围内暂无会话记录")
                .test_support()
                .flex_1()
                .w_full()
                .px(px(14.))
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child("当前范围内暂无会话记录"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child("切换上方时间范围或刷新本地索引"),
                )
                .child(
                    Button::new("usage-sessions-reload-btn")
                        .accessibility_id("usage.sessions.reload")
                        .accessibility_label("刷新会话用量数据")
                        .label("刷新数据")
                        .secondary()
                        .small()
                        .disabled(self.usage.action_busy || self.usage.session_loading)
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(palette.border_strong)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reload_usage_dashboard(true, cx);
                        })),
                )
                .into_any_element()
        } else if filtered_count == 0 {
            v_flex()
                .id("usage-sessions-empty-filter")
                .role(Role::Status)
                .aria_label("未找到匹配搜索关键词的会话")
                .test_support()
                .flex_1()
                .w_full()
                .px(px(14.))
                .items_center()
                .justify_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child("未找到匹配的会话"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child(if search_query.trim().is_empty() {
                            "当前筛选条件下无匹配会话".to_string()
                        } else {
                            format!("无匹配「{}」的记录", search_query.trim())
                        }),
                )
                .into_any_element()
        } else {
            let row_count = flat_rows.len();
            let rows_rc = Rc::new(flat_rows);
            let selected_sid = self.usage.selected_session_id.clone();
            let mono_for_list = mono.clone();
            let view = cx.entity().clone();
            let tree_scroll = self.usage.sessions_tree_scroll.clone();

            div()
                .id("usage-sessions-list")
                .role(Role::List)
                .aria_label("会话层级列表")
                .accessibility_id("usage.sessions.list")
                .test_support()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(
                    uniform_list(
                        "usage-sessions-tree-virtual",
                        row_count,
                        move |range, _, _| {
                            let mut out = Vec::with_capacity(range.len());
                            for ix in range {
                                let Some(row) = rows_rc.get(ix) else {
                                    continue;
                                };
                                out.push(Self::render_flat_tree_row(
                                    ix,
                                    row,
                                    selected_sid.as_deref(),
                                    palette,
                                    &mono_for_list,
                                    view.clone(),
                                ));
                            }
                            out
                        },
                    )
                    .size_full()
                    .px(px(6.))
                    .py(px(4.))
                    .track_scroll(&tree_scroll),
                )
                .into_any_element()
        };

        v_flex()
            .id("usage-sessions-left-pane")
            .role(Role::Region)
            .aria_label("会话搜索与层级列表")
            .accessibility_id("usage.sessions.list_pane")
            .test_support()
            .w(px(236.))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .rounded(px(8.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.hairline)
            .child(
                v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(8.))
                    .py(px(8.))
                    .gap(px(6.))
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("会话目录"),
                            )
                            .child(
                                div()
                                    .font_family(mono)
                                    .text_size(px(10.5))
                                    .text_color(palette.text_muted)
                                    .child(if !any_filter_active {
                                        format!("{total_count}")
                                    } else {
                                        format!("{filtered_count}/{total_count}")
                                    }),
                            ),
                    )
                    .child(
                        Input::new(&self.usage_inputs.session_search)
                            .id("usage-sessions-search")
                            .w_full()
                            .h(px(28.))
                            .cleanable(true)
                            .aria_label("搜索会话标题、工作区或会话标识")
                            .accessibility_id("usage.sessions.search")
                            .prefix(
                                Icon::new(LucideIcon::Search)
                                    .size(px(12.5))
                                    .text_color(palette.text_muted),
                            ),
                    ),
            )
            .child(list_body)
            .into_any_element()
    }

    fn render_flat_tree_row(
        ix: usize,
        row: &FlatSessionTreeRow,
        selected_session_id: Option<&str>,
        palette: PanelPalette,
        mono: &SharedString,
        view: gpui_kit::Entity<ControlPanelView>,
    ) -> AnyElement {
        const ROW_H: f32 = 38.0;
        const HALF_H: f32 = ROW_H * 0.5;
        let line_color = palette.border_strong.opacity(0.75);

        match &row.kind {
            SessionTreeRowKind::Project {
                key,
                label,
                expanded,
                conversation_count: _,
            } => {
                let toggle_key = key.clone();
                let caret = if *expanded {
                    LucideIcon::ChevronDown
                } else {
                    LucideIcon::ChevronRight
                };
                let view_click = view.clone();
                h_flex()
                    .id(SharedString::from(format!("usage-tree-project-{ix}")))
                    .role(Role::Button)
                    .aria_label(format!(
                        "{}项目 {label}",
                        if *expanded { "收起" } else { "展开" }
                    ))
                    .aria_expanded(*expanded)
                    .test_support()
                    .w_full()
                    .h(px(ROW_H))
                    .px(px(6.))
                    .gap(px(5.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .items_center()
                    .hover(|s| s.bg(palette.surface_subtle))
                    .on_click(move |_, _, cx| {
                        let k = toggle_key.clone();
                        view_click.update(cx, |this, cx| {
                            if this.usage.collapsed_projects.contains(&k) {
                                this.usage.collapsed_projects.remove(&k);
                            } else {
                                this.usage.collapsed_projects.insert(k);
                            }
                            this.queue_ui_preferences_save(cx);
                            cx.notify();
                        });
                    })
                    .child(
                        Icon::new(caret)
                            .size(px(12.))
                            .text_color(palette.text_muted)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_secondary)
                            .child(label.clone()),
                    )
                    .into_any_element()
            }
            SessionTreeRowKind::Conversation {
                session_id,
                title,
                short_code,
                has_subagents,
                expanded,
            } => {
                let is_selected = selected_session_id.is_some_and(|sel| sel == session_id.as_str());
                let sid_select = session_id.clone();
                let sid_toggle = session_id.clone();
                let view_select = view.clone();
                let view_toggle = view.clone();
                let v_pipe_h = if row.is_last_sibling { HALF_H } else { ROW_H };
                let caret = if *expanded {
                    LucideIcon::ChevronDown
                } else {
                    LucideIcon::ChevronRight
                };

                let connector = div()
                    .relative()
                    .w(px(18.))
                    .h(px(ROW_H))
                    .flex_shrink_0()
                    .child(
                        div()
                            .absolute()
                            .left(px(9.))
                            .top(px(0.))
                            .w(px(1.))
                            .h(px(v_pipe_h))
                            .bg(line_color),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(9.))
                            .top(px(HALF_H))
                            .w(px(9.))
                            .h(px(1.))
                            .bg(line_color),
                    );

                let caret_el: AnyElement = if *has_subagents {
                    Button::new(SharedString::from(format!(
                        "usage-tree-toggle-sub-{session_id}"
                    )))
                    .accessibility_id(SharedString::from(format!(
                        "usage.sessions.tree.toggle_sub.{session_id}"
                    )))
                    .accessibility_label(if *expanded {
                        format!("收起 {title} 的子代理")
                    } else {
                        format!("展开 {title} 的子代理")
                    })
                    .ghost()
                    .xsmall()
                    .compact()
                    .w(px(18.))
                    .h(px(22.))
                    .p(px(0.))
                    .flex_shrink_0()
                    .rounded(px(3.))
                    .icon(
                        Icon::new(caret)
                            .size(px(11.))
                            .text_color(palette.text_muted),
                    )
                    .on_click(move |_, _, cx| {
                        let s = sid_toggle.clone();
                        view_toggle.update(cx, |this, cx| {
                            if this.usage.expanded_session_trees.contains(&s) {
                                this.usage.expanded_session_trees.remove(&s);
                            } else {
                                this.usage.expanded_session_trees.insert(s);
                            }
                            cx.notify();
                        });
                    })
                    .into_any_element()
                } else {
                    div().w(px(6.)).flex_shrink_0().into_any_element()
                };

                h_flex()
                    .w_full()
                    .h(px(ROW_H))
                    .items_center()
                    .child(connector)
                    .child(caret_el)
                    .child(
                        h_flex()
                            .id(SharedString::from(format!(
                                "usage-session-item-{session_id}"
                            )))
                            .accessibility_id(format!("usage.sessions.item.{session_id}"))
                            .aria_label(format!("{title}，{short_code}"))
                            .role(Role::Button)
                            .aria_selected(is_selected)
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .h(px(ROW_H - 4.))
                            .pl(px(8.))
                            .pr(px(8.))
                            .gap(px(4.))
                            .rounded(px(5.))
                            .relative()
                            .cursor_pointer()
                            .items_center()
                            .bg(if is_selected {
                                palette.accent_soft
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .when(is_selected, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left(px(0.))
                                        .top(px(6.))
                                        .bottom(px(6.))
                                        .w(px(2.))
                                        .rounded(px(999.))
                                        .bg(palette.accent),
                                )
                            })
                            .when(!is_selected, |el| {
                                el.hover(|s| s.bg(palette.surface_subtle))
                            })
                            .on_click(move |_, _, cx| {
                                let s = sid_select.clone();
                                view_select.update(cx, |this, cx| {
                                    this.select_usage_session(s, None, cx);
                                });
                            })
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .justify_center()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .w_full()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(12.))
                                            .line_height(px(15.))
                                            .font_weight(if is_selected {
                                                FontWeight::BOLD
                                            } else {
                                                FontWeight::SEMIBOLD
                                            })
                                            .text_color(if is_selected {
                                                palette.text_primary
                                            } else {
                                                palette.text_secondary
                                            })
                                            .child(title.clone()),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_family(mono.clone())
                                            .text_size(px(10.5))
                                            .line_height(px(13.))
                                            .text_color(palette.text_muted)
                                            .child(short_code.clone()),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            SessionTreeRowKind::Subagent { session_id, name } => {
                let can_select = !session_id.trim().is_empty();
                let is_selected =
                    can_select && selected_session_id.is_some_and(|sel| sel == session_id.as_str());
                let sid_select = session_id.clone();
                let view_select = view.clone();
                let v_pipe_h = if row.is_last_sibling { HALF_H } else { ROW_H };
                let item_id = if can_select {
                    SharedString::from(format!("usage-session-item-{session_id}"))
                } else {
                    SharedString::from(format!("usage-tree-subagent-{ix}"))
                };

                let connector = div()
                    .relative()
                    .w(px(34.))
                    .h(px(ROW_H))
                    .flex_shrink_0()
                    .when(row.parent_continues, |c| {
                        c.child(
                            div()
                                .absolute()
                                .left(px(9.))
                                .top(px(0.))
                                .w(px(1.))
                                .h(px(ROW_H))
                                .bg(line_color),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(25.))
                            .top(px(0.))
                            .w(px(1.))
                            .h(px(v_pipe_h))
                            .bg(line_color),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(25.))
                            .top(px(HALF_H))
                            .w(px(9.))
                            .h(px(1.))
                            .bg(line_color),
                    );

                h_flex()
                    .w_full()
                    .h(px(ROW_H))
                    .items_center()
                    .child(connector)
                    .child(
                        h_flex()
                            .id(item_id)
                            .aria_label(format!("子代理 {name}"))
                            .when(can_select, |el| {
                                el.accessibility_id(format!("usage.sessions.item.{session_id}"))
                                    .role(Role::Button)
                                    .aria_selected(is_selected)
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx| {
                                        let s = sid_select.clone();
                                        view_select.update(cx, |this, cx| {
                                            this.select_usage_session(s, None, cx);
                                        });
                                    })
                            })
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .h(px(ROW_H - 8.))
                            .px(px(6.))
                            .rounded(px(5.))
                            .relative()
                            .items_center()
                            .bg(if is_selected {
                                palette.accent_soft
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .when(is_selected, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left(px(0.))
                                        .top(px(5.))
                                        .bottom(px(5.))
                                        .w(px(2.))
                                        .rounded(px(999.))
                                        .bg(palette.accent),
                                )
                            })
                            .when(can_select && !is_selected, |el| {
                                el.hover(|s| s.bg(palette.surface_subtle))
                            })
                            .child(
                                div()
                                    .w_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(11.5))
                                    .font_weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if is_selected {
                                        palette.accent_text
                                    } else {
                                        palette.text_muted
                                    })
                                    .child(name.clone()),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_sessions_right_pane(
        &mut self,
        palette: PanelPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono = cx.theme().mono_font_family.clone();
        let is_decode = self.usage.speed_mode.eq_ignore_ascii_case("decode");
        let Some(snapshot) = self.resolve_selected_session_snapshot() else {
            let has_sessions = !self.usage.dashboard.sessions.is_empty();
            return v_flex()
                .id("usage-sessions-right-empty")
                .role(Role::Region)
                .aria_label("选中会话详情与回合单步拆解")
                .accessibility_id("usage.sessions.detail_pane")
                .test_support()
                .flex_1()
                .min_w_0()
                .h_full()
                .min_h_0()
                .rounded(px(8.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.hairline)
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child(if has_sessions {
                            "请从左侧目录选择一条会话"
                        } else {
                            "暂无可钻取的会话详情"
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(palette.text_muted)
                        .child("可在此查看交互式三同轴时序、生命周期时间轴与回合明细"),
                )
                .into_any_element();
        };

        let summary_header = self.render_selected_session_header(&snapshot, palette, cx);
        let tri_curves_section = self.render_interactive_session_tri_axis_curves(
            &snapshot.session_id,
            &snapshot.step_series,
            &snapshot.account_segments,
            &self.usage.ledger.accounts.clone(),
            is_decode,
            palette,
            &mono,
            cx,
        );

        let active_tab = self.usage.sessions_detail_tab;
        let sub_tab_label = if snapshot.subagents.is_empty() {
            "子代理".to_string()
        } else {
            format!("子代理 ({})", snapshot.subagents.len())
        };
        let tabs: [(SessionDetailTab, String, &'static str, &'static str); 4] = [
            (
                SessionDetailTab::Turns,
                "回合明细".to_string(),
                "usage-session-tab-timeline",
                "usage.sessions.tab.turns",
            ),
            (
                SessionDetailTab::Lifecycle,
                "生命周期".to_string(),
                "usage-session-tab-lifecycle",
                "usage.sessions.tab.lifecycle",
            ),
            (
                SessionDetailTab::Subagents,
                sub_tab_label,
                "usage-session-tab-subagents",
                "usage.sessions.tab.subagents",
            ),
            (
                SessionDetailTab::HogsAndAnnotation,
                "大户与标记".to_string(),
                "usage-session-tab-annotation",
                "usage.sessions.tab.annotation",
            ),
        ];

        let detail_tabs = h_flex()
            .id("usage-session-detail-tabs")
            .w_full()
            .gap(px(18.))
            .border_b_1()
            .border_color(palette.hairline)
            .items_end()
            .children(tabs.into_iter().map(|(tab, label, id, a11y_id)| {
                let selected = active_tab == tab;
                div()
                    .id(id)
                    .role(Role::Tab)
                    .accessibility_id(a11y_id)
                    .aria_label(label.clone())
                    .aria_selected(selected)
                    .test_support()
                    .relative()
                    .cursor_pointer()
                    .pb(px(8.))
                    .pt(px(2.))
                    .text_size(px(12.5))
                    .font_weight(if selected {
                        FontWeight::BOLD
                    } else {
                        FontWeight::SEMIBOLD
                    })
                    .text_color(if selected {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    })
                    .hover(|s| s.text_color(palette.text_primary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.usage.sessions_detail_tab != tab {
                            this.usage.sessions_detail_tab = tab;
                            this.queue_ui_preferences_save(cx);
                            cx.notify();
                        }
                    }))
                    .child(label)
                    .when(selected, |el| el.border_b_2().border_color(palette.accent))
            }));

        let tab_body: AnyElement = match active_tab {
            SessionDetailTab::Turns => self.render_session_turns_drilldown(&snapshot, palette, cx),
            SessionDetailTab::Lifecycle => {
                self.render_session_timeline_section(&snapshot, palette, cx)
            }
            SessionDetailTab::Subagents => {
                if snapshot.subagents.is_empty() {
                    v_flex()
                        .id("usage-session-subagents-empty")
                        .test_support()
                        .w_full()
                        .py(px(18.))
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_secondary)
                                .child("当前对话暂无子代理记录"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.text_muted)
                                .child("派生子代理后会在此与左侧树状目录同步展示"),
                        )
                        .into_any_element()
                } else {
                    self.render_session_subagents_strip(&snapshot.subagents, palette, cx)
                }
            }
            SessionDetailTab::HogsAndAnnotation => v_flex()
                .w_full()
                .gap(px(12.))
                .child(self.render_context_hogs_quick_jump_bar(palette, cx))
                .child(self.render_session_annotation_section(&snapshot, palette, window, cx))
                .into_any_element(),
        };

        v_flex()
            .id("usage-sessions-right-pane")
            .role(Role::Region)
            .aria_label("选中会话详情与回合单步拆解")
            .accessibility_id("usage.sessions.detail_pane")
            .test_support()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .rounded(px(8.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.hairline)
            .child(summary_header)
            .child(
                v_flex()
                    .id("usage-sessions-detail-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .id("usage-sessions-detail-content")
                            .w_full()
                            .px(px(14.))
                            .py(px(10.))
                            .gap(px(10.))
                            .on_scroll(cx.listener(|this, _ev, _, _cx| {
                                this.usage
                                    .curve_viewport
                                    .note_outer_detail_scroll(Instant::now());
                            }))
                            .child(tri_curves_section)
                            .child(detail_tabs)
                            .child(tab_body),
                    ),
            )
            .into_any_element()
    }

    fn render_selected_session_header(
        &self,
        snap: &SelectedSessionSnapshot,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let is_decode = self.usage.speed_mode.eq_ignore_ascii_case("decode");
        let title_text = format_native_session_heading(
            &snap.project_label,
            &snap.workspace,
            &snap.title,
            &snap.short_code,
            &snap.session_id,
        );
        let lifecycle_label = lifecycle_state_label(&snap.lifecycle_state, snap.source_present);
        let (lifecycle_bg, lifecycle_fg) =
            lifecycle_pill_colors(&snap.lifecycle_state, snap.source_present, palette);
        let multi_acct_count =
            distinct_account_count(&snap.account_id, &snap.account_ids, &snap.account_segments);
        let is_pinned = snap.annotation.pinned;
        let is_excluded = snap.annotation.exclude_from_totals;
        let is_copied = self.usage.copied_session_id.as_deref() == Some(snap.session_id.as_str());
        let copy_label = if is_copied { "已复制" } else { "复制" };
        let sid_for_copy = snap.session_id.clone();
        let short_code_text = session_short_code(&snap.short_code, &snap.session_id);
        let selected_tps = if is_decode {
            snap.tps_decode
        } else {
            snap.tps_e2e
        };
        let tps_title = "吞吐速率";
        let cost_text = format_cost_inline(snap.cost_usd_est, self.usage.ledger.usd_cny_rate);
        let hit_rate_text = fmt_opt_pct(Some(snap.cache_hit_rate));
        let current_norm = normalize_account_id(&snap.account_id);
        let current_unattributed = current_norm == "unattributed";
        let current_display = fmt_account_display(&snap.account_id, &self.usage.ledger.accounts);
        let controls_disabled =
            self.usage.is_busy() || self.state.startup_error || snap.session_id.trim().is_empty();
        let parent_id = snap
            .parent_session_id
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(ToOwned::to_owned);
        let rate =
            if self.usage.ledger.usd_cny_rate.is_finite() && self.usage.ledger.usd_cny_rate > 0.0 {
                self.usage.ledger.usd_cny_rate
            } else {
                7.20
            };
        let rollup_cny = if snap.rollup_cost_usd_est.is_finite() && snap.rollup_cost_usd_est >= 0.0
        {
            snap.rollup_cost_usd_est * rate
        } else {
            0.0
        };

        v_flex()
            .w_full()
            .flex_shrink_0()
            .px(px(14.))
            .pt(px(9.))
            .pb(px(8.))
            .gap(px(7.))
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(title_text),
                            )
                            .child(render_borderless_pill(
                                lifecycle_label,
                                lifecycle_bg,
                                lifecycle_fg,
                            ))
                            .when(is_pinned, |row| {
                                row.child(render_borderless_pill(
                                    "置顶",
                                    palette.accent_soft,
                                    palette.accent_text,
                                ))
                            })
                            .when(is_excluded, |row| {
                                row.child(render_borderless_pill(
                                    "不计入总账",
                                    palette.elevated,
                                    palette.text_muted,
                                ))
                            }),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_shrink_0()
                            .when(self.usage.session_loading, |row| {
                                row.child(render_borderless_pill(
                                    "同步中…",
                                    palette.info_bg,
                                    palette.info_fg,
                                ))
                            })
                            .when_some(parent_id, |row, pid| {
                                let short_pid = short_session_id(&pid);
                                row.child(
                                    Button::new(SharedString::from(format!(
                                        "usage-parent-jump-{pid}"
                                    )))
                                    .accessibility_id("usage.sessions.parent_jump")
                                    .accessibility_label(format!("返回父会话 {short_pid}"))
                                    .label("↖ 父会话")
                                    .secondary()
                                    .xsmall()
                                    .compact()
                                    .h(px(23.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(palette.border_default)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_usage_session(pid.clone(), None, cx);
                                    })),
                                )
                            })
                            .child(
                                Button::new("btn-usage-copy-uuid")
                                    .accessibility_id("usage.sessions.copy_uuid")
                                    .accessibility_label(format!(
                                        "复制完整会话 UUID（短编码 {short_code_text}）"
                                    ))
                                    .label(copy_label)
                                    .secondary()
                                    .xsmall()
                                    .compact()
                                    .h(px(23.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(if is_copied {
                                        palette.success_border
                                    } else {
                                        palette.border_default
                                    })
                                    .bg(if is_copied {
                                        palette.success_bg
                                    } else {
                                        palette.surface_subtle
                                    })
                                    .text_color(if is_copied {
                                        palette.success_fg
                                    } else {
                                        palette.text_secondary
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            sid_for_copy.clone(),
                                        ));
                                        this.usage.copied_session_id = Some(sid_for_copy.clone());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Self::build_button(
                                    "btn-usage-open-adjust-attribution",
                                    "调整归属",
                                    PanelBtnStyle::Secondary,
                                    !controls_disabled,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, window, cx| {
                                        if let Some(current_snap) =
                                            this.resolve_selected_session_snapshot()
                                        {
                                            this.open_adjust_attribution_modal(
                                                &current_snap,
                                                window,
                                                cx,
                                            );
                                        }
                                    }),
                                )
                                .accessibility_id("usage.sessions.adjust_attribution")
                                .h(px(23.))
                                .px(px(8.)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(palette.hairline)
                    .items_stretch()
                    .child(Self::render_session_metric_tile(
                        "总计 Token",
                        fmt_tokens_compact(snap.total_tokens),
                        Some("exact"),
                        false,
                        &mono,
                        palette,
                    ))
                    .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
                    .child(Self::render_session_metric_tile(
                        "估算成本",
                        cost_text,
                        Some("estimated"),
                        true,
                        &mono,
                        palette,
                    ))
                    .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
                    .child(Self::render_session_metric_tile(
                        "平均首字",
                        fmt_opt_ms_sec(snap.avg_ttft_ms),
                        Some("exact"),
                        true,
                        &mono,
                        palette,
                    ))
                    .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
                    .child(Self::render_session_metric_tile(
                        tps_title,
                        fmt_opt_tps(selected_tps),
                        Some("exact"),
                        true,
                        &mono,
                        palette,
                    ))
                    .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
                    .child(Self::render_session_metric_tile(
                        "缓存命中（Token加权）",
                        hit_rate_text,
                        None,
                        true,
                        &mono,
                        palette,
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .pt(px(5.))
                    .border_t_1()
                    .border_color(palette.hairline)
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(if snap.subagent_count > 0 {
                        let rollup_aria = format!(
                            "本任务总计（主对话 + {} 个子 Agent）：{} tok · ¥{:.2}（纯汇总展示，总账不重复计）",
                            snap.subagent_count,
                            fmt_tokens_compact(snap.rollup_total_tokens),
                            rollup_cny
                        );
                        let rollup_visible = format!(
                            "本任务总计（主对话 + {} 个子 Agent）：{} · ¥{:.2}（纯汇总不重计）",
                            snap.subagent_count,
                            fmt_tokens_compact(snap.rollup_total_tokens),
                            rollup_cny
                        );
                        div()
                            .id("usage-session-rollup-bar")
                            .role(Role::Region)
                            .aria_label(rollup_aria)
                            .accessibility_id("usage.sessions.rollup_summary")
                            .test_support()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_secondary)
                            .child(rollup_visible)
                            .into_any_element()
                    } else {
                        let model_text = if snap.model_display.trim().is_empty() {
                            "—".to_string()
                        } else {
                            snap.model_display.trim().to_string()
                        };
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(format!("模型：{model_text} · {} 回合", snap.turns_count))
                            .into_any_element()
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child(if multi_acct_count > 1 {
                                        "主归属"
                                    } else {
                                        "归属"
                                    }),
                            )
                            .child(render_borderless_pill(
                                current_display,
                                if current_unattributed {
                                    palette.warning_bg
                                } else {
                                    palette.accent_soft
                                },
                                if current_unattributed {
                                    palette.warning_fg
                                } else {
                                    palette.accent_text
                                },
                            ))
                            .when(multi_acct_count > 1, |row| {
                                row.child(render_borderless_pill(
                                    format!("多账号 ({multi_acct_count})"),
                                    palette.info_bg,
                                    palette.info_fg,
                                ))
                            }),
                    ),
            )
            .when(
                snap.distinct_model_count > 1 || !snap.models_used.is_empty(),
                |col| {
                    let count = snap.distinct_model_count.max(snap.models_used.len());
                    let badge_label = if snap.is_orchestrator {
                        "双模协同".to_string()
                    } else if count > 1 {
                        format!("多模型 ({count})")
                    } else {
                        "模型".to_string()
                    };
                    let extra_count = snap.models_used.len().saturating_sub(3);
                    let role_hint = snap.orchestrator_roles.as_ref().map(|r| {
                        format!(
                            "规划 {} · 执行 {}",
                            if r.planner_model_display.trim().is_empty() {
                                r.planner_model_id.trim()
                            } else {
                                r.planner_model_display.trim()
                            },
                            if r.executor_model_display.trim().is_empty() {
                                r.executor_model_id.trim()
                            } else {
                                r.executor_model_display.trim()
                            }
                        )
                    });
                    col.child(
                        h_flex()
                            .id("usage-session-models-chips")
                            .accessibility_id("usage.sessions.models_chips")
                            .role(Role::Group)
                            .aria_label(format!("本会话模型构成（共 {count} 个模型）"))
                            .test_support()
                            .w_full()
                            .items_center()
                            .gap(px(4.))
                            .flex_wrap()
                            .child(render_borderless_pill(
                                badge_label,
                                palette.info_bg,
                                palette.info_fg,
                            ))
                            .children(snap.models_used.iter().take(3).map(|m| {
                                let name = if m.model_display.trim().is_empty() {
                                    m.model_id.trim()
                                } else {
                                    m.model_display.trim()
                                };
                                let effort_suffix = m
                                    .efforts
                                    .first()
                                    .map(|e| e.trim())
                                    .filter(|e| !e.is_empty())
                                    .map(|e| format!(" ({e})"))
                                    .unwrap_or_default();
                                render_borderless_pill(
                                    format!("{name}{effort_suffix} {:.0}%", m.share_pct),
                                    palette.surface_subtle,
                                    palette.text_secondary,
                                )
                            }))
                            .when(extra_count > 0, |r| {
                                r.child(render_borderless_pill(
                                    format!("+{extra_count}"),
                                    palette.surface_subtle,
                                    palette.text_muted,
                                ))
                            })
                            .when_some(role_hint, |r, hint| {
                                r.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(palette.text_muted)
                                        .child(hint),
                                )
                            }),
                    )
                },
            )
            .into_any_element()
    }

    fn render_session_metric_tile(
        label: &'static str,
        value: String,
        precision: Option<&'static str>,
        pad_left: bool,
        mono: &SharedString,
        palette: PanelPalette,
    ) -> impl IntoElement + use<> {
        v_flex()
            .flex_1()
            .min_w_0()
            .when(pad_left, |d| d.pl(px(10.)))
            .pr(px(8.))
            .py(px(1.))
            .gap(px(2.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(4.))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.))
                            .text_color(palette.text_secondary)
                            .child(label),
                    )
                    .when_some(precision, |row, p| {
                        row.child(render_precision_pill(p, palette))
                    }),
            )
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family(mono.clone())
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(palette.text_primary)
                    .child(value),
            )
    }

    fn render_session_timeline_section(
        &self,
        snap: &SelectedSessionSnapshot,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let active_filter = if self.usage.timeline_event_filter.trim().is_empty() {
            "all"
        } else {
            self.usage.timeline_event_filter.trim()
        };
        let controls_disabled = self.usage.action_busy
            || self.usage.session_loading
            || snap.session_id.trim().is_empty();

        let filtered_events: Vec<&LifecycleEvent> = snap
            .lifecycle_events
            .iter()
            .filter(|ev| timeline_event_matches_filter(ev, active_filter))
            .collect();

        let aria_summary = format!(
            "对话生命周期与账号阶段时间轴：共 {} 个账号阶段，{} 条匹配事件（总计 {} 条）",
            snap.account_segments.len(),
            filtered_events.len(),
            snap.lifecycle_events.len()
        );

        let filter_pills = h_flex().items_center().gap(px(4.)).flex_wrap().children(
            [
                ("all", "全部"),
                ("account_switched", "切号"),
                ("compacted", "压缩"),
                ("model_switched", "切模型"),
                ("lifecycle", "生命周期"),
            ]
            .into_iter()
            .map(|(key, label)| {
                let is_sel = active_filter.eq_ignore_ascii_case(key);
                Button::new(SharedString::from(format!("usage-timeline-filter-{key}")))
                    .accessibility_id(format!("usage.sessions.timeline.filter.{key}"))
                    .accessibility_label(format!("按{label}筛选生命周期事件"))
                    .label(label)
                    .secondary()
                    .xsmall()
                    .compact()
                    .selected(is_sel)
                    .toggled(is_sel)
                    .h(px(22.))
                    .px(px(8.))
                    .rounded(px(999.))
                    .border_1()
                    .border_color(if is_sel {
                        palette.accent
                    } else {
                        palette.hairline
                    })
                    .bg(if is_sel {
                        palette.accent_soft
                    } else {
                        palette.surface_subtle
                    })
                    .text_color(if is_sel {
                        palette.accent_text
                    } else {
                        palette.text_secondary
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.usage.timeline_event_filter = key.to_string();
                        this.queue_ui_preferences_save(cx);
                        cx.notify();
                    }))
            }),
        );

        let segments_body: Option<AnyElement> = (!snap.account_segments.is_empty()).then(|| {
            let mut seg_rows = Vec::with_capacity(snap.account_segments.len());
            for seg in &snap.account_segments {
                let display_label = if !seg.account_label.trim().is_empty() {
                    seg.account_label.trim().to_string()
                } else {
                    fmt_account_display(&seg.account_id, &self.usage.ledger.accounts)
                };
                let fp_badge = seg
                    .fp_short
                    .as_deref()
                    .map(fingerprint_short_display)
                    .filter(|s| s != "未绑定");
                let cost_val = if seg.cost_usd_est.is_finite() && seg.cost_usd_est >= 0.0 {
                    seg.cost_usd_est
                } else {
                    0.0
                };
                let sid_for_adjust = snap.session_id.clone();
                let seg_index = seg.segment_index as usize;
                let start_idx = seg.start_step_idx;
                let end_idx = seg.end_step_idx;
                let cur_acct_id = seg.account_id.clone();

                seg_rows.push(
                    v_flex()
                        .id(SharedString::from(format!(
                            "usage-session-segment-{}",
                            seg.segment_index
                        )))
                        .w_full()
                        .px(px(12.))
                        .py(px(7.))
                        .gap(px(5.))
                        .border_b_1()
                        .border_color(palette.hairline)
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
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.text_primary)
                                                .child(format!(
                                                    "阶段 #{} · 轨迹 #{}–#{} · {}",
                                                    seg.segment_index + 1,
                                                    seg.start_step_idx,
                                                    seg.end_step_idx,
                                                    display_label
                                                )),
                                        )
                                        .when_some(fp_badge, |r, fp| {
                                            r.child(
                                                div()
                                                    .px(px(5.))
                                                    .py(px(1.))
                                                    .rounded(px(4.))
                                                    .bg(palette.surface_subtle)
                                                    .font_family(mono.clone())
                                                    .text_size(px(10.5))
                                                    .text_color(palette.text_muted)
                                                    .child(fp),
                                            )
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .font_family(mono.clone())
                                                .text_size(px(11.))
                                                .text_color(palette.text_secondary)
                                                .child(format!(
                                                    "{} 次模型调用 · {} · ${:.2}",
                                                    seg.steps_count,
                                                    fmt_tokens_compact(seg.total_tokens),
                                                    cost_val
                                                )),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "btn-usage-seg-{seg_index}-adjust"
                                            )))
                                            .accessibility_id(SharedString::from(format!(
                                                "usage.sessions.segment.{seg_index}.adjust"
                                            )))
                                            .accessibility_label(format!(
                                                "调整阶段 #{}（轨迹 #{}–#{}）账号归属",
                                                seg_index + 1,
                                                start_idx,
                                                end_idx
                                            ))
                                            .label("调整此阶段归属…")
                                            .secondary()
                                            .xsmall()
                                            .compact()
                                            .disabled(controls_disabled)
                                            .h(px(22.))
                                            .px(px(8.))
                                            .rounded(px(5.))
                                            .border_1()
                                            .border_color(palette.border_default)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_adjust_attribution_modal_for_segment(
                                                    sid_for_adjust.clone(),
                                                    seg_index,
                                                    start_idx,
                                                    end_idx,
                                                    &cur_acct_id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                        ),
                                ),
                        ),
                );
            }
            v_flex()
                .w_full()
                .child(
                    h_flex()
                        .w_full()
                        .px(px(12.))
                        .py(px(5.))
                        .bg(palette.surface_subtle)
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_muted)
                                .child("账号阶段拆分（点击「调整此阶段归属…」打开确认弹窗，防误触直改账本）"),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child("轨迹编号含非模型事件，计量以模型调用次数为准"),
                        ),
                )
                .children(seg_rows)
                .into_any_element()
        });

        let events_body: AnyElement = if filtered_events.is_empty() {
            div()
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child(if snap.lifecycle_events.is_empty() {
                    "该对话暂无生命周期变更事件"
                } else {
                    "当前筛选条件下暂无生命周期事件"
                })
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .children(filtered_events.into_iter().enumerate().map(|(idx, ev)| {
                    let ev_label = lifecycle_event_label(&ev.event_type);
                    let (ev_bg, ev_fg) = lifecycle_event_pill_colors(&ev.event_type, palette);
                    let step_badge = ev
                        .step_idx
                        .filter(|s| *s >= 0)
                        .map(|s| format!("第 {s} 步"));
                    let detail_text = (!ev.detail.trim().is_empty()).then(|| ev.detail.clone());
                    let tokens_text = ev.tokens.map(fmt_tokens_compact);
                    let ev_id = if !ev.event_key.trim().is_empty() {
                        format!("usage-lifecycle-ev-{}-{idx}", ev.event_key.trim())
                    } else {
                        format!("usage-lifecycle-ev-{}-{idx}", ev.event_type.trim())
                    };
                    h_flex()
                        .id(SharedString::from(ev_id))
                        .w_full()
                        .px(px(12.))
                        .py(px(7.))
                        .gap(px(8.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_start()
                        .child(render_borderless_pill(ev_label, ev_bg, ev_fg))
                        .when_some(step_badge, |r, badge| {
                            r.child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child(badge),
                            )
                        })
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(palette.text_primary)
                                        .child(if ev.summary.trim().is_empty() {
                                            ev_label.to_string()
                                        } else {
                                            ev.summary.clone()
                                        }),
                                )
                                .when_some(detail_text, |col, detail| {
                                    col.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(palette.text_muted)
                                            .child(detail),
                                    )
                                }),
                        )
                        .when_some(tokens_text, |r, tok| {
                            r.child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_secondary)
                                    .child(tok),
                            )
                        })
                }))
                .into_any_element()
        };

        v_flex()
            .id("usage-session-timeline")
            .role(Role::Region)
            .aria_label(aria_summary)
            .accessibility_id("usage.sessions.timeline")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .rounded(px(8.))
            .bg(palette.window_bg)
            .border_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(palette.hairline)
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("对话生命周期与账号阶段时间轴"),
                    )
                    .child(filter_pills),
            )
            .when_some(segments_body, |col, segs| col.child(segs))
            .child(events_body)
            .into_any_element()
    }

    fn render_session_annotation_section(
        &self,
        snap: &SelectedSessionSnapshot,
        palette: PanelPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let mono = cx.theme().mono_font_family.clone();
        let tags = self.usage.annotation_tags.clone();
        let pinned = self.usage.annotation_pinned;
        let exclude = self.usage.annotation_exclude_from_totals;
        let saving = self.usage.annotation_saving || self.usage.action_busy;
        let note_len = self
            .usage_inputs
            .annotation_note_input
            .read(cx)
            .value()
            .chars()
            .count();
        let sid_for_save = snap.session_id.clone();

        v_flex()
            .id("usage-session-annotation")
            .role(Role::Region)
            .aria_label("对话标记与备注编辑区")
            .accessibility_id("usage.sessions.annotation")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(palette.window_bg)
            .border_1()
            .border_color(palette.hairline)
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
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("对话标记"),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child(format!("{}/16 标签", tags.len())),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_wrap()
                            .child(
                                Button::new("btn-usage-ann-pinned")
                                    .accessibility_id("usage.sessions.annotation.pinned")
                                    .accessibility_label(if pinned {
                                        "取消置顶对话"
                                    } else {
                                        "置顶对话"
                                    })
                                    .label("置顶对话")
                                    .secondary()
                                    .xsmall()
                                    .compact()
                                    .selected(pinned)
                                    .toggled(pinned)
                                    .disabled(saving)
                                    .h(px(24.))
                                    .px(px(9.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(if pinned {
                                        palette.accent
                                    } else {
                                        palette.border_default
                                    })
                                    .bg(if pinned {
                                        palette.accent_soft
                                    } else {
                                        palette.surface_subtle
                                    })
                                    .text_color(if pinned {
                                        palette.accent_text
                                    } else {
                                        palette.text_secondary
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.usage.annotation_pinned =
                                            !this.usage.annotation_pinned;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("btn-usage-ann-exclude")
                                    .accessibility_id("usage.sessions.annotation.exclude")
                                    .accessibility_label(if exclude {
                                        "恢复计入总账"
                                    } else {
                                        "标记为不计入总账"
                                    })
                                    .label("不计入总账")
                                    .secondary()
                                    .xsmall()
                                    .compact()
                                    .selected(exclude)
                                    .toggled(exclude)
                                    .disabled(saving)
                                    .h(px(24.))
                                    .px(px(9.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(if exclude {
                                        palette.warning_border
                                    } else {
                                        palette.border_default
                                    })
                                    .bg(if exclude {
                                        palette.warning_bg
                                    } else {
                                        palette.surface_subtle
                                    })
                                    .text_color(if exclude {
                                        palette.warning_fg
                                    } else {
                                        palette.text_secondary
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.usage.annotation_exclude_from_totals =
                                            !this.usage.annotation_exclude_from_totals;
                                        cx.notify();
                                    })),
                            )
                            .when(snap.subagent_count > 0, |row| {
                                let count = snap.subagent_count;
                                let ann_cascade = self.usage.annotation_cascade_subagents;
                                row.child(
                                    Checkbox::new("chk-usage-annotation-cascade-subagents")
                                        .accessibility_id(
                                            "usage.sessions.annotation.cascade_subagents",
                                        )
                                        .label(format!("同时应用到下属 {count} 个子 Agent"))
                                        .checked(ann_cascade)
                                        .disabled(saving)
                                        .small()
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.usage.annotation_cascade_subagents = *checked;
                                            this.queue_ui_preferences_save(cx);
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new("btn-usage-save-annotation")
                                    .accessibility_id("usage.sessions.annotation.save")
                                    .accessibility_label("保存对话标记与短备注")
                                    .label(if self.usage.annotation_saving {
                                        "保存中…"
                                    } else {
                                        "保存标记"
                                    })
                                    .primary()
                                    .xsmall()
                                    .compact()
                                    .disabled(saving || snap.session_id.trim().is_empty())
                                    .h(px(24.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.save_usage_session_annotation(
                                            sid_for_save.clone(),
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .children(tags.into_iter().enumerate().map(|(idx, tag)| {
                        h_flex()
                            .items_center()
                            .gap(px(3.))
                            .pl(px(8.))
                            .pr(px(3.))
                            .py(px(2.))
                            .rounded(px(999.))
                            .bg(palette.surface_subtle)
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(palette.text_primary)
                                    .child(tag.clone()),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "btn-usage-ann-tag-remove-{idx}"
                                )))
                                .accessibility_id(format!(
                                    "usage.sessions.annotation.tag_remove.{idx}"
                                ))
                                .accessibility_label(format!("移除标签 {tag}"))
                                .label("×")
                                .ghost()
                                .xsmall()
                                .compact()
                                .disabled(saving)
                                .h(px(18.))
                                .w(px(18.))
                                .rounded(px(999.))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if idx < this.usage.annotation_tags.len() {
                                            this.usage.annotation_tags.remove(idx);
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div().w(px(210.)).child(
                                    Input::new(&self.usage_inputs.annotation_tag_input)
                                        .id("usage-annotation-tag-input")
                                        .w_full()
                                        .h(px(28.))
                                        .cleanable(true)
                                        .aria_label("输入自定义标签")
                                        .accessibility_id("usage.sessions.annotation.tag_input"),
                                ),
                            )
                            .child(
                                Button::new("btn-usage-ann-tag-add")
                                    .accessibility_id("usage.sessions.annotation.tag_add")
                                    .accessibility_label("添加自定义标签")
                                    .label("添加标签")
                                    .secondary()
                                    .xsmall()
                                    .compact()
                                    .disabled(saving)
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(palette.border_strong)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let raw = this
                                            .usage_inputs
                                            .annotation_tag_input
                                            .read(cx)
                                            .value()
                                            .to_string();
                                        match try_add_annotation_tag(
                                            &mut this.usage.annotation_tags,
                                            &raw,
                                        ) {
                                            Ok(()) => {
                                                this.usage_inputs.annotation_tag_input.update(
                                                    cx,
                                                    |input, cx| {
                                                        input.set_value("", window, cx);
                                                    },
                                                );
                                                cx.notify();
                                            }
                                            Err(msg) => {
                                                this.set_usage_banner(
                                                    SemanticTone::Warning,
                                                    msg,
                                                    cx,
                                                );
                                            }
                                        }
                                    })),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_secondary)
                                    .child("短备注"),
                            )
                            .child(
                                div()
                                    .font_family(mono)
                                    .text_size(px(11.))
                                    .text_color(if note_len > 500 {
                                        palette.warning_fg
                                    } else {
                                        palette.text_muted
                                    })
                                    .child(format!("{note_len}/500")),
                            ),
                    )
                    .child(
                        Input::new(&self.usage_inputs.annotation_note_input)
                            .id("usage-annotation-note-input")
                            .w_full()
                            .h(px(30.))
                            .cleanable(true)
                            .aria_label("会话短备注")
                            .accessibility_id("usage.sessions.annotation.note_input"),
                    ),
            )
            .into_any_element()
    }

    fn render_session_subagents_strip(
        &self,
        subagents: &[UsageSubagentRow],
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();

        v_flex()
            .id("usage-session-subagents")
            .role(Role::Region)
            .aria_label("子代理独立计量列表")
            .accessibility_id("usage.sessions.subagents")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .rounded(px(8.))
            .bg(palette.window_bg)
            .border_1()
            .border_color(palette.border_default)
            .child(
                h_flex()
                    .w_full()
                    .px(px(12.))
                    .py(px(7.))
                    .gap(px(8.))
                    .bg(palette.surface_subtle)
                    .border_b_1()
                    .border_color(palette.border_default)
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(format!("子代理拆分 ({})", subagents.len())),
                            )
                            .child(render_soft_pill(
                                "↳ 独立计量 · 不重复计入父会话",
                                palette.info_bg,
                                palette.info_border,
                                palette.info_fg,
                            )),
                    ),
            )
            .children(subagents.iter().map(|sub| {
                let sub_sid = sub.session_id.trim().to_string();
                let can_inspect = !sub_sid.is_empty();
                let role_text = if sub.role.trim().is_empty() {
                    "子代理".to_string()
                } else {
                    sub.role.trim().to_string()
                };
                let model_text = if sub.model_display.trim().is_empty() {
                    "—".to_string()
                } else {
                    sub.model_display.trim().to_string()
                };
                let tokens_text = fmt_tokens_compact(sub.total_tokens);
                let domain_key = if can_inspect {
                    sub_sid.clone()
                } else {
                    format!("{role_text}-{model_text}-{}-{}", sub.turns_count, sub.total_tokens)
                };
                let sid_for_click = sub_sid.clone();

                h_flex()
                    .id(SharedString::from(format!("usage-subagent-row-{domain_key}")))
                    .w_full()
                    .px(px(12.))
                    .py(px(7.))
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(palette.hairline)
                    .items_center()
                    .child(render_soft_pill(
                        "↳ 子代理",
                        palette.info_bg,
                        palette.info_border,
                        palette.info_fg,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(role_text.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .text_color(palette.text_secondary)
                            .child(model_text.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(format!("{} 回合", sub.turns_count)),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(tokens_text.clone()),
                    )
                    .child(
                        Button::new(SharedString::from(format!("usage-subagent-btn-{domain_key}")))
                            .accessibility_id(format!("usage.sessions.subagent.{domain_key}"))
                            .accessibility_label(format!(
                                "查看子代理 {role_text}（模型 {model_text}，{} 回合，{tokens_text} Token）",
                                sub.turns_count
                            ))
                            .label(if can_inspect { "钻取 →" } else { "无会话ID" })
                            .secondary()
                            .xsmall()
                            .compact()
                            .disabled(!can_inspect)
                            .h(px(22.))
                            .px(px(8.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(if can_inspect {
                                palette.border_strong
                            } else {
                                palette.border_default
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !sid_for_click.is_empty() {
                                    this.select_usage_session(sid_for_click.clone(), None, cx);
                                }
                            })),
                    )
            }))
            .into_any_element()
    }

    fn render_session_turns_drilldown(
        &self,
        snap: &SelectedSessionSnapshot,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if snap.turns.is_empty() {
            let msg = if self.usage.session_loading {
                "正在读取会话回合与单步耗时明细…"
            } else {
                "该会话暂无已记录的完成回合与单步明细"
            };
            return v_flex()
                .id("usage-turns-empty")
                .role(Role::Status)
                .aria_label(msg)
                .test_support()
                .w_full()
                .py(px(28.))
                .px(px(16.))
                .rounded(px(8.))
                .bg(palette.window_bg)
                .border_1()
                .border_color(palette.border_default)
                .items_center()
                .justify_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child(msg),
                )
                .into_any_element();
        }

        let all_turn_nums: Vec<u32> = snap.turns.iter().map(|t| t.turn_number).collect();
        let all_expanded = all_turn_nums
            .iter()
            .all(|n| self.usage.expanded_turns.contains(n));
        let any_expanded = !self.usage.expanded_turns.is_empty();
        let turn_nums_for_expand = all_turn_nums;

        let mut turn_cards = Vec::with_capacity(snap.turns.len());
        let show_all_step_accounts =
            distinct_account_count(&snap.account_id, &snap.account_ids, &snap.account_segments) > 1;
        for turn in &snap.turns {
            turn_cards.push(
                self.render_turn_card(&snap.session_id, turn, show_all_step_accounts, palette, cx)
                    .into_any_element(),
            );
        }

        v_flex()
            .id("usage-turns-list")
            .w_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(format!("回合与单步明细 ({})", snap.turns.len())),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child("缺失指标固定显示为 —，绝不以 0 冒充未知"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                Button::new("usage-expand-all-turns")
                                    .accessibility_id("usage.sessions.expand_all_turns")
                                    .accessibility_label("展开全部回合明细")
                                    .label("全部展开")
                                    .secondary()
                                    .xsmall()
                                    .compact()
                                    .disabled(all_expanded)
                                    .h(px(22.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(palette.border_default)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        for n in &turn_nums_for_expand {
                                            this.usage.expanded_turns.insert(*n);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("usage-collapse-all-turns")
                                    .accessibility_id("usage.sessions.collapse_all_turns")
                                    .accessibility_label("收起全部回合明细")
                                    .label("全部收起")
                                    .secondary()
                                    .xsmall()
                                    .compact()
                                    .disabled(!any_expanded)
                                    .h(px(22.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(palette.border_default)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.usage.expanded_turns.clear();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .children(turn_cards)
            .into_any_element()
    }

    fn render_turn_card(
        &self,
        session_id: &str,
        turn: &UsageTurnRow,
        show_all_step_accounts: bool,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono = cx.theme().mono_font_family.clone();
        let turn_num = turn.turn_number;
        let is_expanded = self.usage.expanded_turns.contains(&turn_num);
        let is_highlighted = self.usage.highlighted_turn == Some(turn_num);
        let domain_key = format!("{session_id}-t{turn_num}");

        let prompt_summary = if turn.prompt_title.trim().is_empty() {
            format!("第 {turn_num} 回合调用")
        } else {
            turn.prompt_title.trim().to_string()
        };
        let toggle_prefix = if is_expanded { "▾" } else { "▸" };
        let toggle_label = format!("{toggle_prefix} 回合 #{turn_num}");
        let turn_tokens_str = fmt_opt_tokens(aggregate_turn_tokens(&turn.steps));
        let steps_len = turn.steps.len();

        let toggle_a11y = format!(
            "{}回合 #{}：{}，共 {} 步，Token {}",
            if is_expanded { "收起" } else { "展开" },
            turn_num,
            prompt_summary,
            steps_len,
            turn_tokens_str
        );

        v_flex()
            .id(SharedString::from(format!("usage-turn-card-{domain_key}")))
            .role(Role::Group)
            .aria_label(format!("回合 #{turn_num}：{prompt_summary}"))
            .accessibility_id(format!("usage.sessions.turn.{turn_num}"))
            .test_support()
            .w_full()
            .rounded(px(8.))
            .bg(if is_highlighted {
                palette.accent_soft
            } else {
                palette.window_bg
            })
            .border_1()
            .border_color(if is_highlighted {
                palette.accent
            } else {
                palette.border_default
            })
            .child(
                h_flex()
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .gap(px(8.))
                    .items_center()
                    .when(is_expanded, |hdr| {
                        hdr.border_b_1().border_color(if is_highlighted {
                            palette.accent
                        } else {
                            palette.hairline
                        })
                    })
                    .child(
                        Button::new(SharedString::from(format!(
                            "usage-turn-toggle-{domain_key}"
                        )))
                        .accessibility_id(format!("usage.sessions.turn.toggle.{turn_num}"))
                        .accessibility_label(toggle_a11y)
                        .label(toggle_label)
                        .aria_expanded(is_expanded)
                        .toggled(is_expanded)
                        .selected(is_highlighted)
                        .secondary()
                        .small()
                        .compact()
                        .h(px(25.))
                        .px(px(9.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if is_highlighted {
                            palette.accent
                        } else {
                            palette.border_strong
                        })
                        .bg(if is_highlighted {
                            palette.accent_soft
                        } else {
                            palette.surface_subtle
                        })
                        .text_color(if is_highlighted {
                            palette.accent_text
                        } else {
                            palette.text_primary
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.usage.expanded_turns.contains(&turn_num) {
                                this.usage.expanded_turns.remove(&turn_num);
                            } else {
                                this.usage.expanded_turns.insert(turn_num);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(prompt_summary),
                    )
                    .when(is_highlighted, |hdr| {
                        hdr.child(render_soft_pill(
                            "当前定位膨胀源",
                            palette.accent_soft,
                            palette.accent,
                            palette.accent_text,
                        ))
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(mono)
                            .text_size(px(11.))
                            .text_color(palette.text_secondary)
                            .child(format!("{steps_len} 步 · {turn_tokens_str}")),
                    ),
            )
            .when(is_expanded, |card| {
                card.child(self.render_turn_steps_table(
                    session_id,
                    turn,
                    show_all_step_accounts,
                    palette,
                    cx,
                ))
            })
    }

    fn render_turn_steps_table(
        &self,
        session_id: &str,
        turn: &UsageTurnRow,
        show_all_step_accounts: bool,
        palette: PanelPalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono = cx.theme().mono_font_family.clone();
        let speed_mode = self.usage.speed_mode.as_str();
        let is_decode = speed_mode.eq_ignore_ascii_case("decode");
        let turn_num = turn.turn_number;
        let table_key = format!("{session_id}-t{turn_num}");
        let tps_col_header = if is_decode { "TPS (Dec)" } else { "TPS (E2E)" };

        v_flex()
            .id(SharedString::from(format!("usage-turn-steps-{table_key}")))
            .role(Role::Table)
            .aria_label(format!("回合 #{turn_num} 单步明细表"))
            .accessibility_id(format!("usage.sessions.turn.steps.{turn_num}"))
            .test_support()
            .w_full()
            .bg(palette.window_bg)
            .rounded_b(px(7.))
            .child(
                h_flex()
                    .w_full()
                    .px(px(10.))
                    .py(px(5.))
                    .gap(px(6.))
                    .bg(palette.surface_subtle)
                    .border_b_1()
                    .border_color(palette.hairline)
                    .items_center()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .child(div().flex_1().min_w(px(88.)).child("单步 / 模型"))
                    .child(div().w(px(58.)).flex_shrink_0().child("新增输入"))
                    .child(div().w(px(58.)).flex_shrink_0().child("缓存读取"))
                    .child(div().w(px(82.)).flex_shrink_0().child("输出 / 思考"))
                    .child(div().w(px(56.)).flex_shrink_0().child("TTFT"))
                    .child(div().w(px(68.)).flex_shrink_0().child(tps_col_header))
                    .child(div().w(px(46.)).flex_shrink_0().child("口径")),
            )
            .map(|tbl| {
                if turn.steps.is_empty() {
                    tbl.child(
                        div()
                            .w_full()
                            .px(px(12.))
                            .py(px(10.))
                            .text_size(px(11.5))
                            .text_color(palette.text_muted)
                            .child("该回合无单步计量记录"),
                    )
                } else {
                    let accounts = &self.usage.ledger.accounts;
                    tbl.children(turn.steps.iter().map(|step| {
                        Self::render_single_step_row(
                            session_id,
                            turn_num,
                            step,
                            accounts,
                            show_all_step_accounts,
                            speed_mode,
                            &mono,
                            palette,
                        )
                    }))
                }
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_single_step_row(
        session_id: &str,
        turn_num: u32,
        step: &UsageStepRow,
        accounts: &[UsageAccountSummary],
        show_all_step_accounts: bool,
        speed_mode: &str,
        mono: &SharedString,
        palette: PanelPalette,
    ) -> impl IntoElement + use<> {
        let step_idx = step.step_index;
        let model_label = if !step.model_display.trim().is_empty() {
            step.model_display.trim().to_string()
        } else if !step.model_id.trim().is_empty() {
            step.model_id.trim().to_string()
        } else {
            "—".to_string()
        };

        let fresh_str = fmt_opt_tokens(step.fresh_input);
        let cache_read_str = fmt_opt_tokens(step.cache_read);
        let out_think_str = format!(
            "{} / {}",
            fmt_opt_tokens(step.visible_output),
            fmt_opt_tokens(step.thinking)
        );
        let ttft_str = fmt_opt_ms_sec(step.ttft_ms);
        let tps_str = fmt_opt_tps(step_tps_for_mode(step, speed_mode));

        let has_exact_tokens = step.fresh_input.is_some()
            || step.cache_read.is_some()
            || step.visible_output.is_some()
            || step.thinking.is_some()
            || step.total_tokens.is_some();
        let precision_key = if has_exact_tokens {
            "exact"
        } else {
            "estimated"
        };

        let cache_badge = resolve_cache_badge_text(step);
        let filter_badge = step
            .filter_reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(translate_filter_reason);
        let wasted_badge = step.wasted_tokens_est.filter(|w| *w > 0).map(|w| {
            format!(
                "缓存损耗 +{}（{}）",
                fmt_tokens_compact(w),
                precision_badge_text("estimated")
            )
        });

        let step_fp_badge = step
            .fp_short
            .as_deref()
            .map(fingerprint_short_display)
            .filter(|s| s != "未绑定");
        let show_step_account = show_all_step_accounts
            || !is_unattributed_account(&step.account_id)
            || step_fp_badge.is_some();
        let step_account_badge =
            show_step_account.then(|| fmt_account_display(&step.account_id, accounts));
        let has_diagnostics = step_account_badge.is_some()
            || step_fp_badge.is_some()
            || cache_badge.is_some()
            || filter_badge.is_some()
            || wasted_badge.is_some();

        let row_key = format!("{session_id}-t{turn_num}-s{step_idx}");
        let row_a11y = format!(
            "单步 #{}，模型 {}，新增输入 {}，缓存读取 {}，输出与思考 {}，首字延迟 {}，吞吐 {}",
            step_idx, model_label, fresh_str, cache_read_str, out_think_str, ttft_str, tps_str
        );

        v_flex()
            .id(SharedString::from(format!("usage-step-row-{row_key}")))
            .role(Role::Row)
            .aria_label(row_a11y)
            .accessibility_id(format!("usage.sessions.step.t{turn_num}.s{step_idx}"))
            .test_support()
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .gap(px(4.))
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(88.))
                            .gap(px(5.))
                            .items_center()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.accent_text)
                                    .child(format!("#{step_idx}")),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(11.5))
                                    .text_color(palette.text_primary)
                                    .child(model_label),
                            ),
                    )
                    .child(
                        div()
                            .w(px(58.))
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_primary)
                            .child(fresh_str),
                    )
                    .child(
                        div()
                            .w(px(58.))
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_secondary)
                            .child(cache_read_str),
                    )
                    .child(
                        div()
                            .w(px(82.))
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_primary)
                            .child(out_think_str),
                    )
                    .child(
                        div()
                            .w(px(56.))
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_secondary)
                            .child(ttft_str),
                    )
                    .child(
                        div()
                            .w(px(68.))
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_primary)
                            .child(tps_str),
                    )
                    .child(
                        div()
                            .w(px(46.))
                            .flex_shrink_0()
                            .child(render_precision_pill(precision_key, palette)),
                    ),
            )
            .when(has_diagnostics, |row| {
                row.child(
                    h_flex()
                        .w_full()
                        .pl(px(18.))
                        .gap(px(5.))
                        .items_center()
                        .flex_wrap()
                        .when_some(step_account_badge, |strip, acct| {
                            strip.child(render_borderless_pill(
                                acct,
                                palette.surface_subtle,
                                palette.text_secondary,
                            ))
                        })
                        .when_some(step_fp_badge, |strip, fp| {
                            strip.child(
                                div()
                                    .px(px(5.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(palette.surface_subtle)
                                    .font_family(mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(palette.text_muted)
                                    .child(format!("指纹 {fp}")),
                            )
                        })
                        .when_some(cache_badge, |strip, text| {
                            strip.child(render_soft_pill(
                                format!("缓存：{text}"),
                                palette.warning_bg,
                                palette.warning_border,
                                palette.warning_fg,
                            ))
                        })
                        .when_some(filter_badge, |strip, text| {
                            strip.child(render_soft_pill(
                                format!("速率过滤：{text}"),
                                palette.surface_subtle,
                                palette.border_strong,
                                palette.text_secondary,
                            ))
                        })
                        .when_some(wasted_badge, |strip, text| {
                            strip.child(render_soft_pill(
                                text,
                                palette.danger_bg,
                                palette.danger_border,
                                palette.danger_fg,
                            ))
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_accounts() -> Vec<UsageAccountSummary> {
        vec![UsageAccountSummary {
            id: "pro-solo".to_string(),
            label: "Pro 独享".to_string(),
            tier: "pro".to_string(),
            is_family_pool: false,
            share_budget_pct: 100.0,
            attributed_tokens_total: 12_000,
            attributed_cost_usd_est: 0.42,
            ..Default::default()
        }]
    }

    #[test]
    fn unattributed_and_hierarchy_badges_follow_frozen_contract() {
        let accounts = sample_accounts();
        assert!(is_unattributed_account(""));
        assert!(is_unattributed_account("unattributed"));
        assert!(is_unattributed_account("UNATTRIBUTED"));
        assert_eq!(fmt_account_display("unattributed", &accounts), "未归属");
        assert_eq!(fmt_account_display("", &accounts), "未归属");
        assert_eq!(fmt_account_display("pro-solo", &accounts), "Pro 独享");

        let parent_meta = session_hierarchy_meta(None, 3, true);
        assert!(!parent_meta.is_subagent);
        assert_eq!(parent_meta.primary_pill, "主会话");
        assert_eq!(parent_meta.subagents_pill.as_deref(), Some("含 3 个子代理"));
        assert_eq!(parent_meta.fork_deduped_pill, Some("分叉已去重"));

        let child_meta = session_hierarchy_meta(Some("parent-uuid-1"), 0, false);
        assert!(child_meta.is_subagent);
        assert_eq!(child_meta.primary_pill, "↳ 子代理");
        assert!(child_meta.subagents_pill.is_none());
        assert!(child_meta.fork_deduped_pill.is_none());
    }

    #[test]
    fn session_search_filters_case_insensitively_across_fields_and_account_labels() {
        let accounts = sample_accounts();
        let sessions = vec![
            UsageSessionSummary {
                session_id: "sess-alpha-001".into(),
                title: "重构热点网关校验".into(),
                workspace: "C:/Tools/antigravity-launcher".into(),
                account_id: "pro-solo".into(),
                model_display: "Claude Opus 4.6".into(),
                ..Default::default()
            },
            UsageSessionSummary {
                session_id: "sess-sub-002".into(),
                title: "读取 SQLite 样本".into(),
                workspace: "C:/Tools/other".into(),
                account_id: "unattributed".into(),
                model_display: "Gemini 2.5 Pro".into(),
                parent_session_id: Some("sess-alpha-001".into()),
                ..Default::default()
            },
        ];

        assert_eq!(filter_usage_sessions(&sessions, "  ", &accounts).len(), 2);
        assert_eq!(
            filter_usage_sessions(&sessions, "opus", &accounts)[0].session_id,
            "sess-alpha-001"
        );
        assert_eq!(
            filter_usage_sessions(&sessions, "独享", &accounts)[0].session_id,
            "sess-alpha-001"
        );
        assert_eq!(
            filter_usage_sessions(&sessions, "未归属", &accounts)[0].session_id,
            "sess-sub-002"
        );
        assert_eq!(
            filter_usage_sessions(&sessions, "SESS-SUB", &accounts)[0].session_id,
            "sess-sub-002"
        );
    }

    #[test]
    fn missing_step_metrics_display_em_dash_never_zero_and_respect_speed_mode() {
        let step = UsageStepRow {
            step_index: 7,
            model_display: "Gemini 2.5 Pro".into(),
            fresh_input: None,
            cache_read: None,
            visible_output: None,
            thinking: None,
            total_tokens: None,
            ttft_ms: None,
            tps_e2e: Some(48.5),
            tps_decode: None,
            filter_reason: Some("short_thinking_buffer".into()),
            cache_event: Some("ttl_expired".into()),
            ..Default::default()
        };

        assert_eq!(fmt_opt_tokens(step.fresh_input), "—");
        assert_eq!(fmt_opt_tokens(step.cache_read), "—");
        assert_eq!(fmt_opt_ms_sec(step.ttft_ms), "—");
        assert_eq!(fmt_opt_tps(step_tps_for_mode(&step, "e2e")), "48.5 t/s");
        assert_eq!(fmt_opt_tps(step_tps_for_mode(&step, "decode")), "—");
        assert_eq!(aggregate_turn_tokens(std::slice::from_ref(&step)), None);
        assert_eq!(
            translate_filter_reason(step.filter_reason.as_deref().unwrap()),
            "短思考缓冲 (降级 E2E)"
        );
        assert_eq!(resolve_cache_badge_text(&step).as_deref(), Some("TTL 过期"));
    }

    #[test]
    fn hog_chip_text_includes_turn_label_compact_tokens_and_estimated_badge() {
        let hog = UsageContextHog {
            label: "read_file Cargo.lock".into(),
            tokens_est: 18_400,
            turn: 4,
            step_index: 12,
            ..Default::default()
        };
        assert_eq!(
            format_hog_chip_text(&hog),
            "#回合 T4 · read_file Cargo.lock +18.4K（估算）"
        );
    }

    #[test]
    fn v11_filters_pinned_sort_timeline_and_annotation_tag_rules() {
        let accounts = sample_accounts();
        let sessions = vec![
            UsageSessionSummary {
                session_id: "sess-a".into(),
                project_label: "antigravity".into(),
                short_code: "abc12345".into(),
                title: "普通会话".into(),
                lifecycle_state: "active".into(),
                source_present: true,
                account_id: "pro-solo".into(),
                annotation: SessionAnnotation {
                    tags: vec!["重构".into()],
                    pinned: false,
                    exclude_from_totals: false,
                    ..Default::default()
                },
                ..Default::default()
            },
            UsageSessionSummary {
                session_id: "sess-b".into(),
                project_label: "infra".into(),
                short_code: "pin99999".into(),
                title: "置顶会话".into(),
                lifecycle_state: "archived_by_host".into(),
                source_present: true,
                account_id: "pro-solo".into(),
                annotation: SessionAnnotation {
                    tags: vec!["重构".into(), "热点".into()],
                    pinned: true,
                    exclude_from_totals: false,
                    ..Default::default()
                },
                ..Default::default()
            },
            UsageSessionSummary {
                session_id: "sess-c".into(),
                project_label: "legacy".into(),
                short_code: "del00001".into(),
                title: "已删源库".into(),
                lifecycle_state: "deleted_by_host".into(),
                source_present: false,
                account_id: "unattributed".into(),
                annotation: SessionAnnotation {
                    tags: vec!["重构".into()],
                    pinned: true,
                    exclude_from_totals: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        ];

        // Default excludes `exclude_from_totals` and sorts pinned first.
        let default_rows =
            filter_usage_sessions_v11(&sessions, &UsageFilters::default(), &accounts);
        assert_eq!(default_rows.len(), 2);
        assert_eq!(default_rows[0].session_id, "sess-b");
        assert_eq!(default_rows[1].session_id, "sess-a");

        // Including excluded + deleted_by_host filter surfaces sess-c.
        let del_filter = UsageFilters {
            lifecycle_state: "deleted_by_host".into(),
            include_excluded: true,
            ..UsageFilters::default()
        };
        let del_rows = filter_usage_sessions_v11(&sessions, &del_filter, &accounts);
        assert_eq!(del_rows.len(), 1);
        assert_eq!(del_rows[0].session_id, "sess-c");

        // Tag & short_code search matching.
        let tag_filter = UsageFilters {
            tag: "热点".into(),
            search: "pin999".into(),
            ..UsageFilters::default()
        };
        assert_eq!(
            filter_usage_sessions_v11(&sessions, &tag_filter, &accounts)[0].session_id,
            "sess-b"
        );

        // Timeline event filtering.
        let ev_created = LifecycleEvent {
            event_type: "created".into(),
            ..Default::default()
        };
        let ev_switch = LifecycleEvent {
            event_type: "account_switched".into(),
            ..Default::default()
        };
        assert!(timeline_event_matches_filter(&ev_created, "lifecycle"));
        assert!(!timeline_event_matches_filter(&ev_switch, "lifecycle"));
        assert!(timeline_event_matches_filter(
            &ev_switch,
            "account_switched"
        ));

        // Annotation tag limits and case-insensitive dedup.
        let mut tags = Vec::new();
        assert!(try_add_annotation_tag(&mut tags, "  ").is_err());
        assert!(try_add_annotation_tag(&mut tags, "TagA").is_ok());
        assert!(try_add_annotation_tag(&mut tags, "taga").is_err());
        assert!(try_add_annotation_tag(&mut tags, &"x".repeat(33)).is_err());
        for i in 1..16 {
            assert!(try_add_annotation_tag(&mut tags, &format!("t{i}")).is_ok());
        }
        assert!(try_add_annotation_tag(&mut tags, "overflow").is_err());
    }
}
