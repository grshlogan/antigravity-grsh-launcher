//! B11 UI preferences: startup hydration and coalesced, partial backend saves.
use crate::{
    async_runtime::spawn_blocking,
    model::UsageSubView,
    panel::{
        ControlPanelView, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, MIN_WINDOW_HEIGHT,
        MIN_WINDOW_WIDTH,
    },
    state::{Page, ProtocolFilter, SemanticTone},
    theme::set_panel_theme_mode,
    usage_state::SessionDetailTab,
};
use ag_settings::ui_prefs::UiPreferences;
use gpui_kit::{
    Context, Pixels, Size, Subscription, Task, Window, WindowBounds,
    component::{ActiveTheme as _, ThemeMode},
    px, size,
};
use serde_json::{Map, Value, json};
use std::{path::Path, time::Duration};

const DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Default)]
pub(crate) struct UiPrefsSync {
    saved: Option<UiPreferences>,
    timer: Option<Task<()>>,
    in_flight: bool,
    failed: bool,
    pub(crate) remember_last_page: bool,
    last_page: String,
    window_size: (Option<u32>, Option<u32>),
    last_observed_size: Option<Size<Pixels>>,
    resize_subscription: Option<Subscription>,
}

pub fn load_ui_preferences(root: &Path) -> UiPreferences {
    let response = ag_settings::control::execute_action(root, "GetSettings", json!({}));
    response
        .data
        .filter(|_| response.ok)
        .map_or_else(UiPreferences::default, |data| {
            preferences_from_settings(&data)
        })
}

fn preferences_from_settings(data: &Value) -> UiPreferences {
    ["/requested/settings/ui", "/effective/ui", "/ui"]
        .into_iter()
        .filter_map(|pointer| data.pointer(pointer))
        .find_map(|raw| {
            let prefs: UiPreferences = serde_json::from_value(raw.clone()).ok()?;
            prefs.validate().ok()?;
            Some(prefs)
        })
        .unwrap_or_default()
}

pub fn theme_mode(prefs: &UiPreferences) -> ThemeMode {
    if prefs.theme == "light" {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

pub fn window_sizes(
    prefs: &UiPreferences,
    screen: Option<Size<Pixels>>,
) -> (Size<Pixels>, Size<Pixels>) {
    let (w, h) = screen.map_or((7680., 4320.), |s| {
        (f32::from(s.width), f32::from(s.height))
    });
    let w = w.clamp(1., 7680.);
    let h = h.clamp(1., 4320.);
    let min_w = MIN_WINDOW_WIDTH.min(w);
    let min_h = MIN_WINDOW_HEIGHT.min(h);
    let width = prefs
        .window_width
        .map_or(DEFAULT_WINDOW_WIDTH, |value| value as f32);
    let height = prefs
        .window_height
        .map_or(DEFAULT_WINDOW_HEIGHT, |value| value as f32);
    (
        size(px(width.clamp(min_w, w)), px(height.clamp(min_h, h))),
        size(px(min_w), px(min_h)),
    )
}

fn page_id(page: Page, sub_view: UsageSubView) -> &'static str {
    match page {
        Page::Overview => "overview",
        Page::Connections => "connections",
        Page::Activity => "activity",
        Page::Settings => "settings",
        Page::Usage => match sub_view {
            UsageSubView::Overview => "usage_overview",
            UsageSubView::Sessions => "usage_sessions",
            UsageSubView::Accounts => "usage_accounts",
        },
    }
}

fn saved_page(id: &str, usage_enabled: bool) -> (Page, UsageSubView) {
    let overview = UsageSubView::Overview;
    match id {
        "connections" => (Page::Connections, overview),
        "activity" => (Page::Activity, overview),
        "settings" => (Page::Settings, overview),
        "usage" | "usage_overview" if usage_enabled => (Page::Usage, overview),
        "usage_sessions" if usage_enabled => (Page::Usage, UsageSubView::Sessions),
        "usage_accounts" if usage_enabled => (Page::Usage, UsageSubView::Accounts),
        _ => (Page::Overview, overview),
    }
}

fn allowed_text(text: &str, max: usize) -> bool {
    !text.chars().any(char::is_control) && text.chars().count() <= max
}

fn persistable_text(text: &str, max: usize) -> String {
    if allowed_text(text, max) {
        text.to_string()
    } else {
        String::new()
    }
}

fn preference_patch(base: &UiPreferences, next: &UiPreferences) -> Map<String, Value> {
    let before = json!(base);
    let Value::Object(mut after) = json!(next) else {
        unreachable!("UI preferences serialize as an object")
    };
    for key in ["window_width", "window_height"] {
        if before.get(key).is_some() && !after.contains_key(key) {
            after.insert(key.into(), Value::Null);
        }
    }
    after.retain(|key, value| before.get(key) != Some(value));
    after
}

impl ControlPanelView {
    pub fn initialize_ui_preferences(
        &mut self,
        prefs: UiPreferences,
        restore_page: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        set_panel_theme_mode(theme_mode(&prefs), cx);
        self.state.protocol_filter = match prefs.protocol_filter.as_str() {
            "tcp" => ProtocolFilter::Tcp,
            "udp" => ProtocolFilter::Udp,
            _ => ProtocolFilter::All,
        };
        self.settings.lifecycle_expanded = prefs.lifecycle_expanded;
        self.settings.langpack_expanded = prefs.langpack_expanded;
        let usage = &mut self.usage;
        usage.filters.range.clone_from(&prefs.usage_range);
        usage.filters.account_id.clone_from(&prefs.usage_account_id);
        usage.filters.model.clone_from(&prefs.usage_model);
        usage.filters.workspace.clone_from(&prefs.usage_workspace);
        usage
            .filters
            .lifecycle_state
            .clone_from(&prefs.usage_lifecycle_state);
        usage.filters.tag.clone_from(&prefs.usage_tag);
        usage.filters.include_excluded = prefs.usage_include_excluded;
        usage.speed_mode.clone_from(&prefs.usage_speed_mode);
        usage.overview_filters_open = prefs.overview_filters_open;
        usage.overview_expand_context = prefs.overview_expand_context;
        usage.overview_expand_cache = prefs.overview_expand_cache;
        usage.overview_expand_models = prefs.overview_expand_models;
        usage.sessions_filters_open = prefs.sessions_filters_open;
        usage.sessions_range.clone_from(&prefs.sessions_range);
        usage.sessions_detail_tab = match prefs.sessions_detail_tab.as_str() {
            "lifecycle" => SessionDetailTab::Lifecycle,
            "subagents" => SessionDetailTab::Subagents,
            "hogs" => SessionDetailTab::HogsAndAnnotation,
            _ => SessionDetailTab::Turns,
        };
        usage.timeline_event_filter = match prefs.timeline_event_filter.as_str() {
            "account_switched" | "compacted" | "model_switched" | "lifecycle" => {
                prefs.timeline_event_filter.clone()
            }
            _ => "all".into(),
        };
        usage.collapsed_projects = prefs.collapsed_projects.iter().cloned().collect();
        usage.assign_cascade_subagents = prefs.assign_cascade_subagents;
        usage.annotation_cascade_subagents = prefs.annotation_cascade_subagents;
        usage.context_chart_cap_tokens = prefs.context_chart_cap_tokens;
        usage
            .selected_calibration_formula
            .clone_from(&prefs.selected_calibration_formula);
        usage.accounts_expand_snapshots = prefs.accounts_expand_snapshots;
        usage.accounts_expand_capsule = prefs.accounts_expand_capsule;
        usage.accounts_expand_maintenance = prefs.accounts_expand_maintenance;

        let restore = (restore_page && prefs.remember_last_page)
            .then(|| saved_page(&prefs.last_page, self.active_modules().usage));
        self.ui_prefs.window_size = (prefs.window_width, prefs.window_height);
        self.ui_prefs.remember_last_page = prefs.remember_last_page;
        self.ui_prefs.last_page.clone_from(&prefs.last_page);
        self.ui_prefs.last_observed_size = normal_window_size(window);
        self.ui_prefs.saved = Some(prefs);
        self.ui_prefs.resize_subscription =
            Some(cx.observe_window_bounds(window, |panel, window, cx| {
                panel.track_preference_window_resize(window, cx);
            }));
        if let Some((page, sub_view)) = restore {
            self.state.page = page;
            self.usage.sub_view = sub_view;
            if page == Page::Usage {
                self.reload_usage_dashboard(false, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn record_page_preference(&mut self, cx: &mut Context<Self>) {
        if self.ui_prefs.remember_last_page {
            self.ui_prefs.last_page = page_id(self.state.page, self.usage.sub_view).into();
            self.queue_ui_preferences_save(cx);
        }
    }

    pub(crate) fn set_remember_last_page(&mut self, remember: bool, cx: &mut Context<Self>) {
        self.ui_prefs.remember_last_page = remember;
        self.ui_prefs.last_page = if remember {
            page_id(self.state.page, self.usage.sub_view).into()
        } else {
            String::new()
        };
        self.queue_ui_preferences_save(cx);
        cx.notify();
    }

    fn track_preference_window_resize(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(current) = normal_window_size(window) else {
            return;
        };
        if self.ui_prefs.last_observed_size.replace(current) == Some(current) {
            return;
        }
        let screen = window
            .display(cx)
            .map(|display| display.visible_bounds().size);
        let width = saved_dimension(current.width, screen.map(|s| s.width), 640, 7680);
        let height = saved_dimension(current.height, screen.map(|s| s.height), 480, 4320);
        if (width, height) != self.ui_prefs.window_size {
            self.ui_prefs.window_size = (width, height);
            self.queue_ui_preferences_save(cx);
        }
    }

    // Filter option catalogs span the whole index, not just the filtered dashboard.
    // Never infer staleness from a failed ledger read or a stale usage index.
    pub(crate) fn reconcile_usage_preferences(
        &mut self,
        ledger_known: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let u = &mut self.usage;
        let mut query_changed = false;
        let mut changed = false;
        if ledger_known {
            let accounts = &u.ledger.accounts;
            let known = |id: &str| accounts.iter().any(|account| account.id == id);
            if !u.filters.account_id.is_empty()
                && u.filters.account_id != "unattributed"
                && !known(&u.filters.account_id)
            {
                u.filters.account_id.clear();
                query_changed = true;
            }
            let len = u.selected_calibration_formula.len();
            u.selected_calibration_formula.retain(|id, _| known(id));
            changed |= len != u.selected_calibration_formula.len();
            u.session_only_calibration.retain(|id| known(id));
        }
        if !u.dashboard.index_stale {
            for (selected, available) in [
                (&mut u.filters.model, &u.dashboard.available_models),
                (&mut u.filters.workspace, &u.dashboard.available_workspaces),
                (&mut u.filters.tag, &u.dashboard.available_tags),
            ] {
                if !selected.is_empty()
                    && !available
                        .iter()
                        .any(|item| item.eq_ignore_ascii_case(selected))
                {
                    selected.clear();
                    query_changed = true;
                }
            }
        }
        if changed || query_changed {
            self.queue_ui_preferences_save(cx);
        }
        query_changed
    }

    fn preference_snapshot(&self, cx: &mut Context<Self>) -> UiPreferences {
        let u = &self.usage;
        UiPreferences {
            theme: if cx.theme().mode.is_dark() {
                "dark"
            } else {
                "light"
            }
            .into(),
            protocol_filter: match self.state.protocol_filter {
                ProtocolFilter::All => "all",
                ProtocolFilter::Tcp => "tcp",
                ProtocolFilter::Udp => "udp",
            }
            .into(),
            window_width: self.ui_prefs.window_size.0,
            window_height: self.ui_prefs.window_size.1,
            remember_last_page: self.ui_prefs.remember_last_page,
            last_page: self.ui_prefs.last_page.clone(),
            lifecycle_expanded: self.settings.lifecycle_expanded,
            langpack_expanded: self.settings.langpack_expanded,
            usage_range: u.filters.range.clone(),
            usage_account_id: persistable_text(&u.filters.account_id, 64),
            usage_model: persistable_text(&u.filters.model, 128),
            usage_workspace: persistable_text(&u.filters.workspace, 128),
            usage_lifecycle_state: u.filters.lifecycle_state.clone(),
            usage_tag: persistable_text(&u.filters.tag, 64),
            usage_include_excluded: u.filters.include_excluded,
            usage_speed_mode: u.speed_mode.clone(),
            overview_filters_open: u.overview_filters_open,
            overview_expand_context: u.overview_expand_context,
            overview_expand_cache: u.overview_expand_cache,
            overview_expand_models: u.overview_expand_models,
            sessions_filters_open: u.sessions_filters_open,
            sessions_range: u.sessions_range.clone(),
            sessions_detail_tab: match u.sessions_detail_tab {
                SessionDetailTab::Turns => "turns",
                SessionDetailTab::Lifecycle => "lifecycle",
                SessionDetailTab::Subagents => "subagents",
                SessionDetailTab::HogsAndAnnotation => "hogs",
            }
            .into(),
            timeline_event_filter: u.timeline_event_filter.clone(),
            collapsed_projects: u
                .collapsed_projects
                .iter()
                .filter(|id| !id.is_empty() && allowed_text(id, 128))
                .take(256)
                .cloned()
                .collect(),
            assign_cascade_subagents: u.assign_cascade_subagents,
            annotation_cascade_subagents: u.annotation_cascade_subagents,
            context_chart_cap_tokens: u.context_chart_cap_tokens,
            selected_calibration_formula: u
                .selected_calibration_formula
                .iter()
                .filter(|(id, formula)| {
                    !id.is_empty()
                        && allowed_text(id, 64)
                        && matches!(
                            formula.as_str(),
                            "manual_reference" | "solo_window_calibrated"
                        )
                })
                .take(128)
                .map(|(id, formula)| (id.clone(), formula.clone()))
                .collect(),
            accounts_expand_snapshots: u.accounts_expand_snapshots,
            accounts_expand_capsule: u.accounts_expand_capsule,
            accounts_expand_maintenance: u.accounts_expand_maintenance,
        }
    }

    pub(crate) fn change_context_chart_cap(&mut self, tokens: u64, cx: &mut Context<Self>) {
        if (10_000..=10_000_000).contains(&tokens) && self.usage.context_chart_cap_tokens != tokens
        {
            self.usage.context_chart_cap_tokens = tokens;
            self.usage.viewport_curves_cache.borrow_mut().take();
            self.queue_ui_preferences_save(cx);
            cx.notify();
        }
    }

    pub(crate) fn queue_ui_preferences_save(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.ui_prefs.saved.as_ref() else {
            return;
        };
        self.ui_prefs.timer = None;
        if self.ui_prefs.in_flight || *saved == self.preference_snapshot(cx) {
            return;
        }
        self.ui_prefs.failed = false;
        self.ui_prefs.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |panel, cx| panel.flush_ui_preferences(cx));
        }));
    }

    fn flush_ui_preferences(&mut self, cx: &mut Context<Self>) {
        self.ui_prefs.timer = None;
        let Some(saved) = self.ui_prefs.saved.as_ref() else {
            return;
        };
        if self.ui_prefs.in_flight {
            return;
        }
        let next = self.preference_snapshot(cx);
        let patch = preference_patch(saved, &next);
        if patch.is_empty() {
            return;
        }
        self.ui_prefs.in_flight = true;
        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let saved = spawn_blocking(cx.background_executor(), move || {
                dispatcher("SaveUiPreferences", Value::Object(patch))
                    .is_ok_and(|reply| reply["ok"].as_bool() == Some(true))
            })
            .await;
            let _ = this.update(cx, |panel, cx| {
                panel.ui_prefs.in_flight = false;
                panel.ui_prefs.failed = !saved;
                let newer_edits = panel.preference_snapshot(cx) != next;
                if saved {
                    panel.ui_prefs.saved = Some(next);
                } else {
                    panel.state.push_activity(
                        "保存界面偏好",
                        SemanticTone::Warning,
                        "界面偏好未保存；设置草稿未更改。",
                    );
                }
                if newer_edits {
                    panel.queue_ui_preferences_save(cx);
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn ui_preferences_block_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.ui_prefs.timer.is_some() && !self.ui_prefs.failed {
            self.flush_ui_preferences(cx);
        }
        self.ui_prefs.in_flight
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn b12_get_settings_hydrates_ui_and_bounds_are_clamped() {
        let fixture = tempfile::tempdir().unwrap();
        ag_settings::initialize(fixture.path()).unwrap();
        let response = ag_settings::control::execute_action(
            fixture.path(),
            "SaveUiPreferences",
            json!({
                "theme": "light", "window_width": 1800, "window_height": 1200,
                "usage_range": "30d", "sessions_range": "24h",
            }),
        );
        assert!(response.ok, "{:?}", response.error);
        assert_eq!(response.data.unwrap()["pending_restart"], false);
        let prefs = load_ui_preferences(fixture.path());
        assert_eq!(theme_mode(&prefs), ThemeMode::Light);
        assert_eq!(
            (prefs.usage_range.as_str(), prefs.sessions_range.as_str()),
            ("30d", "24h")
        );
        assert_eq!(
            window_sizes(&prefs, Some(size(px(1350.), px(900.)))).0,
            size(px(1350.), px(900.))
        );
        let next = UiPreferences {
            window_width: None,
            ..prefs.clone()
        };
        assert_eq!(
            Value::Object(preference_patch(&prefs, &next)),
            json!({"window_width": null})
        );
    }
}

fn normal_window_size(window: &Window) -> Option<Size<Pixels>> {
    match window.window_bounds() {
        WindowBounds::Windowed(bounds) => Some(bounds.size),
        _ => None,
    }
}

fn saved_dimension(current: Pixels, screen: Option<Pixels>, min: u32, max: u32) -> Option<u32> {
    let limit = screen.map_or(max, |v| f32::from(v).floor() as u32).min(max);
    (limit >= min).then(|| (f32::from(current).round() as u32).clamp(min, limit))
}
