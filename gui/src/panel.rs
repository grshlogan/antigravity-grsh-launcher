use crate::{
    assets::BRAND_ICON_PATH,
    backend::{Action, Backend, Event},
    connections::ConnectionsTableDelegate,
    elevation::{
        ElevationHandler, ExplorerHandler, InstanceLock, UrlOpenHandler, default_elevation_handler,
        default_explorer_handler, default_url_open_handler,
    },
    model::UsageSubView,
    settings_state::{SettingsDispatcher, SettingsPageState, SettingsTab, to_project_relative},
    settings_view::SettingsInputs,
    state::{ElevationDialog, Page, PanelState, ProtocolFilter, SemanticTone},
    theme::{PanelPalette, set_panel_theme_mode},
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, ElementId, Entity, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    assets::IconName as LucideIcon,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, Selectable as _, ThemeMode, TitleBar,
        WindowExt as _,
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        chart::AreaChart,
        h_flex,
        input::{Input, InputEvent, InputState},
        live_region::LiveRegion,
        scroll::ScrollableElement as _,
        select::{SearchableVec, Select, SelectEvent, SelectState},
        table::{DataTable, TableState},
        v_flex,
    },
    div, img, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _,
    px,
};
use std::{path::PathBuf, sync::Arc, time::Duration};

pub const DEFAULT_WINDOW_WIDTH: f32 = 1180.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 840.0;
pub const MIN_WINDOW_WIDTH: f32 = 1040.0;
pub const MIN_WINDOW_HEIGHT: f32 = 840.0;

const TRAFFIC_X_LABELS: [&str; 60] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32",
    "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48",
    "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59",
];

pub type ActionDispatcher = Arc<dyn Fn(Action) -> Result<(), String> + Send + Sync>;

#[derive(Clone, Copy)]
pub(crate) enum PanelBtnStyle {
    Primary,
    Secondary,
    Warning,
    Danger,
    Ghost,
}

pub struct ControlPanelView {
    pub(crate) root: Option<PathBuf>,
    pub(crate) dispatcher: ActionDispatcher,
    pub(crate) settings_dispatcher: SettingsDispatcher,
    pub(crate) instance_lock: Option<Arc<InstanceLock>>,
    pub(crate) elevation_handler: ElevationHandler,
    pub(crate) explorer_handler: ExplorerHandler,
    pub(crate) url_open_handler: UrlOpenHandler,
    pub(crate) state: PanelState,
    pub(crate) settings: SettingsPageState,
    pub(crate) settings_inputs: SettingsInputs,
    pub(crate) usage: crate::usage_state::UsagePageState,
    pub(crate) usage_inputs: crate::usage_settings::UsageInputs,
    pub(crate) ui_prefs: crate::ui_prefs_sync::UiPrefsSync,
    pub(crate) update: crate::update_window::UpdateState,
    pub(crate) update_window_handle: Option<gpui_kit::AnyWindowHandle>,
    pub(crate) update_window_opening: bool,
    pub(crate) components: crate::components_view::RuntimeComponentsState,
    pub(crate) cli_integration: Option<crate::model::CliIntegrationInfo>,
    pub(crate) cli_integration_loading: bool,
    pub(crate) cli_copied_notice: Option<String>,
    pub(crate) cli_copied_notice_gen: u64,
    pub(crate) _cli_copied_notice_timer: Option<Task<()>>,
    pub(crate) close_blocked_notice: Option<String>,
    proxy_profile_select: Entity<SelectState<SearchableVec<SharedString>>>,
    search_input: Entity<InputState>,
    connections_table: Entity<TableState<ConnectionsTableDelegate>>,
    _subscriptions: Vec<Subscription>,
    _poller: Option<Task<()>>,
    pub(crate) _usage_ttl_timer: Option<Task<()>>,
    pub(crate) _accounts_probe_timer: Option<Task<()>>,
    pub(crate) accounts_probe_timer_gen: u64,
    pub(crate) _update_check_timer: Option<Task<()>>,
    pub(crate) update_check_timer_gen: u64,
    pub(crate) window_visible: bool,
    pub(crate) pending_visible_refresh: bool,
    pub(crate) connections_table_dirty: bool,
    pub(crate) usage_ttl_overview_view: Entity<crate::usage_ttl_view::UsageTtlPillView>,
    pub(crate) usage_ttl_cache_view: Entity<crate::usage_ttl_view::UsageTtlPillView>,
    pub(crate) curve_readout_view: Entity<crate::usage_curve_view::CurveReadoutView>,
    pub(crate) curve_crosshair_ctx: Entity<crate::usage_curve_view::CurveCrosshairView>,
    pub(crate) curve_crosshair_cache: Entity<crate::usage_curve_view::CurveCrosshairView>,
    pub(crate) curve_crosshair_speed: Entity<crate::usage_curve_view::CurveCrosshairView>,
}

impl ControlPanelView {
    pub fn new(
        root: Option<PathBuf>,
        dispatcher: ActionDispatcher,
        events: Option<crate::async_runtime::EventReceiver<Event>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_settings_dispatcher: SettingsDispatcher = match root.clone() {
            Some(project_root) => Arc::new(move |action, payload| {
                let backend = Backend::new(project_root.clone())?;
                backend.settings_request(action, payload)
            }),
            None => Arc::new(|_, _| Err("当前未连接项目根目录，无法读写设置。".to_string())),
        };
        Self::new_with_settings(
            root,
            dispatcher,
            default_settings_dispatcher,
            events,
            window,
            cx,
        )
    }

    pub fn new_with_settings(
        root: Option<PathBuf>,
        dispatcher: ActionDispatcher,
        settings_dispatcher: SettingsDispatcher,
        events: Option<crate::async_runtime::EventReceiver<Event>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_state = PanelState::default();
        let seeded_settings = root
            .as_deref()
            .and_then(|r| {
                ag_settings::load(r)
                    .or_else(|_| ag_settings::runtime_settings(r))
                    .ok()
            })
            .map(|res| res.settings);
        let initial_modules = seeded_settings
            .as_ref()
            .map(|s| s.modules.clone())
            .unwrap_or_default();
        let initial_draft = seeded_settings
            .as_ref()
            .map(|s| crate::settings_state::SettingsDraft::from_settings(s, root.as_deref()))
            .unwrap_or_default();
        let initial_settings = SettingsPageState {
            initial_modules,
            baseline: initial_draft.clone(),
            draft: initial_draft,
            root_path: root.clone(),
            ..Default::default()
        };
        let proxy_items = SearchableVec::new(Vec::<SharedString>::new());
        let proxy_profile_select = cx.new(|cx| SelectState::new(proxy_items, None, window, cx));

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("筛选目标域名、IP、出站或规则…"));

        let connections_table = cx.new(|cx| {
            TableState::new(ConnectionsTableDelegate::new(), window, cx)
                .row_selectable(false)
                .col_selectable(false)
                .cell_selectable(false)
                .col_resizable(true)
                .col_movable(false)
                .sortable(false)
        });

        let mut subscriptions = Vec::new();
        let settings_inputs = SettingsInputs::new(window, cx, &mut subscriptions);
        let (usage_inputs, mut usage_subs) = crate::usage_settings::UsageInputs::new(window, cx);
        subscriptions.append(&mut usage_subs);

        subscriptions.push(cx.subscribe_in(
            &proxy_profile_select,
            window,
            |this, state, event: &SelectEvent<SearchableVec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(_) = event;
                let index = state.read(cx).selected_index(cx).map(|path| path.row);
                this.state.set_draft_proxy_index(index);
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &search_input,
            window,
            |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.state.search_query = input.read(cx).value().to_string();
                    this.sync_connections_table(cx);
                    cx.notify();
                }
            },
        ));

        let initial_palette = PanelPalette::of(cx);
        let usage_ttl_overview_view = cx.new(|_| {
            crate::usage_ttl_view::UsageTtlPillView::new(
                crate::usage_ttl_view::TtlPillStyle::OverviewCompact,
                initial_palette,
            )
        });
        let usage_ttl_cache_view = cx.new(|_| {
            crate::usage_ttl_view::UsageTtlPillView::new(
                crate::usage_ttl_view::TtlPillStyle::CacheDiagSoftPill,
                initial_palette,
            )
        });
        let curve_readout_view = cx.new(|_| crate::usage_curve_view::CurveReadoutView::new());
        let curve_crosshair_ctx = cx.new(|_| crate::usage_curve_view::CurveCrosshairView::new());
        let curve_crosshair_cache = cx.new(|_| crate::usage_curve_view::CurveCrosshairView::new());
        let curve_crosshair_speed = cx.new(|_| crate::usage_curve_view::CurveCrosshairView::new());

        let weak_for_vis = cx.entity().downgrade();
        subscriptions.push(window.observe_window_visibility(move |visibility, _, cx| {
            let visible = visibility.is_visible();
            let _ = weak_for_vis.update(cx, |panel, cx| {
                if panel.window_visible == visible {
                    return;
                }
                panel.window_visible = visible;
                panel.sync_usage_ttl_timer(cx);
                if visible {
                    if panel.connections_table_dirty {
                        panel.connections_table_dirty = false;
                        panel.sync_connections_table(cx);
                    }
                    if panel.pending_visible_refresh {
                        panel.pending_visible_refresh = false;
                        cx.notify();
                    }
                }
            });
        }));

        let poller = events.map(|rx| {
            cx.spawn_in(window, async move |this, cx| {
                while let Some(drained) = rx.recv_batch().await {
                    let updated = this.update_in(cx, |panel, window, cx| {
                        for ev in drained {
                            panel.apply_event(ev, window, cx);
                        }
                    });
                    if updated.is_err() {
                        break;
                    }
                }
                let _ = this.update_in(cx, |panel, _, cx| {
                    panel.on_worker_disconnected(cx);
                });
            })
        });

        Self {
            root,
            dispatcher,
            settings_dispatcher,
            instance_lock: None,
            elevation_handler: default_elevation_handler(),
            explorer_handler: default_explorer_handler(),
            url_open_handler: default_url_open_handler(),
            state: initial_state,
            settings: initial_settings,
            settings_inputs,
            usage: crate::usage_state::UsagePageState::new(),
            usage_inputs,
            ui_prefs: Default::default(),
            update: crate::update_window::UpdateState::default(),
            update_window_handle: None,
            update_window_opening: false,
            components: crate::components_view::RuntimeComponentsState::default(),
            cli_integration: None,
            cli_integration_loading: false,
            cli_copied_notice: None,
            cli_copied_notice_gen: 0,
            _cli_copied_notice_timer: None,
            close_blocked_notice: None,
            proxy_profile_select,
            search_input,
            connections_table,
            _subscriptions: subscriptions,
            _poller: poller,
            _usage_ttl_timer: None,
            _accounts_probe_timer: None,
            accounts_probe_timer_gen: 0,
            _update_check_timer: None,
            update_check_timer_gen: 0,
            window_visible: window.is_visible(),
            pending_visible_refresh: false,
            connections_table_dirty: false,
            usage_ttl_overview_view,
            usage_ttl_cache_view,
            curve_readout_view,
            curve_crosshair_ctx,
            curve_crosshair_cache,
            curve_crosshair_speed,
        }
    }

    pub fn set_instance_lock(&mut self, lock: Arc<InstanceLock>) {
        self.instance_lock = Some(lock);
    }

    pub fn set_elevation_handler_for_test(&mut self, handler: ElevationHandler) {
        self.elevation_handler = handler;
    }

    pub fn set_explorer_handler_for_test(&mut self, handler: ExplorerHandler) {
        self.explorer_handler = handler;
    }

    pub fn new_startup_error(
        error_message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dispatcher: ActionDispatcher =
            Arc::new(|_| Err("控制面板当前处于只读提示状态。".to_string()));
        let mut view = Self::new(None, dispatcher, None, window, cx);
        view.state.startup_error = true;
        view.state.state_failed = true;
        view.state.notice_error = true;
        view.state.notice_text = error_message.clone();
        view.state.status_badge_text = "无法启动".to_string();
        view.state
            .push_activity("启动拦截", SemanticTone::Danger, error_message);
        view
    }

    pub fn new_mock_preview(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        use crate::model::{
            Connection, ConnectionSnapshot, CoreStatus, Metadata, ProxyPorts, ProxyProfileSummary,
        };

        let root_for_settings = root.clone();
        let deleted_preview_snapshots =
            std::sync::Mutex::new(std::collections::BTreeSet::<String>::new());
        let settings_dispatcher: SettingsDispatcher = Arc::new(move |action, payload| {
            let deleted = deleted_preview_snapshots
                .lock()
                .map_err(|_| "预览账本不可用。".to_string())?;
            let (mut dashboard, detail) = crate::usage_state::sample_mock_dashboard();
            if let Some(ledger) = dashboard.ledger.as_mut() {
                ledger
                    .quota_snapshots
                    .retain(|snapshot| !deleted.contains(&snapshot.id));
                ledger
                    .solo_claimed_snapshot_ids
                    .retain(|id| !deleted.contains(id));
            }
            let mut deleted = Some(deleted);
            // Do not hold the preview lock across unrelated dispatcher operations.
            if action != "DeleteUsageQuotaSnapshot" {
                drop(deleted.take());
            }
            match action {
                "GetUsageDashboard" => Ok(serde_json::json!({
                    "ok": true,
                    "data": dashboard,
                })),
                "GetUsageLedger"
                | "SetUsageActiveAccount"
                | "AssignUsageSessionAccount"
                | "AssignUsageStepsAccount"
                | "BindUsageCurrentAccount"
                | "RestoreUsageSessionAttribution" => Ok(serde_json::json!({
                    "ok": true,
                    "data": dashboard.ledger,
                })),
                "DeleteUsageQuotaSnapshot" => {
                    let mut ledger = dashboard.ledger.unwrap_or_default();
                    let id = payload["id"].as_str().unwrap_or_default();
                    if !ledger
                        .quota_snapshots
                        .iter()
                        .any(|snapshot| snapshot.id == id)
                    {
                        return Ok(serde_json::json!({
                            "ok": false, "error": {"code": "USAGE_SNAPSHOT_NOT_FOUND"},
                        }));
                    }
                    deleted
                        .as_mut()
                        .expect("deletion holds the preview lock")
                        .insert(id.to_string());
                    ledger.quota_snapshots.retain(|snapshot| snapshot.id != id);
                    ledger
                        .solo_claimed_snapshot_ids
                        .retain(|snapshot_id| snapshot_id != id);
                    Ok(
                        serde_json::json!({"ok": true, "data": {"deleted_id": id, "ledger": ledger}}),
                    )
                }
                "SetUsageQuotaSoloClaimed" => {
                    let mut ledger = dashboard.ledger.unwrap_or_default();
                    let snap_id = payload
                        .get("snapshot_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let claimed = payload
                        .get("solo_claimed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if !snap_id.is_empty() {
                        if claimed {
                            if !ledger
                                .solo_claimed_snapshot_ids
                                .iter()
                                .any(|s| s == &snap_id)
                            {
                                ledger.solo_claimed_snapshot_ids.push(snap_id);
                            }
                        } else {
                            ledger.solo_claimed_snapshot_ids.retain(|s| s != &snap_id);
                        }
                    }
                    Ok(serde_json::json!({
                        "ok": true,
                        "data": ledger,
                    }))
                }
                "ResetUsageLedger" => {
                    let mut ledger = dashboard.ledger.unwrap_or_default();
                    let clear_snaps = payload
                        .get("clear_quota_snapshots")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    if clear_snaps {
                        ledger.quota_snapshots.clear();
                        ledger.solo_claimed_snapshot_ids.clear();
                    }
                    Ok(serde_json::json!({
                        "ok": true,
                        "data": {
                            "reset_at_ms": 1_797_798_000_000u64,
                            "backup_dir": "data/usage/backups/reset-preview",
                            "cleared_sessions": 3usize,
                            "cleared_steps": 360usize,
                            "ledger": ledger,
                        },
                    }))
                }
                "UpdateSettings"
                    if payload.get("key").and_then(|v| v.as_str())
                        == Some("usage.ttl_override_sec") =>
                {
                    Ok(serde_json::json!({
                        "ok": true,
                        "message": "自定义缓存 TTL 已保存（预览模式）。",
                        "data": { "key": "usage.ttl_override_sec", "value": payload.get("value") },
                    }))
                }
                "UpdateSettings"
                    if payload.get("key").and_then(|v| v.as_str())
                        == Some("usage.quota_probe_interval_min") =>
                {
                    Ok(serde_json::json!({
                        "ok": true,
                        "message": "后台定时官方探测周期已保存（预览模式）。",
                        "data": { "key": "usage.quota_probe_interval_min", "value": payload.get("value") },
                    }))
                }
                "GetCliIntegration" => Ok(serde_json::json!({
                    "ok": true,
                    "data": {
                        "shim_path": "ag-cli.exe",
                        "shim_present": true,
                        "cli_path": "runtime/cli/agy.exe",
                        "cli_present": true,
                        "portable_enabled": true,
                        "portable_home_dir": "data/antigravity-home",
                        "force_file_token_storage": true,
                        "cli_force_auth_code": true,
                        "app_module_enabled": true,
                        "proxy_running": true,
                        "cli_auth_state": "signed_in",
                        "cli_token_file_present": true,
                        "login_command": "\"ag-cli.exe\" --ag-no-server login --no-browser",
                        "pebrel_command": "\"ag-cli.exe\""
                    }
                })),
                "SetUsageSoloWindow" => {
                    let mut ledger = dashboard.ledger.unwrap_or_default();
                    let op = payload.get("op").and_then(|v| v.as_str()).unwrap_or("");
                    match op {
                        "add" => {
                            let start_ms = payload
                                .get("start_ms")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(1_797_730_800_000);
                            let start_mode = payload
                                .get("start_mode")
                                .and_then(|v| v.as_str())
                                .unwrap_or("exact")
                                .to_string();
                            let unbounded = payload
                                .get("unbounded")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let end_ms = if unbounded {
                                None
                            } else {
                                payload.get("end_ms").and_then(|v| v.as_u64())
                            };
                            let account_id = payload
                                .get("account_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("ultra-family")
                                .to_string();
                            let note = payload
                                .get("note")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            ledger.solo_windows.push(crate::model::UsageSoloWindow {
                                id: format!("sw-preview-{}", ledger.solo_windows.len() + 1),
                                account_id,
                                start_ms,
                                start_mode,
                                end_ms,
                                note,
                                created_at_ms: 1_797_730_800_000,
                            });
                        }
                        "update" => {
                            let wid = payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            if let Some(win) = ledger.solo_windows.iter_mut().find(|w| w.id == wid)
                            {
                                if let Some(sm) = payload.get("start_ms").and_then(|v| v.as_u64()) {
                                    win.start_ms = sm;
                                }
                                if let Some(mode) =
                                    payload.get("start_mode").and_then(|v| v.as_str())
                                {
                                    win.start_mode = mode.to_string();
                                }
                                if payload.get("unbounded").and_then(|v| v.as_bool()) == Some(true)
                                {
                                    win.end_ms = None;
                                } else if let Some(em) =
                                    payload.get("end_ms").and_then(|v| v.as_u64())
                                {
                                    win.end_ms = Some(em);
                                }
                                if let Some(note) = payload.get("note").and_then(|v| v.as_str()) {
                                    win.note = note.to_string();
                                }
                            }
                        }
                        "close_active" => {
                            let acct = payload
                                .get("account_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let end_ms = payload
                                .get("end_ms")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(1_797_798_000_000);
                            for win in &mut ledger.solo_windows {
                                if win.account_id == acct && win.end_ms.is_none() {
                                    win.end_ms = Some(end_ms.max(win.start_ms + 60_000));
                                }
                            }
                        }
                        "remove" => {
                            let wid = payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            ledger.solo_windows.retain(|w| w.id != wid);
                        }
                        _ => {}
                    }
                    Ok(serde_json::json!({
                        "ok": true,
                        "data": ledger,
                    }))
                }
                "RunAutoUsageQuotaProbe" => Ok(serde_json::json!({
                    "ok": true,
                    "data": {
                        "skipped": true,
                        "reason": "mock_preview",
                        "account_id": null,
                        "probed_at_ms": 1_797_730_800_000u64,
                        "ledger": null
                    }
                })),
                "BatchAssignUsageAccount" => Ok(serde_json::json!({
                    "ok": true,
                    "data": {
                        "updated_sessions": 1,
                        "updated_steps": 4,
                        "ledger": dashboard.ledger,
                    },
                })),
                "SaveUsageSessionAnnotation" => Ok(serde_json::json!({
                    "ok": true,
                    "data": {
                        "session_id": payload.get("session_id").cloned().unwrap_or_else(|| serde_json::json!(detail.session_id)),
                        "annotation": {
                            "tags": payload.get("tags").cloned().unwrap_or_else(|| serde_json::json!(detail.annotation.tags)),
                            "note": payload.get("note").cloned().unwrap_or_else(|| serde_json::json!(detail.annotation.note)),
                            "pinned": payload.get("pinned").cloned().unwrap_or_else(|| serde_json::json!(detail.annotation.pinned)),
                            "exclude_from_totals": payload.get("exclude_from_totals").cloned().unwrap_or_else(|| serde_json::json!(detail.annotation.exclude_from_totals)),
                            "updated_at_ms": 1_797_731_200_000i64,
                        }
                    },
                })),
                "GetUsageSession" | "GetUsageSessionDetail" => Ok(serde_json::json!({
                    "ok": true,
                    "data": detail,
                })),
                _ => {
                    let backend = Backend::new(root_for_settings.clone())?;
                    backend.settings_request(action, payload)
                }
            }
        });
        let dispatcher: ActionDispatcher = Arc::new(|_| Ok(()));
        let mut view = Self::new_with_settings(
            Some(root),
            dispatcher,
            settings_dispatcher,
            None,
            window,
            cx,
        );

        let profiles = vec![
            ProxyProfileSummary {
                id: "relay-residential".to_string(),
                name: "Relay → Residential".to_string(),
                config: "data/proxy/example.yaml".to_string(),
                target_group: "PROXY".to_string(),
                exists: true,
                valid: true,
                issue_code: String::new(),
                issue_message: String::new(),
                selected: true,
                active: true,
                source_sha256: "8f3c2a1b".to_string(),
            },
            ProxyProfileSummary {
                id: "direct-relay".to_string(),
                name: "Direct Relay".to_string(),
                config: "data/proxy/relay.yaml".to_string(),
                target_group: "PROXY".to_string(),
                exists: true,
                valid: true,
                issue_code: String::new(),
                issue_message: String::new(),
                selected: false,
                active: false,
                source_sha256: "4d91e70c".to_string(),
            },
        ];

        let status = CoreStatus {
            proxy_running: true,
            proxy_pid: 10368,
            listeners_ready: true,
            api_ready: true,
            app_running: true,
            app_pid: 26400,
            hook_loaded: true,
            app_components_ready: true,
            langpack_running: true,
            langpack_ready: true,
            langpack_targets: 1,
            firefox_running: false,
            firefox_selected_profile: "default".to_string(),
            firefox_selected_path: "data/firefox-profiles/default".to_string(),
            firefox_selected_profile_valid: true,
            saved_proxy_profile_id: "relay-residential".to_string(),
            saved_proxy_profile_name: "Relay → Residential".to_string(),
            active_proxy_profile_id: "relay-residential".to_string(),
            active_proxy_profile_name: "Relay → Residential".to_string(),
            proxy_profile_valid: true,
            proxy_profile_matches_selection: true,
            active_route_known: true,
            proxy_profiles: profiles,
            is_admin: false,
            hotspot_running: true,
            hotspot_session_active: true,
            hotspot_mode: "proxy".to_string(),
            hotspot_state: "on".to_string(),
            hotspot_gateway_ready: false,
            hotspot_gateway_ip: "169.254.48.12".to_string(),
            hotspot_ssid: "Antigravity-5G".to_string(),
            hotspot_band: "5ghz".to_string(),
            hotspot_clients: 2,
            hotspot_max_clients: 8,
            hotspot_tun_ready: true,
            hotspot_core_pid: 18420,
            hotspot_fallback_enabled: true,
            hotspot_fallback_port: 17995,
            hotspot_passphrase_configured: true,
            settings_valid: Some(true),
            proxy_ports: Some(ProxyPorts {
                firefox_port: 17990,
                app_port: 17991,
                controller_port: 19090,
            }),
            ..CoreStatus::default()
        };

        view.apply_event(Event::Version("0.8.0".to_string()), window, cx);
        view.apply_event(Event::Status(Ok(status)), window, cx);

        let connections = vec![
            Connection {
                metadata: Metadata {
                    network: "tcp".to_string(),
                    host: "generativelanguage.googleapis.com".to_string(),
                    destination_ip: "142.250.199.106".to_string(),
                    destination_port: "443".to_string(),
                },
                upload: 1_842_000,
                download: 18_640_000,
                rule: "DOMAIN-SUFFIX,googleapis.com".to_string(),
                chains: vec!["Relay → Residential".to_string()],
            },
            Connection {
                metadata: Metadata {
                    network: "tcp".to_string(),
                    host: "oauth2.googleapis.com".to_string(),
                    destination_ip: "142.250.199.138".to_string(),
                    destination_port: "443".to_string(),
                },
                upload: 264_000,
                download: 912_000,
                rule: "DOMAIN-SUFFIX,googleapis.com".to_string(),
                chains: vec!["Relay → Residential".to_string()],
            },
            Connection {
                metadata: Metadata {
                    network: "udp".to_string(),
                    host: "dns.google".to_string(),
                    destination_ip: "8.8.8.8".to_string(),
                    destination_port: "443".to_string(),
                },
                upload: 84_000,
                download: 196_000,
                rule: "FINAL".to_string(),
                chains: vec!["Relay → Residential".to_string()],
            },
        ];
        view.apply_event(
            Event::Metrics(Ok(ConnectionSnapshot {
                download_total: 42_680_000,
                upload_total: 9_840_000,
                memory: Some(40_265_318),
                connections: Some(connections),
            })),
            window,
            cx,
        );

        let sample_curve: &[(f64, f64)] = &[
            (12_000.0, 28_000.0),
            (15_000.0, 44_000.0),
            (18_000.0, 62_000.0),
            (14_000.0, 39_000.0),
            (22_000.0, 88_000.0),
            (31_000.0, 142_000.0),
            (28_000.0, 118_000.0),
            (19_000.0, 74_000.0),
            (16_000.0, 51_000.0),
            (24_000.0, 96_000.0),
            (38_000.0, 168_000.0),
            (46_000.0, 214_000.0),
            (34_000.0, 156_000.0),
            (27_000.0, 108_000.0),
            (21_000.0, 82_000.0),
            (29_000.0, 134_000.0),
            (43_800.0, 189_000.0),
        ];
        view.state.history.clear();
        for &(up, down) in sample_curve {
            view.state.history.push_back((up, down));
        }
        view.state.sync_traffic_series_cache();
        view.state.chart_max_bytes = 214_000.0 * 1.1;
        view.settings.initial_modules.hotspot = true;
        view.settings.initial_modules.firefox = true;
        view.state.chart_scale = "229.9 KB/s".to_string();
        view.state.down_speed = "184.6 KB/s".to_string();
        view.state.up_speed = "42.8 KB/s".to_string();

        view
    }

    pub fn on_worker_disconnected(&mut self, cx: &mut Context<Self>) {
        self.state.mark_worker_disconnected();
        self.clear_close_notice_if_idle();
        cx.notify();
    }

    pub fn panel_state(&self) -> &PanelState {
        &self.state
    }

    pub fn settings_state(&self) -> &SettingsPageState {
        &self.settings
    }

    pub fn usage_state(&self) -> &crate::usage_state::UsagePageState {
        &self.usage
    }

    pub fn usage_state_mut(&mut self) -> &mut crate::usage_state::UsagePageState {
        &mut self.usage
    }

    pub fn connections_row_count(&self, cx: &App) -> usize {
        self.connections_table.read(cx).delegate().row_count()
    }

    pub fn apply_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let is_metrics = matches!(event, Event::Metrics(_));
        let is_status = matches!(event, Event::Status(_));
        let prev_known = self.state.status_known;
        let prev_pending = self.state.status.settings_pending_restart;
        let prev_proxy_running = self.state.status.proxy_running;
        let prev_proxy_pid = self.state.status.proxy_pid;
        let prev_app_running = self.state.status.app_running;
        let prev_firefox_running = self.state.status.firefox_running;
        let prev_hotspot_running = self.state.status.hotspot_running;
        let prev_hotspot_session_active = self.state.status.hotspot_session_active;

        let (sync_selects, ui_changed, connections_changed) = self.state.apply_event_changed(event);
        if !ui_changed {
            return;
        }
        if sync_selects {
            self.sync_proxy_profile_select(window, cx);
        }
        self.clear_close_notice_if_idle();
        if is_status && self.state.status_known && self.settings.loaded {
            let new_pending = self.state.status.settings_pending_restart;
            let pending_drifted = self.settings.pending_restart != new_pending;
            let runtime_transitioned = prev_known
                && (prev_pending != new_pending
                    || prev_proxy_running != self.state.status.proxy_running
                    || prev_proxy_pid != self.state.status.proxy_pid
                    || prev_app_running != self.state.status.app_running
                    || prev_firefox_running != self.state.status.firefox_running
                    || prev_hotspot_running != self.state.status.hotspot_running
                    || prev_hotspot_session_active != self.state.status.hotspot_session_active);
            if pending_drifted || runtime_transitioned {
                self.settings.pending_restart = new_pending;
                if !self.settings.is_busy() {
                    self.refresh_settings_snapshot(window, cx);
                }
            }
        }
        if !self.window_visible {
            self.pending_visible_refresh = true;
            if connections_changed || is_metrics {
                self.connections_table_dirty |= connections_changed;
            }
            return;
        }
        if connections_changed {
            self.sync_connections_table(cx);
        }
        cx.notify();
    }

    pub fn overview_subtitle_for_modules(modules: &ag_settings::Modules) -> String {
        let mut items = Vec::new();
        if modules.app {
            items.push("Antigravity");
            if modules.langpack {
                items.push("简体中文");
            }
        } else {
            items.push("纯命令行模式");
        }
        if modules.firefox {
            items.push("Firefox");
        }
        if modules.hotspot {
            items.push("受控热点");
        }
        format!("{}与专属代理", items.join("、"))
    }

    pub fn reload_cli_integration(&mut self, cx: &mut Context<Self>) {
        if self.cli_integration_loading {
            return;
        }
        self.cli_integration_loading = true;
        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let reply = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("GetCliIntegration", serde_json::json!({}))
            })
            .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    panel.cli_integration_loading = false;
                    if let Ok(val) = reply
                        && val["ok"].as_bool() == Some(true)
                        && let Ok(info) =
                            serde_json::from_value::<crate::model::CliIntegrationInfo>(
                                val["data"].clone(),
                            )
                    {
                        panel.cli_integration = Some(info);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn clear_cli_copied_notice(&mut self) {
        self.cli_copied_notice_gen = self.cli_copied_notice_gen.wrapping_add(1);
        self._cli_copied_notice_timer = None;
        self.cli_copied_notice = None;
    }

    pub fn copy_cli_snippet(&mut self, text: String, label: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.cli_copied_notice = Some(format!("已复制{label}到剪贴板。"));
        self.cli_copied_notice_gen = self.cli_copied_notice_gen.wrapping_add(1);
        let timer_gen = self.cli_copied_notice_gen;
        self._cli_copied_notice_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    if panel.cli_copied_notice_gen == timer_gen {
                        panel.cli_copied_notice = None;
                        panel._cli_copied_notice_timer = None;
                        cx.notify();
                    }
                });
            }
        }));
        self.state.push_activity(
            "复制 CLI 命令",
            SemanticTone::Info,
            format!("已复制{label}。"),
        );
        cx.notify();
    }

    pub fn active_modules(&self) -> ag_settings::Modules {
        self.settings.active_modules()
    }

    pub fn set_modules_for_test(&mut self, modules: ag_settings::Modules, cx: &mut Context<Self>) {
        self.settings.initial_modules = modules.clone();
        if let Some(req) = self.settings.requested.as_mut() {
            req.modules = modules.clone();
        }
        if let Some(eff) = self.settings.effective.as_mut() {
            eff.modules = modules;
        }
        self.settings.ensure_active_tab_visible();
        cx.notify();
    }

    pub fn handle_close_request(&mut self, cx: &mut Context<Self>) -> bool {
        if self.ui_preferences_block_close(cx) {
            self.close_blocked_notice = Some("正在保存界面偏好，请稍候再关闭面板。".into());
            cx.notify();
            return false;
        }
        if self.state.can_close_window()
            && !self.settings.is_busy()
            && !self.usage.is_busy()
            && !self.components.is_mutating()
        {
            self.close_blocked_notice = None;
            true
        } else {
            let msg = if self.components.is_mutating() {
                "运行组件下载或导入尚未完成，请等待完成后再关闭控制面板。"
            } else if self.settings.is_busy() {
                "设置操作尚未完成，请等待完成后再关闭控制面板。"
            } else if self.usage.is_busy() {
                "用量统计操作尚未完成，请等待完成后再关闭控制面板。"
            } else {
                "操作尚未完成，请稍候再关闭面板。"
            };
            self.state.notice_text = msg.to_string();
            self.close_blocked_notice = Some(msg.to_string());
            cx.notify();
            false
        }
    }

    pub(crate) fn clear_close_notice_if_idle(&mut self) {
        if self.state.can_close_window()
            && !self.settings.is_busy()
            && !self.usage.is_busy()
            && !self.components.is_mutating()
        {
            self.close_blocked_notice = None;
        }
    }

    pub fn set_settings_loading_for_test(&mut self, loading: bool, cx: &mut Context<Self>) {
        self.settings.loading = loading;
        self.clear_close_notice_if_idle();
        cx.notify();
    }

    pub fn set_usage_loading_for_test(&mut self, loading: bool, cx: &mut Context<Self>) {
        self.usage.loading = loading;
        self.clear_close_notice_if_idle();
        cx.notify();
    }

    pub fn set_draft_proxy_profile_for_test(
        &mut self,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.set_draft_proxy_profile_id(id);
        self.sync_proxy_profile_select(window, cx);
        cx.notify();
    }

    fn sync_proxy_profile_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items: Vec<SharedString> = self
            .state
            .proxy_profile_labels
            .iter()
            .cloned()
            .map(SharedString::from)
            .collect();
        let selected = self.state.draft_proxy_index().map(IndexPath::new);
        self.proxy_profile_select.update(cx, |select, cx| {
            select.set_items(SearchableVec::new(items), window, cx);
            select.set_selected_index(selected, window, cx);
        });
    }

    fn sync_connections_table(&mut self, cx: &mut Context<Self>) {
        let filtered = self.state.filtered_connections();
        let online = self.state.monitor_online;
        let has_filter = !self.state.search_query.trim().is_empty()
            || self.state.protocol_filter != ProtocolFilter::All;
        self.connections_table.update(cx, |table, cx| {
            table.delegate_mut().set_rows(filtered, online, has_filter);
            table.refresh(cx);
        });
    }

    pub(crate) fn dispatch_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.state.busy || self.state.startup_error {
            return;
        }
        self.state.begin_action(action.clone());
        if let Err(err) = (self.dispatcher)(action) {
            self.state.fail_action_submission(err);
        }
        cx.notify();
    }

    fn apply_draft_proxy_profile(&mut self, cx: &mut Context<Self>) {
        if !self.state.can_apply_proxy_profile() {
            return;
        }
        if let Some(id) = self.state.draft_proxy_profile_id.clone() {
            self.dispatch_action(Action::SelectProxyProfile(id), cx);
        } else {
            self.state
                .fail_action_submission("请先选择一个有效的代理配置。");
            cx.notify();
        }
    }

    pub(crate) fn request_elevation(
        &mut self,
        action_label: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.state.elevation_dialog = Some(ElevationDialog::Confirm {
            action_label: action_label.into(),
        });
        cx.notify();
    }

    pub fn request_hotspot_start(&mut self, cx: &mut Context<Self>) {
        if !self.state.can_start_hotspot() {
            return;
        }
        if !self.state.status.is_admin {
            self.request_elevation("开启受控移动热点", cx);
            return;
        }
        self.dispatch_action(Action::StartHotspot(None), cx);
    }

    pub fn request_hotspot_stop(&mut self, cx: &mut Context<Self>) {
        if !self.state.can_stop_hotspot() {
            return;
        }
        if !self.state.status.is_admin {
            let action_label =
                if self.state.status.hotspot_running || self.state.hotspot_in_transition() {
                    "关闭受控移动热点"
                } else {
                    "清理残留移动热点会话"
                };
            self.request_elevation(action_label, cx);
            return;
        }
        self.dispatch_action(Action::StopHotspot, cx);
    }

    pub fn request_hotspot_reset(&mut self, cx: &mut Context<Self>) {
        if !self.state.can_reset_hotspot() {
            return;
        }
        if !self.state.status.is_admin {
            self.request_elevation("重置受控移动热点", cx);
            return;
        }
        let mode = self.state.status.hotspot_mode.clone();
        self.dispatch_action(Action::ResetHotspot(Some(mode)), cx);
    }

    pub fn switch_hotspot_mode(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        if !self.state.can_switch_hotspot_mode() || self.state.status.hotspot_mode == mode {
            return;
        }
        self.dispatch_action(Action::SetHotspotMode(mode.to_string()), cx);
    }

    pub fn dismiss_elevation_dialog(&mut self, cx: &mut Context<Self>) {
        self.state.elevation_dialog = None;
        cx.notify();
    }

    pub fn confirm_self_elevation(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            let lock_reacquired = self
                .instance_lock
                .as_ref()
                .is_none_or(|lock| lock.is_held());
            self.state.elevation_dialog = Some(ElevationDialog::Failed {
                reason: "当前未连接项目根目录，无法自动提权重启。".to_string(),
                lock_reacquired,
            });
            cx.notify();
            return;
        };

        // Release panel.lock right before triggering UAC so the elevated child can acquire it.
        if let Some(lock) = &self.instance_lock {
            lock.release();
        }

        match (self.elevation_handler)(&root) {
            Ok(()) => {
                self.state.elevation_dialog = None;
                self.state.push_activity(
                    "按需提权",
                    SemanticTone::Info,
                    "已请求以管理员身份重启控制面板，当前非管理员窗口即将退出。",
                );
                let _ = (self.dispatcher)(Action::Shutdown);
                cx.quit();
            }
            Err(reason) => {
                let mut detail = reason;
                let mut lock_reacquired = true;
                if let Some(lock) = &self.instance_lock
                    && let Err(lock_err) = lock.reacquire()
                {
                    lock_reacquired = false;
                    detail = format!("{detail}（重新持有实例锁失败：{lock_err}）");
                }
                self.state.busy = false;
                self.state.pending_action = None;
                self.state.elevation_dialog = Some(ElevationDialog::Failed {
                    reason: detail.clone(),
                    lock_reacquired,
                });
                self.state
                    .push_activity("提权回退", SemanticTone::Warning, detail);
                cx.notify();
            }
        }
    }

    pub fn select_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.page != page {
            self.clear_cli_copied_notice();
            self.state.page = page;
            self.record_page_preference(cx);
            if page == Page::Settings && !self.settings.is_busy() {
                if !self.settings.loaded {
                    self.reload_settings_all(Vec::new(), window, cx);
                } else {
                    self.refresh_settings_snapshot(window, cx);
                }
            } else if page == Page::Usage && !self.usage.loading {
                self.reload_usage_dashboard(false, cx);
            }
            self.sync_usage_ttl_timer(cx);
            cx.notify();
        }
    }

    pub fn select_usage_view(
        &mut self,
        sub_view: UsageSubView,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page_changed = self.state.page != Page::Usage;
        let view_changed = self.usage.sub_view != sub_view;
        let old_range = self.usage.active_range().to_string();
        self.state.page = Page::Usage;
        self.usage.sub_view = sub_view;
        if (page_changed || !self.usage.loaded || self.usage.active_range() != old_range)
            && !self.usage.loading
        {
            self.reload_usage_dashboard(false, cx);
        }
        if page_changed || view_changed {
            self.record_page_preference(cx);
            self.clear_cli_copied_notice();
            self.sync_usage_ttl_timer(cx);
            cx.notify();
        }
    }

    pub fn dismiss_profile_issue_dialog(&mut self, cx: &mut Context<Self>) {
        self.state.dismiss_profile_issue_dialog();
        cx.notify();
    }

    pub fn goto_firefox_profiles_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.dismiss_profile_issue_dialog();
        self.goto_settings_tab(SettingsTab::FirefoxProfiles, window, cx);
    }

    pub fn goto_proxy_profiles_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.goto_settings_tab(SettingsTab::ProxyProfiles, window, cx);
    }

    pub fn goto_settings_tab(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible = SettingsTab::visible_for(&self.active_modules());
        let resolved_tab = if visible.contains(&tab) {
            tab
        } else {
            SettingsTab::General
        };
        if self.settings.active_tab != resolved_tab {
            self.clear_cli_copied_notice();
        }
        self.settings.active_tab = resolved_tab;
        if resolved_tab == SettingsTab::Components
            && !self.components.loaded
            && !self.components.loading
        {
            self.reload_runtime_components(cx);
        }
        if self.state.page != Page::Settings {
            self.select_page(Page::Settings, window, cx);
        } else if !self.settings.is_busy() {
            if !self.settings.loaded {
                self.reload_settings_all(Vec::new(), window, cx);
            } else {
                self.refresh_settings_snapshot(window, cx);
            }
            cx.notify();
        } else {
            cx.notify();
        }
    }

    fn select_protocol_filter(&mut self, filter: ProtocolFilter, cx: &mut Context<Self>) {
        if self.state.protocol_filter != filter {
            self.state.protocol_filter = filter;
            self.queue_ui_preferences_save(cx);
            self.sync_connections_table(cx);
            cx.notify();
        }
    }

    fn copy_activity_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.state.format_activity_for_clipboard();
        if content.is_empty() {
            window.push_notification("当前没有可复制的操作记录。", cx);
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(content));
        window.push_notification("已复制本次会话操作记录到剪贴板。", cx);
    }

    fn clear_activity_log(&mut self, cx: &mut Context<Self>) {
        self.state.clear_activity();
        cx.notify();
    }

    fn switch_theme(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        set_panel_theme_mode(mode, cx);
        self.queue_ui_preferences_save(cx);
        cx.notify();
    }

    fn render_title_bar(&self, palette: PanelPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let is_dark = palette.is_dark;
        let mono = cx.theme().mono_font_family.clone();

        TitleBar::new()
            .h(px(38.))
            .bg(palette.sidebar_bg)
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .pr(px(10.))
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                img(BRAND_ICON_PATH)
                                    .size(px(20.))
                                    .rounded(px(4.))
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Antigravity"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child("隔离网络控制台"),
                            )
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(palette.surface_subtle)
                                    .font_family(mono)
                                    .text_size(px(11.))
                                    .text_color(palette.text_secondary)
                                    .child(concat!("v", env!("CARGO_PKG_VERSION"), " · GPUI-KIT")),
                            )
                            .when(
                                self.state.status_known && self.state.status.is_admin,
                                |this| {
                                    this.child(Self::render_status_badge(
                                        "titlebar-admin-badge",
                                        SemanticTone::Info,
                                        "管理员模式",
                                        palette,
                                    ))
                                },
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .when(self.update.status.should_show_pill(), |this| {
                                let tag = self.update.status.display_latest_tag();
                                this.child(
                                    h_flex()
                                        .id("titlebar-update-pill-wrap")
                                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                            window.prevent_default();
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            Button::new("titlebar-update-pill")
                                                .accessibility_id("titlebar.update.available")
                                                .accessibility_label(format!(
                                                    "发现新版本 {tag}，点击查看更新日志"
                                                ))
                                                .icon(LucideIcon::ArrowUp)
                                                .label(format!("发现新版本 {tag}"))
                                                .compact()
                                                .h(px(24.))
                                                .px(px(8.))
                                                .rounded(px(999.))
                                                .bg(palette.accent_soft)
                                                .border_1()
                                                .border_color(palette.info_border)
                                                .text_color(palette.accent_text)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.open_update_notes_window(cx);
                                                })),
                                        ),
                                )
                            })
                            .child(
                                h_flex()
                                    .id("theme-switcher")
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(6.))
                                    .bg(palette.surface_subtle)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    })
                                    .child(self.render_theme_segment(
                                        "theme-light",
                                        "theme.light",
                                        "浅色",
                                        LucideIcon::Sun,
                                        !is_dark,
                                        ThemeMode::Light,
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_theme_segment(
                                        "theme-dark",
                                        "theme.dark",
                                        "深色",
                                        LucideIcon::Moon,
                                        is_dark,
                                        ThemeMode::Dark,
                                        palette,
                                        cx,
                                    )),
                            )
                            .child(div().w(px(1.)).h(px(16.)).bg(palette.hairline)),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_theme_segment(
        &self,
        id: &'static str,
        a11y_id: &'static str,
        label: &'static str,
        icon: LucideIcon,
        active: bool,
        target_mode: ThemeMode,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let variant = if active {
            ButtonCustomVariant::new(cx)
                .color(palette.surface)
                .foreground(palette.text_primary)
                .hover(palette.surface)
                .active(palette.elevated)
        } else {
            ButtonCustomVariant::new(cx)
                .color(gpui_kit::transparent_black())
                .foreground(palette.text_muted)
                .hover_foreground(palette.text_primary)
                .hover(palette.nav_active.opacity(0.45))
                .active(palette.nav_active)
        };

        Button::new(id)
            .accessibility_id(a11y_id)
            .accessibility_label(format!("切换{label}主题"))
            .icon(icon)
            .label(label)
            .custom(variant)
            .selected(active)
            .toggled(active)
            .compact()
            .h(px(24.))
            .px(px(8.))
            .rounded(px(4.))
            .when(active, |b| {
                b.bg(palette.surface)
                    .border_1()
                    .border_color(palette.border_default)
                    .text_color(palette.text_primary)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.switch_theme(target_mode, cx);
            }))
    }

    fn render_sidebar(&self, palette: PanelPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let active_conn_badge = self
            .state
            .monitor_online
            .then(|| self.state.connections.len().to_string());
        let usage_badge = self.usage.dashboard.index_stale.then(|| "·".to_string());
        let exit_dot_color = if self.state.status.proxy_running {
            if self.state.status.active_route_known {
                palette.success_fg
            } else {
                palette.danger_fg
            }
        } else {
            palette.text_muted
        };

        v_flex()
            .w(px(212.))
            .h_full()
            .flex_shrink_0()
            .bg(palette.sidebar_bg)
            .border_r_1()
            .border_color(palette.hairline)
            .px(px(12.))
            .pt(px(14.))
            .pb(px(14.))
            .gap(px(4.))
            .child(
                div()
                    .px(px(6.))
                    .pb(px(2.))
                    .text_size(px(12.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .child("控制与网络"),
            )
            .child(self.render_nav_item(
                "nav-overview",
                "nav.overview",
                "总览",
                LucideIcon::LayoutGrid,
                Page::Overview,
                None,
                palette,
                cx,
            ))
            .child(self.render_nav_item(
                "nav-connections",
                "nav.connections",
                "活动连接",
                LucideIcon::ArrowLeftRight,
                Page::Connections,
                active_conn_badge,
                palette,
                cx,
            ))
            .child(self.render_nav_item(
                "nav-activity",
                "nav.activity",
                "操作记录",
                LucideIcon::Terminal,
                Page::Activity,
                None,
                palette,
                cx,
            ))
            .child(
                div()
                    .px(px(6.))
                    .pt(px(12.))
                    .pb(px(2.))
                    .text_size(px(12.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .child("用量与账本"),
            )
            .child(self.render_usage_nav_item(
                "nav-usage",
                "nav.usage",
                "用量总览",
                LucideIcon::ChartColumn,
                UsageSubView::Overview,
                usage_badge,
                palette,
                cx,
            ))
            .child(self.render_usage_nav_item(
                "nav-usage-sessions",
                "nav.usage.sessions",
                "对话记录",
                LucideIcon::MessageSquare,
                UsageSubView::Sessions,
                None,
                palette,
                cx,
            ))
            .child(
                self.render_usage_nav_item(
                    "nav-usage-accounts",
                    "nav.usage.accounts",
                    "账号与额度",
                    LucideIcon::Wallet,
                    UsageSubView::Accounts,
                    (!self.usage.ledger.unclaimed_fingerprints.is_empty())
                        .then(|| self.usage.ledger.unclaimed_fingerprints.len().to_string()),
                    palette,
                    cx,
                ),
            )
            .child(
                div()
                    .px(px(6.))
                    .pt(px(12.))
                    .pb(px(2.))
                    .text_size(px(12.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .child("系统"),
            )
            .child(
                self.render_nav_item(
                    "nav-settings",
                    "nav.settings",
                    "设置",
                    LucideIcon::Settings,
                    Page::Settings,
                    (self.settings.is_dirty()
                        || self.settings.effective_pending_restart(&self.state.status)
                        || (self.active_modules().firefox
                            && !self.state.status.firefox_profile_issues.is_empty())
                        || !self.components.missing_required.is_empty())
                    .then(|| "·".to_string()),
                    palette,
                    cx,
                ),
            )
            .child(div().flex_1())
            .child(
                // Embedded borderless bottom exit dock separated only by a 1px top hairline divider
                v_flex()
                    .id("sidebar-runtime-card")
                    .role(Role::Region)
                    .aria_label("当前代理运行与出口摘要")
                    .test_support()
                    .w_full()
                    .border_t_1()
                    .border_color(palette.hairline)
                    .pt(px(12.))
                    .px(px(4.))
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                div()
                                    .size(px(6.))
                                    .rounded(px(999.))
                                    .bg(exit_dot_color)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_muted)
                                    .child(self.state.sidebar_exit_header()),
                            ),
                    )
                    .child(
                        div()
                            .id("sidebar-exit-caption")
                            .test_support()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(self.state.sidebar_exit_caption()),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.text_secondary)
                                    .child("独立核心"),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child(format!(
                                        "127.0.0.1:{}",
                                        self.state
                                            .status
                                            .proxy_ports
                                            .as_ref()
                                            .map(|p| p.firefox_port)
                                            .filter(|p| *p > 0)
                                            .unwrap_or(7990)
                                    )),
                            ),
                    )
                    .when(
                        self.active_modules().firefox
                            && (!self.state.status.firefox_selected_profile.is_empty()
                                || !self.state.status.firefox_selected_profile_valid),
                        |this| {
                            let label = if self.state.status.firefox_selected_profile.is_empty() {
                                "Firefox: 未选择（需处理）".to_string()
                            } else if !self.state.status.firefox_selected_profile_valid {
                                format!(
                                    "Firefox: {}（目录异常）",
                                    self.state.status.firefox_selected_profile
                                )
                            } else {
                                format!("Firefox: {}", self.state.status.firefox_selected_profile)
                            };
                            this.child(
                                div()
                                    .font_family(mono)
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(
                                        if self.state.status.firefox_selected_profile_valid {
                                            palette.text_muted
                                        } else {
                                            palette.warning_fg
                                        },
                                    )
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(label),
                            )
                        },
                    )
                    .child(
                        div()
                            .pt(px(2.))
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child("关闭面板保留应用运行"),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_usage_nav_item(
        &self,
        id: &'static str,
        a11y_id: &'static str,
        label: &'static str,
        icon: LucideIcon,
        target: UsageSubView,
        badge: Option<String>,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.state.page == Page::Usage && self.usage.sub_view == target;
        let mono = cx.theme().mono_font_family.clone();
        let variant = if active {
            ButtonCustomVariant::new(cx)
                .color(palette.nav_active)
                .foreground(palette.text_primary)
                .hover(palette.nav_active)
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
            .accessibility_label(label)
            .custom(variant)
            .selected(active)
            .toggled(active)
            .w_full()
            .h(px(34.))
            .px(px(0.))
            .rounded(px(6.))
            .when(active, |b| b.bg(palette.nav_active))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_usage_view(target, window, cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .h_full()
                    .items_center()
                    .pr(px(10.))
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(3.))
                            .h(px(18.))
                            .rounded(px(999.))
                            .bg(if active {
                                palette.accent
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .flex_shrink_0(),
                    )
                    .child(
                        Icon::new(icon)
                            .size(px(15.))
                            .text_color(if active {
                                palette.accent_text
                            } else {
                                palette.text_secondary
                            })
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(if active {
                                gpui_kit::FontWeight::SEMIBOLD
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .text_color(if active {
                                palette.text_primary
                            } else {
                                palette.text_secondary
                            })
                            .child(label),
                    )
                    .when_some(badge, |this, count| {
                        this.child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(999.))
                                .bg(palette.surface_subtle)
                                .font_family(mono)
                                .text_size(px(11.))
                                .text_color(palette.text_secondary)
                                .child(count),
                        )
                    }),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_nav_item(
        &self,
        id: &'static str,
        a11y_id: &'static str,
        label: &'static str,
        icon: LucideIcon,
        target: Page,
        badge: Option<String>,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.state.page == target;
        let mono = cx.theme().mono_font_family.clone();
        let variant = if active {
            ButtonCustomVariant::new(cx)
                .color(palette.nav_active)
                .foreground(palette.text_primary)
                .hover(palette.nav_active)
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
            .accessibility_label(label)
            .custom(variant)
            .selected(active)
            .toggled(active)
            .w_full()
            .h(px(34.))
            .px(px(0.))
            .rounded(px(6.))
            .when(active, |b| b.bg(palette.nav_active))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_page(target, window, cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .h_full()
                    .items_center()
                    .pr(px(10.))
                    .gap(px(8.))
                    .child(
                        // 3px vertical accent indicator bar on active navigation item
                        div()
                            .w(px(3.))
                            .h(px(18.))
                            .rounded(px(999.))
                            .bg(if active {
                                palette.accent
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .flex_shrink_0(),
                    )
                    .child(
                        Icon::new(icon)
                            .size(px(15.))
                            .text_color(if active {
                                palette.accent_text
                            } else {
                                palette.text_secondary
                            })
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(if active {
                                gpui_kit::FontWeight::SEMIBOLD
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .text_color(if active {
                                palette.text_primary
                            } else {
                                palette.text_secondary
                            })
                            .child(label),
                    )
                    .when_some(badge, |this, count| {
                        this.child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(999.))
                                .bg(palette.surface_subtle)
                                .font_family(mono)
                                .text_size(px(11.))
                                .text_color(palette.text_secondary)
                                .child(count),
                        )
                    }),
            )
    }

    /// Soft borderless status pill (`Quiet Precision Console` token system).
    pub(crate) fn render_status_badge(
        id: impl Into<ElementId>,
        tone: SemanticTone,
        label: impl Into<SharedString>,
        palette: PanelPalette,
    ) -> impl IntoElement {
        let label = label.into();
        let (bg, _border, fg) = tone_colors(tone, palette);
        h_flex()
            .id(id)
            .role(Role::Status)
            .aria_label(label.clone())
            .test_support()
            .h(px(22.))
            .px(px(8.))
            .gap(px(5.))
            .rounded(px(999.))
            .bg(bg)
            .items_center()
            .flex_shrink_0()
            .child(div().size(px(5.)).rounded(px(999.)).bg(fg).flex_shrink_0())
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .whitespace_nowrap()
                    .child(label),
            )
    }

    pub(crate) fn build_button(
        id: &'static str,
        label: &'static str,
        style: PanelBtnStyle,
        enabled: bool,
        palette: PanelPalette,
        cx: &App,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::build_button_dynamic_id(id, label, style, enabled, palette, cx, on_click)
            .accessibility_id(id)
    }

    pub(crate) fn build_button_owned(
        id: &'static str,
        label: SharedString,
        style: PanelBtnStyle,
        enabled: bool,
        palette: PanelPalette,
        cx: &App,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::build_button_dynamic_id(id, label, style, enabled, palette, cx, on_click)
            .accessibility_id(id)
    }

    pub(crate) fn build_button_dynamic_id(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        style: PanelBtnStyle,
        enabled: bool,
        palette: PanelPalette,
        cx: &App,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let elem_id: ElementId = id.into();
        let label_sh: SharedString = label.into();
        let default_a11y = SharedString::from(elem_id.to_string());
        let base = Button::new(elem_id)
            .accessibility_id(default_a11y)
            .accessibility_label(label_sh.clone())
            .label(label_sh);
        let styled = match style {
            PanelBtnStyle::Primary => base.primary(),
            PanelBtnStyle::Secondary => base.secondary(),
            PanelBtnStyle::Warning => base.custom(
                ButtonCustomVariant::new(cx)
                    .color(palette.warning_fg)
                    .foreground(palette.warning_fg)
                    .hover(palette.warning_bg)
                    .active(palette.warning_border),
            ),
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
            .h(px(30.))
            .px(px(11.))
            .rounded(px(6.))
            .border_1()
            .border_color(border_color)
            .flex_shrink_0()
            .on_click(on_click)
    }

    fn render_overview_page(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let banner = self.state.inline_banner();
        let status_tone = if self.state.monitor_online {
            SemanticTone::Success
        } else if self.state.state_failed || self.state.ports_blocked() {
            SemanticTone::Danger
        } else if self.state.status.proxy_running {
            SemanticTone::Warning
        } else {
            SemanticTone::Neutral
        };

        v_flex()
            .id("page-overview")
            .test_support()
            .size_full()
            .min_h_0()
            .gap(px(10.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .flex_shrink_0()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("隔离网络"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(palette.text_secondary)
                                    .child(Self::overview_subtitle_for_modules(
                                        &self.active_modules(),
                                    )),
                            ),
                    )
                    .child(Self::render_status_badge(
                        "overview-status-badge",
                        status_tone,
                        self.state.status_badge_text.clone(),
                        palette,
                    ))
                    .child(
                        Self::build_button(
                            "btn-refresh",
                            "刷新",
                            PanelBtnStyle::Secondary,
                            self.state.can_refresh(),
                            palette,
                            cx,
                            cx.listener(|this, _, _, cx| this.dispatch_action(Action::Refresh, cx)),
                        )
                        .accessibility_id("overview.refresh"),
                    )
                    .child(
                        Self::build_button(
                            "btn-verify",
                            "检查连接",
                            PanelBtnStyle::Secondary,
                            self.state.can_verify(),
                            palette,
                            cx,
                            cx.listener(|this, _, _, cx| this.dispatch_action(Action::Verify, cx)),
                        )
                        .accessibility_id("overview.verify"),
                    ),
            )
            .when(
                self.components.loaded && !self.components.missing_required.is_empty(),
                |this| {
                    let missing = self.components.missing_required.join("、");
                    this.child(
                        h_flex()
                            .id("overview-missing-components-banner")
                            .role(Role::Alert)
                            .aria_label(format!("缺少必需运行组件：{missing}"))
                            .test_support()
                            .w_full()
                            .flex_shrink_0()
                            .px(px(12.))
                            .py(px(6.))
                            .gap(px(8.))
                            .rounded(px(6.))
                            .bg(palette.warning_bg)
                            .border_1()
                            .border_color(palette.warning_border)
                            .items_center()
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
                                    .text_color(palette.warning_fg)
                                    .child(format!(
                                        "缺少必需运行组件：{missing}（请前往运行组件页下载或离线导入）"
                                    )),
                            )
                            .child(
                                Self::build_button(
                                    "btn-goto-runtime-components",
                                    "前往运行组件",
                                    PanelBtnStyle::Secondary,
                                    true,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, window, cx| {
                                        this.goto_settings_tab(
                                            SettingsTab::Components,
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .accessibility_id("overview.components.manage"),
                            ),
                    )
                },
            )
            .when_some(banner, |this, alert| {
                let (bg, border, fg) = tone_colors(alert.tone, palette);
                let icon = match alert.tone {
                    SemanticTone::Warning => LucideIcon::TriangleAlert,
                    SemanticTone::Danger => LucideIcon::CircleAlert,
                    _ => LucideIcon::Info,
                };
                this.child(
                    h_flex()
                        .id("inline-alert")
                        .role(Role::Alert)
                        .aria_label(alert.message.clone())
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
                        .child(Icon::new(icon).size(px(15.)).text_color(fg).flex_shrink_0())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(fg)
                                .child(alert.message),
                        ),
                )
            })
            .child(self.render_proxy_profile_card(palette, cx))
            .child(self.render_metric_strip(palette, cx))
            .child(self.render_services_card(palette, cx))
            .child(self.render_traffic_card(palette, cx))
    }

    /// De-boxed Horizontal 4-Column Telemetry Strip separated by 1px vertical hairlines.
    fn render_metric_strip(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let online = self.state.monitor_online;
        let down_dot = if online {
            palette.chart_download
        } else {
            palette.text_muted
        };
        let up_dot = if online {
            palette.chart_upload
        } else {
            palette.text_muted
        };

        h_flex()
            .id("overview-telemetry-strip")
            .role(Role::Region)
            .aria_label("专属核心实时流量遥测条")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .items_stretch()
            .border_t_1()
            .border_b_1()
            .border_color(palette.hairline)
            .child(self.render_metric_card(
                "metric-down",
                "实时下载",
                &self.state.down_speed,
                format!("累计 {}", self.state.total_download),
                down_dot,
                palette,
                cx,
            ))
            .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
            .child(self.render_metric_card(
                "metric-up",
                "实时上传",
                &self.state.up_speed,
                format!("累计 {}", self.state.total_upload),
                up_dot,
                palette,
                cx,
            ))
            .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
            .child(self.render_metric_card(
                "metric-conn",
                "活动连接",
                &self.state.connection_count,
                "仅统计专属核心".to_string(),
                palette.text_muted,
                palette,
                cx,
            ))
            .child(div().w(px(1.)).bg(palette.hairline).flex_shrink_0())
            .child(self.render_metric_card(
                "metric-mem",
                "核心内存",
                &self.state.memory,
                "自核心启动累计".to_string(),
                palette.text_muted,
                palette,
                cx,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_metric_card(
        &self,
        id: &'static str,
        title: &'static str,
        value: &str,
        detail: String,
        dot_color: Hsla,
        palette: PanelPalette,
        cx: &App,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        v_flex()
            .id(id)
            .role(Role::Group)
            .aria_label(format!("{title}: {value}"))
            .test_support()
            .flex_1()
            .min_w_0()
            .px(px(12.))
            .py(px(9.))
            .gap(px(3.))
            .justify_between()
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .flex_shrink_0()
                    .child(div().size(px(6.)).rounded(px(999.)).bg(dot_color))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(palette.text_secondary)
                            .child(title),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(mono)
                    .text_size(px(20.))
                    .line_height(px(25.))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_color(palette.text_primary)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(value.to_string()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id}-detail")))
                    .test_support()
                    .flex_shrink_0()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(detail),
            )
    }

    fn render_proxy_profile_card(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let dirty = self.state.proxy_profile_dirty();
        let editable =
            self.state.proxy_profile_editable() && !self.state.proxy_profile_ids.is_empty();
        let (badge_tone, badge_label) = self.state.proxy_profile_badge();
        let (active_tone, active_text) = self.state.active_proxy_profile_summary();
        let (_, _, active_fg) = tone_colors(active_tone, palette);

        v_flex()
            .id("proxy-profile-card")
            .role(Role::Region)
            .aria_label("代理配置选择栏")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .px(px(12.))
            .py(px(9.))
            .gap(px(7.))
            .rounded(px(8.))
            .bg(palette.surface)
            .border_1()
            .border_color(if dirty {
                palette.warning_border
            } else {
                palette.border_default
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .flex_shrink_0()
                            .child("代理配置"),
                    )
                    .child(Self::render_status_badge(
                        "proxy-profile-status-badge",
                        badge_tone,
                        badge_label,
                        palette,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .rounded(px(6.))
                            .when(dirty, |this| {
                                this.bg(palette.warning_bg)
                                    .border_1()
                                    .border_color(palette.warning_border)
                            })
                            .child(
                                Select::new(&self.proxy_profile_select)
                                    .id("select-proxy-profile")
                                    .accessibility_label("代理配置选择")
                                    .placeholder(if self.state.proxy_profile_ids.is_empty() {
                                        "尚未登记代理配置（请点击右侧「管理」）"
                                    } else {
                                        "选择已登记的代理配置"
                                    })
                                    .disabled(!editable)
                                    .appearance(!dirty)
                                    .w_full()
                                    .h(px(30.))
                                    .font_family(mono.clone())
                                    .text_size(px(12.)),
                            ),
                    )
                    .child(
                        Self::build_button(
                            "btn-apply-proxy-profile",
                            "应用配置",
                            PanelBtnStyle::Primary,
                            self.state.can_apply_proxy_profile(),
                            palette,
                            cx,
                            cx.listener(|this, _, _, cx| this.apply_draft_proxy_profile(cx)),
                        )
                        .accessibility_id("overview.proxy.apply"),
                    )
                    .child(
                        Self::build_button(
                            "btn-manage-proxy-profiles",
                            "管理",
                            PanelBtnStyle::Secondary,
                            !self.state.startup_error,
                            palette,
                            cx,
                            cx.listener(|this, _, window, cx| {
                                this.goto_proxy_profiles_settings(window, cx);
                            }),
                        )
                        .accessibility_id("overview.proxy.manage"),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_muted)
                            .flex_shrink_0()
                            .child("已保存"),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_secondary)
                            .flex_shrink_0()
                            .child(self.state.saved_proxy_profile_summary()),
                    )
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(11.))
                            .bg(palette.hairline)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_muted)
                            .flex_shrink_0()
                            .child("当前运行"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(mono)
                            .text_size(px(11.))
                            .text_color(active_fg)
                            .child(active_text),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .flex_shrink_0()
                            .child(self.state.proxy_profile_hint()),
                    ),
            )
    }

    /// Open Hairline Runtime Controls Matrix (zero outer double-box border).
    fn render_services_card(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let modules = self.active_modules();
        let (app_tone, app_caption) = self.state.app_status_caption();
        let (lang_tone, lang_caption) = if modules.langpack {
            self.state.langpack_status_caption()
        } else {
            (
                SemanticTone::Neutral,
                "汉化模块未启用（可在设置中开启）".to_string(),
            )
        };
        let (ff_tone, ff_caption) = self.state.firefox_status_caption();
        let (core_tone, core_caption) = self.state.core_status_caption();
        let (hotspot_tone, hotspot_caption) = self.state.hotspot_status_caption();
        let (mode_tone, mode_label) = self.state.hotspot_mode_badge();
        let is_proxy_mode = self.state.hotspot_is_proxy_mode();
        let can_switch_mode = self.state.can_switch_hotspot_mode();
        let hotspot_active = self.state.hotspot_session_present();
        let gateway_unready = self.state.hotspot_gateway_unready();
        let hotspot_stop_label =
            if self.state.status.hotspot_running || self.state.hotspot_in_transition() {
                "关闭热点"
            } else {
                "清理热点"
            };

        v_flex()
            .id("services-card")
            .role(Role::Region)
            .aria_label("应用与核心运行控制矩阵")
            .test_support()
            .w_full()
            .flex_shrink_0()
            .child(
                h_flex()
                    .w_full()
                    .pb(px(6.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("应用与核心"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child("关闭面板不会停止已运行的组件"),
                    ),
            )
            .child(div().w_full().h(px(1.)).bg(palette.hairline))
            .when(modules.app, |this| {
                this.child(
                    self.render_service_row(
                        "service-row-app",
                        LucideIcon::AppWindow,
                        "Antigravity",
                        app_tone,
                        app_caption.clone(),
                        None,
                        palette,
                        h_flex()
                            .gap(px(8.))
                            .flex_shrink_0()
                            .child(
                                Self::build_button(
                                    "btn-start-app",
                                    "启动 App",
                                    PanelBtnStyle::Primary,
                                    self.state.can_start_app(),
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| {
                                        this.dispatch_action(Action::StartApp, cx)
                                    }),
                                )
                                .accessibility_id("overview.app.start"),
                            )
                            .child(
                                Self::build_button(
                                    "btn-stop-app",
                                    "关闭 App",
                                    PanelBtnStyle::Secondary,
                                    self.state.can_stop_app(),
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| {
                                        this.dispatch_action(Action::StopApp, cx)
                                    }),
                                )
                                .accessibility_id("overview.app.stop"),
                            ),
                    ),
                )
                .child(div().w_full().h(px(1.)).bg(palette.hairline))
                .child(
                    self.render_service_row(
                        "service-row-langpack",
                        LucideIcon::Languages,
                        "界面汉化",
                        lang_tone,
                        lang_caption.clone(),
                        None,
                        palette,
                        h_flex().gap(px(8.)).flex_shrink_0().child(
                            Self::build_button(
                                "btn-restart-langpack",
                                "重连汉化",
                                PanelBtnStyle::Secondary,
                                modules.langpack && self.state.can_restart_langpack(),
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_action(Action::RestartLangpack, cx)
                                }),
                            )
                            .accessibility_id("overview.langpack.restart"),
                        ),
                    ),
                )
            })
            .when(!modules.app, |this| {
                let (cli_tone, cli_caption) = self.state.cli_mode_status_caption();
                let auth_badge = self
                    .cli_integration
                    .as_ref()
                    .map(crate::model::CliIntegrationInfo::cli_auth_badge)
                    .map(|(t, l)| ("overview-cli-auth-badge", t, l));
                let pebrel_copy = self
                    .cli_integration
                    .as_ref()
                    .map(|c| c.pebrel_command.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "\"ag-cli.exe\"".to_string());
                let login_copy = self
                    .cli_integration
                    .as_ref()
                    .map(|c| c.login_command.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        "\"ag-cli.exe\" --ag-no-server login --no-browser".to_string()
                    });
                this.child(
                    self.render_service_row(
                        "service-row-cli-mode",
                        LucideIcon::Terminal,
                        "纯 CLI 模式",
                        cli_tone,
                        cli_caption,
                        auth_badge,
                        palette,
                        h_flex()
                            .gap(px(8.))
                            .flex_shrink_0()
                            .child(
                                Self::build_button(
                                    "btn-overview-cli-copy-pebrel",
                                    "复制 Pebrel 入口",
                                    PanelBtnStyle::Secondary,
                                    true,
                                    palette,
                                    cx,
                                    cx.listener(move |this, _, _, cx| {
                                        this.copy_cli_snippet(
                                            pebrel_copy.clone(),
                                            "Pebrel 入口命令",
                                            cx,
                                        );
                                    }),
                                )
                                .accessibility_id("overview.cli.copy_pebrel"),
                            )
                            .child(
                                Self::build_button(
                                    "btn-overview-cli-copy-login",
                                    "复制登录命令",
                                    PanelBtnStyle::Primary,
                                    true,
                                    palette,
                                    cx,
                                    cx.listener(move |this, _, _, cx| {
                                        this.copy_cli_snippet(
                                            login_copy.clone(),
                                            "CLI 登录命令",
                                            cx,
                                        );
                                    }),
                                )
                                .accessibility_id("overview.cli.copy_login"),
                            ),
                    ),
                )
            })
            .when(modules.firefox, |this| {
                this.child(div().w_full().h(px(1.)).bg(palette.hairline))
                    .child(
                        self.render_service_row(
                            "service-row-firefox",
                            LucideIcon::Compass,
                            "Firefox",
                            ff_tone,
                            ff_caption,
                            None,
                            palette,
                            h_flex()
                                .gap(px(8.))
                                .flex_shrink_0()
                                .child(
                                    Self::build_button(
                                        "btn-start-firefox",
                                        "启动 Firefox",
                                        PanelBtnStyle::Primary,
                                        self.state.can_start_firefox(),
                                        palette,
                                        cx,
                                        cx.listener(|this, _, _, cx| {
                                            this.dispatch_action(Action::StartFirefox, cx)
                                        }),
                                    )
                                    .accessibility_id("overview.firefox.start"),
                                )
                                .child(
                                    Self::build_button(
                                        "btn-stop-firefox",
                                        "关闭 Firefox",
                                        PanelBtnStyle::Secondary,
                                        self.state.can_stop_firefox(),
                                        palette,
                                        cx,
                                        cx.listener(|this, _, _, cx| {
                                            this.dispatch_action(Action::StopFirefox, cx)
                                        }),
                                    )
                                    .accessibility_id("overview.firefox.stop"),
                                ),
                        ),
                    )
            })
            .when(modules.hotspot, |this| {
                this.child(div().w_full().h(px(1.)).bg(palette.hairline))
                    .child(
                        self.render_service_row(
                            "service-row-hotspot",
                            LucideIcon::Wifi,
                            "移动热点",
                            hotspot_tone,
                            hotspot_caption,
                            (!gateway_unready).then_some((
                                "hotspot-mode-badge",
                                mode_tone,
                                mode_label,
                            )),
                            palette,
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .flex_shrink_0()
                                .when(gateway_unready, |this| {
                                    this.child(Self::render_status_badge(
                                        "hotspot-gateway-warning-badge",
                                        SemanticTone::Warning,
                                        "DHCP 异常",
                                        palette,
                                    ))
                                })
                                .child(
                                    h_flex()
                                        .id("hotspot-mode-switch")
                                        .p(px(2.))
                                        .gap(px(2.))
                                        .rounded(px(6.))
                                        .bg(palette.surface_subtle)
                                        .border_1()
                                        .border_color(palette.hairline)
                                        .child(self.render_hotspot_mode_segment(
                                            "btn-hotspot-mode-proxy",
                                            "overview.hotspot.mode_proxy",
                                            "跟随代理",
                                            "proxy",
                                            is_proxy_mode,
                                            can_switch_mode,
                                            palette,
                                            cx,
                                        ))
                                        .child(self.render_hotspot_mode_segment(
                                            "btn-hotspot-mode-normal",
                                            "overview.hotspot.mode_normal",
                                            "正常热点",
                                            "normal",
                                            !is_proxy_mode,
                                            can_switch_mode,
                                            palette,
                                            cx,
                                        )),
                                )
                                .when(gateway_unready, |this| {
                                    this.child(
                                        Self::build_button(
                                            "btn-reset-hotspot",
                                            "重置热点",
                                            PanelBtnStyle::Warning,
                                            self.state.can_reset_hotspot(),
                                            palette,
                                            cx,
                                            cx.listener(|this, _, _, cx| {
                                                this.request_hotspot_reset(cx)
                                            }),
                                        )
                                        .accessibility_id("overview.hotspot.reset"),
                                    )
                                })
                                .when(!hotspot_active, |this| {
                                    this.child(
                                        Self::build_button(
                                            "btn-start-hotspot",
                                            "开启热点",
                                            PanelBtnStyle::Primary,
                                            self.state.can_start_hotspot(),
                                            palette,
                                            cx,
                                            cx.listener(|this, _, _, cx| {
                                                this.request_hotspot_start(cx)
                                            }),
                                        )
                                        .accessibility_id("overview.hotspot.start"),
                                    )
                                })
                                .when(hotspot_active, |this| {
                                    this.child(
                                        Self::build_button(
                                            "btn-stop-hotspot",
                                            hotspot_stop_label,
                                            PanelBtnStyle::Danger,
                                            self.state.can_stop_hotspot(),
                                            palette,
                                            cx,
                                            cx.listener(|this, _, _, cx| {
                                                this.request_hotspot_stop(cx)
                                            }),
                                        )
                                        .accessibility_id("overview.hotspot.stop"),
                                    )
                                }),
                        ),
                    )
                    .when_some(
                        crate::hotspot_diag_view::render_hotspot_diagnostics(
                            "overview-hotspot-diagnostics",
                            &self.state.status,
                            palette,
                        ),
                        |row, diagnostics| row.child(diagnostics),
                    )
            })
            .child(div().w_full().h(px(1.)).bg(palette.hairline))
            .child(
                self.render_service_row(
                    "service-row-core",
                    LucideIcon::Cpu,
                    "Mihomo 核心",
                    core_tone,
                    core_caption,
                    None,
                    palette,
                    h_flex()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(
                            Self::build_button(
                                "btn-start-proxy",
                                "启动核心",
                                PanelBtnStyle::Secondary,
                                self.state.can_start_proxy(),
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_action(Action::StartProxy, cx)
                                }),
                            )
                            .accessibility_id("overview.core.start"),
                        )
                        .child(
                            Self::build_button(
                                "btn-stop-proxy",
                                "停止核心",
                                PanelBtnStyle::Secondary,
                                self.state.can_stop_proxy(),
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_action(Action::StopProxy, cx)
                                }),
                            )
                            .accessibility_id("overview.core.stop"),
                        )
                        .child(
                            Self::build_button(
                                "btn-stop-all",
                                "全部停止",
                                PanelBtnStyle::Danger,
                                self.state.can_stop_all(),
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.dispatch_action(Action::StopAll, cx)
                                }),
                            )
                            .accessibility_id("overview.core.stop_all"),
                        ),
                ),
            )
            .child(div().w_full().h(px(1.)).bg(palette.hairline))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hotspot_mode_segment(
        &self,
        id: &'static str,
        a11y_id: &'static str,
        label: &'static str,
        mode: &'static str,
        active: bool,
        enabled: bool,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                .hover(palette.nav_active.opacity(0.45))
                .active(palette.nav_active)
        };

        Button::new(id)
            .accessibility_id(a11y_id)
            .accessibility_label(format!("热点模式：{label}"))
            .label(label)
            .custom(variant)
            .selected(active)
            .toggled(active)
            .disabled(!enabled)
            .compact()
            .h(px(24.))
            .px(px(8.))
            .rounded(px(4.))
            .when(active, |b| {
                b.bg(palette.surface)
                    .border_1()
                    .border_color(palette.border_default)
                    .text_color(if enabled {
                        palette.text_primary
                    } else {
                        palette.text_secondary
                    })
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !active {
                    this.switch_hotspot_mode(mode, cx);
                }
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_service_row(
        &self,
        row_id: &'static str,
        icon: LucideIcon,
        name: &'static str,
        tone: SemanticTone,
        caption: String,
        badge: Option<(&'static str, SemanticTone, &'static str)>,
        palette: PanelPalette,
        actions: impl IntoElement,
    ) -> impl IntoElement {
        let (_, _, dot_fg) = tone_colors(tone, palette);
        let caption_color = match tone {
            SemanticTone::Danger => palette.danger_fg,
            SemanticTone::Warning => palette.warning_fg,
            SemanticTone::Neutral => palette.text_muted,
            _ => palette.text_secondary,
        };

        h_flex()
            .id(row_id)
            .test_support()
            .w_full()
            .h(px(40.))
            .px(px(4.))
            .gap(px(8.))
            .items_center()
            .child(
                h_flex()
                    .w(px(102.))
                    .flex_shrink_0()
                    .gap(px(7.))
                    .items_center()
                    .child(
                        Icon::new(icon)
                            .size(px(15.))
                            .text_color(palette.text_secondary)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .whitespace_nowrap()
                            .child(name),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .size(px(6.))
                            .rounded(px(999.))
                            .bg(dot_fg)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{row_id}-caption")))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(caption_color)
                            .child(caption),
                    )
                    .when_some(badge, |this, (badge_id, b_tone, b_label)| {
                        this.child(Self::render_status_badge(
                            badge_id, b_tone, b_label, palette,
                        ))
                    }),
            )
            .child(actions)
    }

    /// Quiet Minimal Throughput Baseline (`palette.chart_download` steel-teal & `palette.chart_upload` emerald).
    fn render_traffic_card(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let online = self.state.monitor_online;
        let down_legend = format!("下载 {}", self.state.down_speed);
        let up_legend = format!("上传 {}", self.state.up_speed);
        let scale_legend = format!("上限 {}", self.state.chart_scale);

        let body: gpui_kit::AnyElement = if online {
            let series = self.state.traffic_series();
            let max_y = self.state.chart_max_bytes.max(1024.0);
            let down_fill = linear_gradient(
                180.,
                linear_color_stop(palette.chart_download.opacity(0.24), 0.),
                linear_color_stop(palette.chart_download.opacity(0.01), 1.),
            );
            let up_fill = linear_gradient(
                180.,
                linear_color_stop(palette.chart_upload.opacity(0.20), 0.),
                linear_color_stop(palette.chart_upload.opacity(0.01), 1.),
            );
            div()
                .flex_1()
                .min_h(px(72.))
                .w_full()
                .child(
                    AreaChart::new(series)
                        .id("traffic-area-chart")
                        .accessibility_label("60秒实时下载与上传流量曲线")
                        .x(|sample| TRAFFIC_X_LABELS.get(sample.index).copied().unwrap_or(""))
                        .y(|sample| sample.download)
                        .stroke(palette.chart_download)
                        .fill(down_fill)
                        .natural()
                        .name("下载")
                        .y(|sample| sample.upload)
                        .stroke(palette.chart_upload)
                        .fill(up_fill)
                        .natural()
                        .name("上传")
                        .y_domain(0.0, max_y)
                        .x_axis(false)
                        .grid(true)
                        .grid_dashed(true)
                        .appear(false)
                        .tooltip_value(|_, _, value| {
                            format!("{}/s", crate::model::format_bytes(value)).into()
                        }),
                )
                .into_any_element()
        } else {
            let (empty_title, empty_detail) = if self.state.status.proxy_running {
                ("等待核心监控数据…", "正在读取专属核心的每秒实时流量采样")
            } else {
                (
                    "专属核心未运行",
                    "启动核心或应用后，这里将每秒绘制下载与上传流量曲线",
                )
            };
            v_flex()
                .id("traffic-empty-state")
                .flex_1()
                .min_h(px(72.))
                .w_full()
                .rounded(px(6.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.hairline)
                .items_center()
                .justify_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child(empty_title),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(palette.text_muted)
                        .child(empty_detail),
                )
                .into_any_element()
        };

        v_flex()
            .id("traffic-chart-card")
            .role(Role::Region)
            .aria_label("60秒实时吞吐趋势基线")
            .test_support()
            .flex_1()
            .min_h(px(136.))
            .w_full()
            .pt(px(4.))
            .gap(px(6.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("实时流量趋势"),
                    )
                    .child(
                        h_flex()
                            .gap(px(5.))
                            .items_center()
                            .child(
                                div()
                                    .size(px(7.))
                                    .rounded(px(999.))
                                    .bg(palette.chart_download),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_secondary)
                                    .child(down_legend),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(5.))
                            .items_center()
                            .child(
                                div()
                                    .size(px(7.))
                                    .rounded(px(999.))
                                    .bg(palette.chart_upload),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_secondary)
                                    .child(up_legend),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(scale_legend),
                    ),
            )
            .child(body)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .font_family(mono)
                    .text_size(px(11.))
                    .text_color(palette.text_muted)
                    .child("60 秒前")
                    .child("30 秒前")
                    .child(self.state.last_update.clone()),
            )
    }

    fn render_connections_page(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let (total, tcp, udp) = self.state.protocol_counts();
        let badge_tone = if self.state.monitor_online {
            SemanticTone::Success
        } else {
            SemanticTone::Neutral
        };
        let badge_label = if self.state.monitor_online {
            format!("{total} 条活动")
        } else {
            "核心未连接".to_string()
        };

        v_flex()
            .id("page-connections")
            .test_support()
            .size_full()
            .min_h_0()
            .gap(px(12.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("活动连接"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(palette.text_secondary)
                                    .child("按累计流量降序排列 · 最多显示 100 条 · 仅统计专属核心"),
                            ),
                    )
                    .child(Self::render_status_badge(
                        "connections-status-badge",
                        badge_tone,
                        badge_label,
                        palette,
                    ))
                    .child(
                        Self::build_button(
                            "btn-refresh-conn",
                            "刷新",
                            PanelBtnStyle::Secondary,
                            self.state.can_refresh(),
                            palette,
                            cx,
                            cx.listener(|this, _, _, cx| this.dispatch_action(Action::Refresh, cx)),
                        )
                        .accessibility_id("connections.refresh"),
                    )
                    .child(
                        Self::build_button(
                            "btn-verify-conn",
                            "检查连接",
                            PanelBtnStyle::Secondary,
                            self.state.can_verify(),
                            palette,
                            cx,
                            cx.listener(|this, _, _, cx| this.dispatch_action(Action::Verify, cx)),
                        )
                        .accessibility_id("connections.verify"),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .pb(px(10.))
                    .border_b_1()
                    .border_color(palette.hairline)
                    .items_center()
                    .gap(px(10.))
                    .child(
                        Input::new(&self.search_input)
                            .id("connections-search")
                            .accessibility_id("connections.search")
                            .aria_label("筛选活动连接域名、IP、出站或规则")
                            .w(px(320.))
                            .h(px(32.))
                            .cleanable(true)
                            .prefix(
                                Icon::new(LucideIcon::Search)
                                    .size(px(14.))
                                    .text_color(palette.text_muted),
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
                            .child(self.render_protocol_segment(
                                "filter-all",
                                "connections.filter.all",
                                format!("全部 {total}"),
                                ProtocolFilter::All,
                                palette,
                                cx,
                            ))
                            .child(self.render_protocol_segment(
                                "filter-tcp",
                                "connections.filter.tcp",
                                format!("TCP {tcp}"),
                                ProtocolFilter::Tcp,
                                palette,
                                cx,
                            ))
                            .child(self.render_protocol_segment(
                                "filter-udp",
                                "connections.filter.udp",
                                format!("UDP {udp}"),
                                ProtocolFilter::Udp,
                                palette,
                                cx,
                            )),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .font_family(mono)
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(format!(
                                "总下载 {}  ·  总上传 {}",
                                self.state.total_download, self.state.total_upload
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .overflow_hidden()
                    .child(
                        DataTable::new(&self.connections_table)
                            .bordered(false)
                            .stripe(false)
                            .header_row_height(px(34.))
                            .accessibility_label("活动连接数据表"),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_protocol_segment(
        &self,
        id: &'static str,
        a11y_id: &'static str,
        label: String,
        target: ProtocolFilter,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.state.protocol_filter == target;
        let label_sh = SharedString::from(label);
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
                .hover(palette.nav_active.opacity(0.45))
                .active(palette.nav_active)
        };

        Button::new(id)
            .accessibility_id(a11y_id)
            .accessibility_label(label_sh.clone())
            .label(label_sh)
            .custom(variant)
            .selected(active)
            .toggled(active)
            .compact()
            .h(px(26.))
            .px(px(10.))
            .rounded(px(4.))
            .when(active, |b| {
                b.bg(palette.surface)
                    .border_1()
                    .border_color(palette.border_default)
                    .text_color(palette.text_primary)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_protocol_filter(target, cx);
            }))
    }

    fn render_activity_page(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let has_logs = !self.state.activity.is_empty();

        v_flex()
            .id("page-activity")
            .test_support()
            .size_full()
            .min_h_0()
            .gap(px(12.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("操作记录"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(palette.text_secondary)
                                    .child("仅保留本次面板会话的操作结果 · 最多 100 条 · 不包含凭据、口令与令牌"),
                            ),
                    )
                    .child(
                        Self::build_button(
                            "btn-copy-log",
                            "复制记录",
                            PanelBtnStyle::Secondary,
                            has_logs,
                            palette,
                            cx,
                            cx.listener(|this, _, window, cx| this.copy_activity_log(window, cx)),
                        )
                        .accessibility_id("activity.copy"),
                    )
                    .child(
                        Self::build_button(
                            "btn-clear-log",
                            "清空视图",
                            PanelBtnStyle::Ghost,
                            has_logs,
                            palette,
                            cx,
                            cx.listener(|this, _, _, cx| this.clear_activity_log(cx)),
                        )
                        .accessibility_id("activity.clear"),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .border_t_1()
                    .border_color(palette.hairline)
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .h(px(34.))
                            .px(px(12.))
                            .gap(px(12.))
                            .border_b_1()
                            .border_color(palette.hairline)
                            .items_center()
                            .text_size(px(11.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_muted)
                            .child(div().w(px(104.)).flex_shrink_0().child("时间 (UTC)"))
                            .child(div().w(px(128.)).flex_shrink_0().child("状态 / 动作"))
                            .child(div().flex_1().child("结果说明")),
                    )
                    .child(if !has_logs {
                        v_flex()
                            .id("activity-empty")
                            .test_support()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(palette.text_secondary)
                                    .child("当前会话视图已清空"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child("后续控制操作结果将按 UTC 时间倒序显示在这里"),
                            )
                            .into_any_element()
                    } else {
                        let total_entries = self.state.activity.len();
                        v_flex()
                            .id("activity-list")
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_y_scrollbar()
                            .children(self.state.activity.iter().enumerate().map(|(ix, entry)| {
                                let (bg, _border, fg) = tone_colors(entry.tone, palette);
                                let stable_seq = total_entries.saturating_sub(ix);
                                h_flex()
                                    .id(("activity-row", stable_seq))
                                    .role(Role::ListItem)
                                    .aria_label(format!(
                                        "{} [{}] {}",
                                        entry.time_utc, entry.tag, entry.message
                                    ))
                                    .w_full()
                                    .px(px(12.))
                                    .py(px(10.))
                                    .gap(px(12.))
                                    .items_center()
                                    .border_b_1()
                                    .border_color(palette.hairline)
                                    .child(
                                        div()
                                            .w(px(104.))
                                            .flex_shrink_0()
                                            .font_family(mono.clone())
                                            .text_size(px(11.))
                                            .text_color(palette.text_muted)
                                            .child(entry.time_utc.clone()),
                                    )
                                    .child(
                                        h_flex()
                                            .w(px(128.))
                                            .flex_shrink_0()
                                            .items_center()
                                            .child(
                                                h_flex()
                                                    .px(px(8.))
                                                    .py(px(2.))
                                                    .gap(px(5.))
                                                    .rounded(px(999.))
                                                    .bg(bg)
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .size(px(5.))
                                                            .rounded(px(999.))
                                                            .bg(fg),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::SEMIBOLD,
                                                            )
                                                            .text_color(fg)
                                                            .whitespace_nowrap()
                                                            .child(entry.tag.clone()),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(13.))
                                            .line_height(px(19.))
                                            .text_color(palette.text_primary)
                                            .child(entry.message.clone()),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }

    fn render_elevation_dialog_overlay(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let dialog = self.state.elevation_dialog.as_ref()?;
        let card = match dialog {
            ElevationDialog::Confirm { action_label } => v_flex()
                .id("modal-elevation-confirm")
                .role(Role::Alert)
                .aria_label("需要管理员权限以控制移动热点")
                .test_support()
                .w(px(520.))
                .rounded(px(10.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.warning_border)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    v_flex()
                        .w_full()
                        .p(px(20.))
                        .gap(px(12.))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            Icon::new(LucideIcon::ShieldAlert)
                                                .size(px(18.))
                                                .text_color(palette.warning_fg)
                                                .flex_shrink_0(),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(15.))
                                                .font_weight(gpui_kit::FontWeight::BOLD)
                                                .text_color(palette.text_primary)
                                                .child("需要管理员权限以控制移动热点"),
                                        ),
                                )
                                .child(Self::render_status_badge(
                                    "elevation-confirm-badge",
                                    SemanticTone::Warning,
                                    "按需提权",
                                    palette,
                                )),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .px(px(12.))
                                .py(px(10.))
                                .gap(px(4.))
                                .rounded(px(8.))
                                .bg(palette.info_bg)
                                .border_1()
                                .border_color(palette.info_border)
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.info_fg)
                                        .child(format!("即将执行：{action_label}")),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(18.))
                                        .text_color(palette.text_secondary)
                                        .child("控制面板默认以普通用户权限运行；开启、关闭或重置受控移动热点需要访问隔离 HotspotTUN 网卡、安全重载 icssvc 并调用 Windows 移动热点接口。点击「确认提权」将释放单实例锁、触发系统 UAC 并重启为管理员实例，已运行的 App、Firefox 与核心不会中断。"),
                                ),
                        ),
                )
                .child(
                    // Pinned bottom footer outside scroll area (GL-02)
                    h_flex()
                        .w_full()
                        .px(px(20.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .bg(palette.surface_subtle)
                        .justify_end()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .child(
                            Self::build_button(
                                "btn-elevation-cancel",
                                "取消",
                                PanelBtnStyle::Secondary,
                                true,
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| this.dismiss_elevation_dialog(cx)),
                            )
                            .accessibility_id("modal.elevation.cancel"),
                        )
                        .child(
                            Self::build_button(
                                "btn-elevation-confirm",
                                "确认提权",
                                PanelBtnStyle::Primary,
                                true,
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| this.confirm_self_elevation(cx)),
                            )
                            .accessibility_id("modal.elevation.confirm"),
                        ),
                ),
            ElevationDialog::Failed {
                reason,
                lock_reacquired,
            } => {
                let guidance = if *lock_reacquired {
                    "当前控制台已重新持有单实例锁且所有基础功能不受影响。如需开启、关闭或重置移动热点，请关闭本窗口后，右键 Antigravity-Control.exe 选择「以管理员身份运行」。"
                } else {
                    "注意：当前控制台未能重新持有单实例锁（可能已有另一控制台实例正在运行）。请先关闭本窗口，确认无重复实例后再右键 Antigravity-Control.exe 选择「以管理员身份运行」。"
                };
                v_flex()
                    .id("modal-elevation-failed")
                    .role(Role::Alert)
                    .aria_label("未能完成管理员提权")
                    .test_support()
                    .w(px(520.))
                    .rounded(px(10.))
                    .bg(palette.surface)
                    .border_1()
                    .border_color(palette.danger_border)
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        v_flex()
                            .w_full()
                            .p(px(20.))
                            .gap(px(12.))
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                Icon::new(LucideIcon::TriangleAlert)
                                                    .size(px(18.))
                                                    .text_color(palette.danger_fg)
                                                    .flex_shrink_0(),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                                    .text_color(palette.text_primary)
                                                    .child("未能完成管理员提权"),
                                            ),
                                    )
                                    .child(Self::render_status_badge(
                                        "elevation-failed-badge",
                                        SemanticTone::Danger,
                                        "已安全回退",
                                        palette,
                                    )),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .px(px(12.))
                                    .py(px(10.))
                                    .gap(px(4.))
                                    .rounded(px(8.))
                                    .bg(palette.warning_bg)
                                    .border_1()
                                    .border_color(palette.warning_border)
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(palette.warning_fg)
                                            .child(reason.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("elevation-failed-guidance")
                                            .test_support()
                                            .text_size(px(12.))
                                            .line_height(px(18.))
                                            .text_color(palette.text_secondary)
                                            .child(guidance),
                                    ),
                            ),
                    )
                    .child(
                        // Pinned bottom footer outside scroll area (GL-02)
                        h_flex()
                            .w_full()
                            .px(px(20.))
                            .py(px(12.))
                            .border_t_1()
                            .border_color(palette.hairline)
                            .bg(palette.surface_subtle)
                            .justify_end()
                            .gap(px(8.))
                            .flex_shrink_0()
                            .child(
                                Self::build_button(
                                    "btn-elevation-failed-ok",
                                    "我知道了",
                                    PanelBtnStyle::Primary,
                                    true,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| this.dismiss_elevation_dialog(cx)),
                                )
                                .accessibility_id("modal.elevation.ok"),
                            ),
                    )
            }
        };

        Some(
            div()
                .id("elevation-modal-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.55))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.dismiss_elevation_dialog(cx)),
                )
                .child(card)
                .into_any_element(),
        )
    }

    fn render_profile_issue_alert_overlay(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        if !self.active_modules().firefox
            || !self.state.profile_issue_dialog_open
            || self.state.status.firefox_profile_issues.is_empty()
        {
            return None;
        }
        let mono = cx.theme().mono_font_family.clone();
        let root = self.root.as_deref();
        let issues = &self.state.status.firefox_profile_issues;
        let affects_selected =
            !self.state.status.firefox_selected_profile_valid || issues.iter().any(|i| i.selected);

        let card = v_flex()
            .id("modal-profile-issues")
            .role(Role::Alert)
            .aria_label("检测到 Firefox 配置目录异常")
            .test_support()
            .w(px(540.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.warning_border)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .w_full()
                    .p(px(20.))
                    .gap(px(12.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        Icon::new(LucideIcon::TriangleAlert)
                                            .size(px(18.))
                                            .text_color(palette.warning_fg)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(gpui_kit::FontWeight::BOLD)
                                            .text_color(palette.text_primary)
                                            .child("检测到 Firefox 配置目录异常"),
                                    ),
                            )
                            .child(Self::render_status_badge(
                                "profile-issues-modal-badge",
                                SemanticTone::Warning,
                                "非阻断提醒",
                                palette,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(palette.text_secondary)
                            .child("以下已登记配置目录在磁盘上已被挪动、删除或缺少项目归属标记："),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .max_h(px(210.))
                            .overflow_y_scrollbar()
                            .gap(px(6.))
                            .children(issues.iter().map(|issue| {
                                let rel_path = to_project_relative(&issue.path, root);
                                let title = if issue.selected {
                                    format!("{}（当前选中） · {}", issue.id, issue.code)
                                } else {
                                    format!("{} · {}", issue.id, issue.code)
                                };
                                let detail = if issue.message.is_empty() {
                                    format!("原路径：{rel_path}")
                                } else {
                                    format!("原路径：{rel_path} — {}", issue.message)
                                };
                                let item_key = SharedString::from(format!(
                                    "profile-issue-item-{}",
                                    issue.id
                                ));
                                v_flex()
                                    .id(item_key)
                                    .w_full()
                                    .px(px(12.))
                                    .py(px(9.))
                                    .gap(px(3.))
                                    .rounded(px(8.))
                                    .bg(palette.danger_bg)
                                    .border_1()
                                    .border_color(palette.danger_border)
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(palette.danger_fg)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_size(px(11.))
                                            .text_color(palette.text_secondary)
                                            .child(detail),
                                    )
                            })),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .px(px(12.))
                            .py(px(10.))
                            .gap(px(8.))
                            .rounded(px(8.))
                            .bg(palette.info_bg)
                            .border_1()
                            .border_color(palette.info_border)
                            .items_start()
                            .child(
                                div()
                                    .pt(px(2.))
                                    .child(
                                        Icon::new(LucideIcon::ShieldCheck)
                                            .size(px(15.))
                                            .text_color(palette.info_fg)
                                            .flex_shrink_0(),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(palette.info_fg)
                                            .child("不影响 Antigravity App 与专属核心启动运行"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .line_height(px(17.))
                                            .text_color(palette.text_secondary)
                                            .child(if affects_selected {
                                                "由于涉及当前选中配置，总览页已临时禁用「启动 Firefox」；可前往设置页重定向文件夹或删除记录。"
                                            } else {
                                                "当前选中的 Firefox 配置仍可正常使用；可随时前往设置页重定向或删除异常记录。"
                                            }),
                                    ),
                            ),
                    ),
            )
            .child(
                // Pinned bottom footer outside scroll area (GL-02)
                h_flex()
                    .w_full()
                    .px(px(20.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(palette.hairline)
                    .bg(palette.surface_subtle)
                    .justify_end()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(
                        Self::build_button(
                            "btn-profile-issues-later",
                            "稍后处理",
                            PanelBtnStyle::Ghost,
                            true,
                            palette,
                            cx,
                            cx.listener(|this, _, _, cx| this.dismiss_profile_issue_dialog(cx)),
                        )
                        .accessibility_id("modal.profile_issues.later"),
                    )
                    .child(
                        Self::build_button(
                            "btn-profile-issues-goto-settings",
                            "前往设置处理",
                            PanelBtnStyle::Primary,
                            true,
                            palette,
                            cx,
                            cx.listener(|this, _, window, cx| {
                                this.goto_firefox_profiles_settings(window, cx);
                            }),
                        )
                        .accessibility_id("modal.profile_issues.goto_settings"),
                    ),
            );

        Some(
            div()
                .id("profile-issues-modal-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.55))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.dismiss_profile_issue_dialog(cx)),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

fn tone_colors(tone: SemanticTone, palette: PanelPalette) -> (Hsla, Hsla, Hsla) {
    match tone {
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
        SemanticTone::Danger => (palette.danger_bg, palette.danger_border, palette.danger_fg),
        SemanticTone::Info => (
            palette.accent_soft,
            palette.info_border,
            palette.accent_text,
        ),
        SemanticTone::Neutral => (
            palette.surface_subtle,
            palette.border_default,
            palette.text_secondary,
        ),
    }
}

impl Render for ControlPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = PanelPalette::of(cx);
        let ui_font = cx.theme().font_family.clone();

        let workspace_content = match self.state.page {
            Page::Overview => self.render_overview_page(palette, cx).into_any_element(),
            Page::Connections => self.render_connections_page(palette, cx).into_any_element(),
            Page::Activity => self.render_activity_page(palette, cx).into_any_element(),
            Page::Usage => self.render_usage_page(palette, window, cx),
            Page::Settings => self.render_settings_page(palette, cx).into_any_element(),
        };
        let modal_overlay = self
            .render_elevation_dialog_overlay(palette, cx)
            .or_else(|| self.render_settings_modal_overlay(palette, cx))
            .or_else(|| self.render_profile_issue_alert_overlay(palette, cx));
        let close_notice = self
            .close_blocked_notice
            .as_ref()
            .filter(|_| {
                !self.state.can_close_window()
                    || self.settings.is_busy()
                    || self.usage.is_busy()
                    || self.components.is_mutating()
            })
            .cloned();

        let live_notice_text = if self.state.notice_error || self.state.busy {
            self.state.notice_text.clone()
        } else {
            String::new()
        };
        let panel_live_region = LiveRegion::new("panel-status-live", live_notice_text)
            .when(self.state.notice_error, |r| r.assertive())
            .absolute()
            .size_0()
            .overflow_hidden();

        v_flex()
            .relative()
            .size_full()
            .bg(palette.window_bg)
            .text_color(palette.text_primary)
            .font_family(ui_font)
            .child(panel_live_region)
            .child(self.render_title_bar(palette, cx))
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_sidebar(palette, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .px(px(22.))
                            .pt(px(14.))
                            .pb(px(14.))
                            .when_some(close_notice, |this, notice| {
                                this.child(
                                    h_flex()
                                        .id("close-blocked-banner")
                                        .role(Role::Alert)
                                        .aria_label(notice.clone())
                                        .test_support()
                                        .w_full()
                                        .mb(px(8.))
                                        .px(px(12.))
                                        .py(px(7.))
                                        .gap(px(8.))
                                        .rounded(px(6.))
                                        .bg(palette.warning_bg)
                                        .border_1()
                                        .border_color(palette.warning_border)
                                        .items_center()
                                        .flex_shrink_0()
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
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(palette.warning_fg)
                                                .child(notice),
                                        ),
                                )
                            })
                            .child(workspace_content),
                    ),
            )
            .when_some(modal_overlay, |this, overlay| this.child(overlay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_subtitle_adapts_to_enabled_modules() {
        let defaults = ag_settings::Modules::default();
        assert_eq!(
            ControlPanelView::overview_subtitle_for_modules(&defaults),
            "Antigravity、简体中文与专属代理"
        );
        let all_on = ag_settings::Modules {
            app: true,
            hotspot: true,
            firefox: true,
            langpack: true,
            usage: true,
        };
        assert_eq!(
            ControlPanelView::overview_subtitle_for_modules(&all_on),
            "Antigravity、简体中文、Firefox、受控热点与专属代理"
        );
        let minimal = ag_settings::Modules {
            app: true,
            hotspot: false,
            firefox: false,
            langpack: false,
            usage: false,
        };
        assert_eq!(
            ControlPanelView::overview_subtitle_for_modules(&minimal),
            "Antigravity与专属代理"
        );
        let pure_cli = ag_settings::Modules {
            app: false,
            hotspot: false,
            firefox: false,
            langpack: true,
            usage: true,
        };
        assert_eq!(
            ControlPanelView::overview_subtitle_for_modules(&pure_cli),
            "纯命令行模式与专属代理"
        );
    }
}
