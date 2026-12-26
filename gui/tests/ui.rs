use ag_settings::Settings;
use antigravity_panel::{
    backend::{Action, Event},
    elevation::InstanceLock,
    model::{Connection, ConnectionSnapshot, CoreStatus, Metadata, ProxyProfileSummary},
    panel::{
        ActionDispatcher, ControlPanelView, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH,
        MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
    },
    settings_state::{SettingsDispatcher, SettingsModal, SettingsTab, TargetPreset},
    state::{ElevationDialog, Page},
    theme::install_panel_theme,
};
use gpui_kit::{
    AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions,
    component::{ActiveTheme as _, ThemeMode},
    px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn sample_proxy_profiles() -> Vec<ProxyProfileSummary> {
    vec![
        ProxyProfileSummary {
            id: "main_exit".to_string(),
            name: "主线代理配置".to_string(),
            config: "proxy/main.yaml".to_string(),
            target_group: "PROXY".to_string(),
            exists: true,
            valid: true,
            selected: true,
            active: true,
            ..Default::default()
        },
        ProxyProfileSummary {
            id: "backup_node".to_string(),
            name: "备用节点配置".to_string(),
            config: "proxy/backup.yaml".to_string(),
            target_group: "PROXY".to_string(),
            exists: true,
            valid: true,
            selected: false,
            active: false,
            ..Default::default()
        },
    ]
}

fn sample_online_status(app_running: bool, firefox_running: bool) -> CoreStatus {
    CoreStatus {
        proxy_running: true,
        firefox_running,
        unrecorded_firefox: false,
        proxy_pid: 5908,
        firefox_pid: if firefox_running { 5678 } else { 0 },
        listeners_ready: true,
        api_ready: true,
        ports_occupied: false,
        unrecorded_proxy: false,
        app_running,
        unrecorded_app: false,
        app_pid: if app_running { 10520 } else { 0 },
        hook_loaded: app_running,
        app_components_ready: true,
        langpack_running: app_running,
        langpack_ready: app_running,
        langpack_targets: if app_running { 2 } else { 0 },
        saved_proxy_profile_id: "main_exit".to_string(),
        saved_proxy_profile_name: "主线代理配置".to_string(),
        active_proxy_profile_id: "main_exit".to_string(),
        active_proxy_profile_name: "主线代理配置".to_string(),
        proxy_profile_valid: true,
        proxy_profile_matches_selection: true,
        active_route_known: true,
        proxy_profiles: sample_proxy_profiles(),
        is_admin: true,
        hotspot_passphrase_configured: true,
        hotspot_max_clients: 8,
        ..CoreStatus::default()
    }
}

fn sample_connections_snapshot() -> ConnectionSnapshot {
    ConnectionSnapshot {
        download_total: 428_600_000,
        upload_total: 23_700_000,
        memory: Some(38_500_000),
        connections: Some(vec![
            Connection {
                metadata: Metadata {
                    network: "tcp".to_string(),
                    host: "generativelanguage.googleapis.com".to_string(),
                    destination_ip: String::new(),
                    destination_port: "443".to_string(),
                },
                upload: 1_800_000,
                download: 248_400_000,
                rule: "DOMAIN-SUFFIX,googleapis.com".to_string(),
                chains: vec!["MAIN-EXIT".to_string()],
            },
            Connection {
                metadata: Metadata {
                    network: "tcp".to_string(),
                    host: "mcp.figma.com".to_string(),
                    destination_ip: String::new(),
                    destination_port: "443".to_string(),
                },
                upload: 428_000,
                download: 31_500_000,
                rule: "DOMAIN-SUFFIX,figma.com".to_string(),
                chains: vec!["MAIN-EXIT".to_string()],
            },
            Connection {
                metadata: Metadata {
                    network: "udp".to_string(),
                    host: "dns.google".to_string(),
                    destination_ip: String::new(),
                    destination_port: "443".to_string(),
                },
                upload: 8_400,
                download: 96_000,
                rule: "IP-CIDR,8.8.8.8/32".to_string(),
                chains: vec!["MAIN-EXIT".to_string()],
            },
        ]),
    }
}

fn finish_open_window<V: 'static, E: std::fmt::Debug + 'static>(
    cx: &mut TestAppContext,
    opening: gpui_kit::Task<Result<(gpui_kit::AnyWindowHandle, Entity<V>), E>>,
    label: &str,
) -> (gpui_kit::AnyWindowHandle, Entity<V>) {
    cx.run_until_parked();
    cx.foreground_executor.block_test(opening).expect(label)
}

fn open_test_panel(
    cx: &mut TestAppContext,
) -> (
    gpui_kit::AnyWindowHandle,
    Entity<ControlPanelView>,
    Arc<Mutex<Vec<Action>>>,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Dark, cx);
    });
    let dispatched = Arc::new(Mutex::new(Vec::<Action>::new()));
    let dispatched_clone = dispatched.clone();
    let dispatcher: ActionDispatcher = Arc::new(move |action| {
        dispatched_clone.lock().unwrap().push(action);
        Ok(())
    });

    let opening = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
                ))),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| ControlPanelView::new(None, dispatcher, None, window, cx))
            },
        )
    });
    let (handle, view) = finish_open_window(cx, opening, "open headless ControlPanelView window");
    (handle, view, dispatched)
}

#[gpui_kit::test]
fn theme_switcher_toggles_between_dark_and_light(cx: &mut TestAppContext) {
    let (handle, _view, _dispatched) = open_test_panel(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(cx.theme().mode, ThemeMode::Dark);

        window.click("theme-light", cx);
        assert_eq!(cx.theme().mode, ThemeMode::Light);

        window.click("theme-dark", cx);
        assert_eq!(cx.theme().mode, ThemeMode::Dark);
    })
    .unwrap();
}

fn all_modules_enabled() -> ag_settings::Modules {
    ag_settings::Modules {
        app: true,
        hotspot: true,
        firefox: true,
        langpack: true,
        usage: true,
    }
}

fn settings_with_all_modules() -> Settings {
    Settings {
        modules: all_modules_enabled(),
        ..Default::default()
    }
}

#[gpui_kit::test]
fn proxy_profile_single_selector_draft_and_one_screen_1180x840_geometry(cx: &mut TestAppContext) {
    let (handle, view, dispatched) = open_test_panel(cx);

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.set_modules_for_test(all_modules_enabled(), cx);
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
            panel.apply_event(
                Event::Metrics(Ok(sample_connections_snapshot())),
                window,
                cx,
            );
        });
        window.render_frame(cx);

        // Online & synchronized: inline alert stays hidden and full 5-row overview fits in 1180x840.
        assert!(window.try_find("inline-alert").is_none());
        assert_eq!(
            window.find("proxy-profile-status-badge").label(),
            Some("已保存与当前运行一致")
        );
        let metric_card = window.find("metric-down").bounds();
        let metric_detail = window.find("metric-down-detail").bounds();
        assert!(metric_detail.size.height >= px(16.));
        assert!(metric_detail.bottom() <= metric_card.bottom() - px(8.));
        let proxy_bounds = window.find("proxy-profile-card").bounds();
        let services_bounds = window.find("services-card").bounds();
        let chart_bounds = window.find("traffic-chart-card").bounds();
        assert!(proxy_bounds.bottom() <= services_bounds.top());
        assert!(services_bounds.bottom() <= chart_bounds.top());
        assert!(chart_bounds.size.height >= px(132.));
        assert!(
            chart_bounds.bottom() <= px(DEFAULT_WINDOW_HEIGHT),
            "overview must fit completely inside 1180x840 without vertical clipping"
        );
        assert!(window.try_find("btn-start-hotspot").is_some());
        assert!(window.try_find("hotspot-mode-badge").is_some());

        // Edit single proxy profile draft to backup_node.
        view.update(cx, |panel, cx| {
            panel.set_draft_proxy_profile_for_test(Some("backup_node".to_string()), window, cx);
        });
        window.render_frame(cx);

        assert!(window.try_find("inline-alert").is_some());
        assert_eq!(
            window.find("proxy-profile-status-badge").label(),
            Some("有未应用的变更")
        );

        // Starting App or Firefox must be blocked while draft is unapplied.
        window.click("btn-start-app", cx);
        window.click("btn-start-firefox", cx);
        assert!(dispatched.lock().unwrap().is_empty());

        // Background status poll must preserve the unapplied draft.
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(
            view.read(cx)
                .panel_state()
                .draft_proxy_profile_id
                .as_deref(),
            Some("backup_node")
        );
        assert!(view.read(cx).panel_state().proxy_profile_dirty());

        // Clicking "应用配置" commits Action::SelectProxyProfile("backup_node").
        window.click("btn-apply-proxy-profile", cx);
    })
    .unwrap();

    let actions = dispatched.lock().unwrap().clone();
    assert_eq!(
        actions,
        vec![Action::SelectProxyProfile("backup_node".to_string())]
    );
}

#[gpui_kit::test]
fn running_app_or_firefox_disables_proxy_profile_edit_and_core_stop(cx: &mut TestAppContext) {
    let (handle, view, dispatched) = open_test_panel(cx);

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(true, true))),
                window,
                cx,
            );
        });
        window.render_frame(cx);

        assert!(!view.read(cx).panel_state().proxy_profile_editable());
        assert!(!view.read(cx).panel_state().can_stop_proxy());
        assert!(view.read(cx).panel_state().can_stop_app());

        // Disabled apply & stop core must reject clicks.
        window.click("btn-apply-proxy-profile", cx);
        window.click("btn-stop-proxy", cx);
        assert!(dispatched.lock().unwrap().is_empty());

        // Enabled stop app dispatches Action::StopApp.
        window.click("btn-stop-app", cx);
        assert_eq!(*dispatched.lock().unwrap(), vec![Action::StopApp]);

        // Unrecorded App must disable StopApp and StopAll.
        dispatched.lock().unwrap().clear();
        let mut unrecorded = sample_online_status(true, false);
        unrecorded.unrecorded_app = true;
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Finished {
                    message: "完成".to_string(),
                    error: false,
                    admin_required: false,
                },
                window,
                cx,
            );
            panel.apply_event(Event::Status(Ok(unrecorded)), window, cx);
        });
        window.render_frame(cx);

        window.click("btn-stop-app", cx);
        window.click("btn-stop-all", cx);
        assert!(dispatched.lock().unwrap().is_empty());
    })
    .unwrap();
}

#[gpui_kit::test]
fn navigation_and_connections_search_and_protocol_filtering(cx: &mut TestAppContext) {
    let (handle, view, _dispatched) = open_test_panel(cx);

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
            panel.apply_event(
                Event::Metrics(Ok(sample_connections_snapshot())),
                window,
                cx,
            );
        });
        window.render_frame(cx);

        // Switch to Active Connections page.
        window.click("nav-connections", cx);
        assert_eq!(view.read(cx).panel_state().page, Page::Connections);
        assert_eq!(view.read(cx).connections_row_count(cx), 3);

        // Filter by UDP.
        window.click("filter-udp", cx);
        assert_eq!(view.read(cx).connections_row_count(cx), 1);

        // Filter by TCP.
        window.click("filter-tcp", cx);
        assert_eq!(view.read(cx).connections_row_count(cx), 2);

        // Reset to All and search by domain keyword.
        window.click("filter-all", cx);
        assert_eq!(view.read(cx).connections_row_count(cx), 3);

        window.click("connections-search", cx);
        window.input("figma", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(view.read(cx).connections_row_count(cx), 1);

        // Switch to Activity Log page and back to Overview.
        window.click("nav-activity", cx);
        assert_eq!(view.read(cx).panel_state().page, Page::Activity);

        window.click("nav-overview", cx);
        assert_eq!(view.read(cx).panel_state().page, Page::Overview);
    })
    .unwrap();
}

#[gpui_kit::test]
fn activity_page_copies_and_clears_session_entries(cx: &mut TestAppContext) {
    let (handle, view, _dispatched) = open_test_panel(cx);

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Finished {
                    message: "配置与 HTTPS 检查通过 · 出口 203.0.113.10".to_string(),
                    error: false,
                    admin_required: false,
                },
                window,
                cx,
            );
        });
        window.render_frame(cx);

        window.click("nav-activity", cx);
        assert_eq!(view.read(cx).panel_state().activity.len(), 2);

        window.click("btn-copy-log", cx);
        let clip = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        assert!(clip.contains("203.0.113.10"));

        window.click("btn-clear-log", cx);
        assert!(view.read(cx).panel_state().activity.is_empty());
        assert!(window.try_find("activity-empty").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn busy_action_blocks_window_close_until_finished(cx: &mut TestAppContext) {
    let (handle, view, dispatched) = open_test_panel(cx);

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
        });
        window.render_frame(cx);

        window.click("btn-verify", cx);
        assert_eq!(*dispatched.lock().unwrap(), vec![Action::Verify]);
        assert!(view.read(cx).panel_state().busy);

        let allowed_while_busy = view.update(cx, |panel, cx| panel.handle_close_request(cx));
        assert!(!allowed_while_busy);

        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Finished {
                    message: "配置与 HTTPS 检查通过".to_string(),
                    error: false,
                    admin_required: false,
                },
                window,
                cx,
            );
        });
        let allowed_after_done = view.update(cx, |panel, cx| panel.handle_close_request(cx));
        assert!(allowed_after_done);
    })
    .unwrap();
}

type RecordedSettingsCall = (String, Value);

fn open_test_panel_with_settings(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
    handler: impl Fn(&str, Value) -> Result<Value, String> + Send + Sync + 'static,
) -> (
    gpui_kit::AnyWindowHandle,
    Entity<ControlPanelView>,
    Arc<Mutex<Vec<RecordedSettingsCall>>>,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Dark, cx);
    });
    let dispatcher: ActionDispatcher = Arc::new(|_| Ok(()));
    let calls = Arc::new(Mutex::new(Vec::<RecordedSettingsCall>::new()));
    let calls_clone = calls.clone();
    let settings_dispatcher: SettingsDispatcher = Arc::new(move |action, payload| {
        calls_clone
            .lock()
            .unwrap()
            .push((action.to_string(), payload.clone()));
        handler(action, payload)
    });

    let opening = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(width), px(height)),
                ))),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    ControlPanelView::new_with_settings(
                        None,
                        dispatcher,
                        settings_dispatcher,
                        None,
                        window,
                        cx,
                    )
                })
            },
        )
    });
    let (handle, view) = finish_open_window(
        cx,
        opening,
        "open headless Settings ControlPanelView window",
    );
    (handle, view, calls)
}

#[gpui_kit::test]
fn settings_navigation_loads_all_tabs_and_fits_min_width(cx: &mut TestAppContext) {
    let settings = settings_with_all_modules();
    let settings_clone = settings.clone();
    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        MIN_WINDOW_WIDTH,
        MIN_WINDOW_HEIGHT,
        move |action, _payload| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "message": "ok",
                "data": {
                    "requested": { "settings": settings_clone, "revision": "abcdef0123456789" },
                    "effective": settings_clone,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({
                "ok": true,
                "data": [
                    { "id": "default", "name": "默认配置", "path": "firefox/profile", "selected": true, "running": false }
                ]
            })),
            "ValidateSettings" => {
                Ok(json!({ "ok": true, "message": "Settings are valid.", "data": {} }))
            }
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
        assert_eq!(view.read(cx).panel_state().page, Page::Settings);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(view.read(cx).settings_state().loaded);
        assert!(!view.read(cx).settings_state().lifecycle_expanded);
        assert!(!view.read(cx).settings_state().langpack_expanded);

        // Expand low-frequency lifecycle accordion.
        window.click("accordion-lifecycle-timeouts", cx);
        assert!(view.read(cx).settings_state().lifecycle_expanded);

        // Walk all 7 tabs at 1040x840 min width.
        for tab in SettingsTab::ALL {
            window.click(tab.id(), cx);
            window.render_frame(cx);
            assert_eq!(view.read(cx).settings_state().active_tab, tab);
        }

        // Validate button triggers ValidateSettings.
        window.click("btn-settings-validate", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let recorded = calls.lock().unwrap();
    assert!(recorded.iter().any(|(a, _)| a == "GetSettings"));
    assert!(recorded.iter().any(|(a, _)| a == "GetIntegrity"));
    assert!(recorded.iter().any(|(a, _)| a == "ListProfiles"));
    assert!(recorded.iter().any(|(a, _)| a == "ValidateSettings"));
}

#[gpui_kit::test]
fn b12_portable_shell_allowlist_validates_and_saves_without_restart(cx: &mut TestAppContext) {
    let mut settings = Settings::default();
    let (handle, view, calls) = open_test_panel_with_settings(cx, 1180., 1800., {
        let persisted = Mutex::new(settings.clone());
        move |action, payload| {
            let mut settings = persisted.lock().unwrap();
            match action {
                "GetSettings" => Ok(json!({"ok": true, "data": {
                    "requested": {"settings": *settings, "revision": "portable-fixture"},
                    "effective": *settings,
                    "pending_restart": false,
                }})),
                "UpdateSettings" => {
                    match payload["key"].as_str().unwrap() {
                        "portable.restore_shell_host_home" => {
                            settings.portable.restore_shell_host_home =
                                payload["value"].as_bool().unwrap();
                        }
                        "portable.host_dir_links" => {
                            settings.portable.host_dir_links =
                                serde_json::from_value(payload["value"].clone()).unwrap();
                        }
                        key => panic!("unexpected write: {key}"),
                    }
                    Ok(json!({"ok": true, "data": {"pending_restart": false}}))
                }
                _ => Ok(json!({"ok": true, "data": []})),
            }
        }
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("switch-portable-restore-shell-host-home")
                .is_some()
        );
        let id = gpui_kit::SharedString::from(antigravity_panel::settings_view::field_dom_id(
            "portable.host_dir_links",
        ));
        assert!(window.try_find(id).is_some());
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("portable.host_dir_links", r#"[".ssh"]"#.into(), cx);
            panel.save_settings_changes(window, cx);
        });
        let state = view.read(cx).settings_state();
        assert!(state.field_errors.contains_key("portable.host_dir_links"));
        assert_eq!(state.draft.portable_host_dir_links, r#"[".ssh"]"#);
    })
    .unwrap();
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(action, _)| action == "UpdateSettings")
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("switch-portable-restore-shell-host-home", cx);
        assert!(
            view.read(cx)
                .settings_state()
                .draft
                .portable_restore_shell_host_home
        );
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed(
                "portable.host_dir_links",
                r#"[".dev-tools","WorkCache"]"#.into(),
                cx,
            );
            panel.save_settings_changes(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let state = view.read(cx).settings_state();
        assert!(!state.pending_restart);
        assert!(state.pending_edits().is_empty());
        settings = state.effective.clone().unwrap();
    });
    assert!(settings.portable.restore_shell_host_home);
    assert_eq!(
        settings.portable.host_dir_links,
        [".dev-tools", "WorkCache"]
    );
    let calls = calls.lock().unwrap();
    let writes = calls
        .iter()
        .filter(|(action, _)| action == "UpdateSettings")
        .map(|(_, payload)| payload)
        .collect::<Vec<_>>();
    assert_eq!(
        writes,
        [
            &json!({"key": "portable.restore_shell_host_home", "value": true}),
            &json!({"key": "portable.host_dir_links", "value": [".dev-tools", "WorkCache"]}),
        ]
    );
}

#[gpui_kit::test]
fn settings_sequential_save_handles_partial_failure_and_retains_failed_draft(
    cx: &mut TestAppContext,
) {
    let mut initial = settings_with_all_modules();
    initial.lifecycle.default_targets = vec!["app".into(), "firefox".into()];
    let disk = Arc::new(Mutex::new(initial));
    let disk_clone = disk.clone();
    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| {
            let mut s = disk_clone.lock().unwrap();
            match action {
                "GetSettings" => Ok(json!({
                    "ok": true,
                    "data": {
                        "requested": { "settings": *s, "revision": "rev111122223333" },
                        "effective": *s,
                        "error": null,
                        "pending_restart": false
                    }
                })),
                "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
                "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
                "UpdateSettings" => {
                    let key = payload["key"].as_str().unwrap_or_default();
                    if key == "lifecycle.default_targets" {
                        s.lifecycle.default_targets = vec!["app".into()];
                        Ok(json!({ "ok": true, "data": { "pending_restart": false } }))
                    } else if key == "proxy.app_port" {
                        Ok(json!({
                            "ok": false,
                            "message": "三个端口须互不相同且在 1024–65535。",
                            "error": {
                                "code": "CONFIG_INVALID",
                                "field": "proxy.app_port",
                                "message": "端口与 proxy.firefox_port 冲突",
                                "suggestion": "请改为 7993 等未占用端口"
                            }
                        }))
                    } else {
                        Ok(json!({ "ok": true, "data": { "pending_restart": false } }))
                    }
                }
                _ => Ok(json!({ "ok": true, "data": {} })),
            }
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Edit target preset -> AppOnly, and set conflicting app_port = 7990.
        window.click(TargetPreset::AppOnly.id(), cx);
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("proxy.app_port", "7990".into(), cx);
        });
        window.render_frame(cx);
        assert!(view.read(cx).settings_state().is_dirty());
        assert!(window.try_find("settings-sticky-bar").is_some());

        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let st = view.read(cx).settings_state();
        // Succeeded field persisted on disk & synced; failed draft preserved with field error.
        assert_eq!(st.draft.default_targets, TargetPreset::AppOnly);
        assert_eq!(st.baseline.default_targets, TargetPreset::AppOnly);
        assert_eq!(st.draft.app_port, "7990");
        assert_eq!(st.baseline.app_port, "7991");
        assert!(st.field_errors.contains_key("proxy.app_port"));
        assert!(window.try_find("settings-action-banner").is_some());

        // Reset draft restores original value and clears error.
        window.click("btn-settings-reset-draft", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).settings_state().draft.app_port, "7991");
        assert!(!view.read(cx).settings_state().is_dirty());
    })
    .unwrap();

    let updates: Vec<String> = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, _)| a == "UpdateSettings")
        .map(|(_, p)| p["key"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        updates,
        vec![
            "lifecycle.default_targets".to_string(),
            "proxy.app_port".to_string()
        ]
    );
}

#[gpui_kit::test]
fn settings_corrupted_config_locks_save_and_shows_effective_snapshot(cx: &mut TestAppContext) {
    let eff = Settings::default();
    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, _| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": null,
                    "effective": eff,
                    "error": {
                        "code": "CONFIG_PARSE",
                        "field": "config.toml",
                        "message": "TOML 语法错误，约第 14 行",
                        "suggestion": "修复 config.toml 后重载"
                    },
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(view.read(cx).settings_state().is_corrupted());
        assert!(!view.read(cx).settings_state().can_save());
        assert!(view.read(cx).settings_state().can_reload());
        assert!(window.try_find("settings-corrupted-alert").is_some());
        assert!(window.try_find("settings-corrupted-safe-note").is_some());

        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(a, _)| a == "UpdateSettings")
    );
}

#[gpui_kit::test]
fn settings_integrity_warn_nonblocking_and_trust_modal_commits(cx: &mut TestAppContext) {
    let settings = Settings::default();
    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, _| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev99990000" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({
                "ok": true,
                "data": [
                    {
                        "path": "proxy/config.yaml",
                        "scope": "routes",
                        "mode": "warn",
                        "missing": false,
                        "changed": true,
                        "recorded_sha256": "a1b2c3d4e5f60718293a4b5c9f0e",
                        "current_sha256": "e5f6a7b8c9d01122334455661234"
                    }
                ]
            })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
            "TrustFiles" => Ok(json!({ "ok": true, "message": "trusted", "data": {} })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(SettingsTab::Integrity.id(), cx);
        window.render_frame(cx);
        assert!(window.try_find("integrity-warn-banner").is_some());
        assert!(view.read(cx).settings_state().can_trust());

        // Trust routes directly triggers TrustFiles with scope=routes.
        window.click("btn-trust-routes", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let trust_calls: Vec<Value> = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, _)| a == "TrustFiles")
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(trust_calls, vec![json!({ "scope": "routes" })]);
}

#[gpui_kit::test]
fn settings_firefox_profiles_guard_and_create_register_modals(cx: &mut TestAppContext) {
    let settings = settings_with_all_modules();
    let profiles_state = Arc::new(Mutex::new(vec![
        json!({ "id": "default", "name": "默认配置", "path": "data/firefox-profiles/default", "selected": true, "running": true }),
        json!({ "id": "work-b", "name": "工作环境 B", "path": "data/firefox-profiles/work-b", "selected": false, "running": false }),
    ]));
    let profiles_clone = profiles_state.clone();
    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "revff112233" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": *profiles_clone.lock().unwrap() })),
            "SelectProfile" => {
                let id = payload["id"].as_str().unwrap_or_default();
                let mut list = profiles_clone.lock().unwrap();
                for item in list.iter_mut() {
                    item["selected"] = json!(item["id"].as_str() == Some(id));
                }
                Ok(json!({ "ok": true, "data": *list }))
            }
            "CreateProfile" => {
                let mut list = profiles_clone.lock().unwrap();
                list.push(json!({
                    "id": payload["id"],
                    "name": payload["name"],
                    "path": "data/firefox-profiles/work-c",
                    "selected": false,
                    "running": false
                }));
                Ok(json!({ "ok": true, "data": *list }))
            }
            "RegisterProfile" => Ok(json!({
                "ok": false,
                "message": "外部路径被拒绝",
                "error": {
                    "code": "PROFILE_NOT_OWNED",
                    "field": "path",
                    "message": "仅允许项目目录内的空白或受管目录",
                    "suggestion": "请改为 data/firefox-profiles/ 下的目录"
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, true))),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(SettingsTab::FirefoxProfiles.id(), cx);
        window.render_frame(cx);
        assert!(window.try_find("firefox-in-use-alert").is_some());

        // Switching while Firefox is running must be blocked.
        window.click("btn-select-profile-work-b", cx);
        window.click("btn-create-profile", cx);
        assert!(window.try_find("modal-create-profile").is_none());
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(a, _)| a == "SelectProfile")
    );

    // Stop Firefox -> switching & Create/Register modals become enabled.
    {
        let mut list = profiles_state.lock().unwrap();
        list[0]["running"] = json!(false);
    }
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
        });
        window.click("btn-settings-reload", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("firefox-in-use-alert").is_none());
        window.click("btn-select-profile-work-b", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let selected = view
            .read(cx)
            .settings_state()
            .profiles
            .iter()
            .find(|p| p.id == "work-b")
            .unwrap()
            .selected;
        assert!(selected);
        assert_eq!(
            view.read(cx).panel_state().status.firefox_selected_profile,
            "work-b"
        );

        // Open CreateProfile modal and submit a new blank profile.
        window.click("btn-create-profile", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-create-profile").is_some());
        window.click("modal-input-profile-id", cx);
        window.input("work-c", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-modal-create-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Created profile must NOT auto-select.
        assert!(window.try_find("modal-create-profile").is_none());
        let work_c = view
            .read(cx)
            .settings_state()
            .profiles
            .iter()
            .find(|p| p.id == "work-c")
            .expect("work-c added");
        assert!(!work_c.selected);

        // Open RegisterProfile modal and verify PROFILE_NOT_OWNED error renders inline.
        window.click("btn-register-profile", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-register-profile").is_some());
        window.click("modal-input-profile-id", cx);
        window.input("ext-a", cx);
        window.click("modal-input-profile-path", cx);
        window.input("../outside", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-modal-register-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-register-error").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_transport_error_preserves_draft_and_integrity_modal_handles_trust_changed(
    cx: &mut TestAppContext,
) {
    let settings = Settings::default();
    let (handle, view, _calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, _| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-trans-01" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({
                "ok": true,
                "data": [
                    {
                        "path": "proxy/config.yaml",
                        "scope": "routes",
                        "mode": "warn",
                        "missing": false,
                        "changed": true,
                        "recorded_sha256": "1111222233334444",
                        "current_sha256": "5555666677778888"
                    }
                ]
            })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
            "UpdateSettings" => Err("控制操作超时，请刷新状态".into()),
            "TrustFiles" => Ok(json!({
                "ok": false,
                "message": "A file changed during validation.",
                "error": {
                    "code": "TRUST_CHANGED",
                    "field": "proxy/config.yaml",
                    "message": "校验期间文件再次变化，未登记信任",
                    "suggestion": "请重新扫描后重试"
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Edit metrics interval and hit save -> transport Err(String) must preserve draft.
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("monitor.metrics_interval_ms", "2500".into(), cx);
        });
        window.render_frame(cx);
        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings_state().draft.metrics_interval_ms,
            "2500"
        );
        assert!(window.try_find("settings-action-banner").is_some());

        // Open integrity detail modal and trigger TRUST_CHANGED inside modal.
        window.click(SettingsTab::Integrity.id(), cx);
        window.render_frame(cx);
        let file = view.read(cx).settings_state().integrity_files[0].clone();
        view.update(cx, |panel, cx| {
            panel.open_integrity_detail_modal(file, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("modal-integrity-detail").is_some());
        window.click("btn-modal-trust-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-integrity-error").is_some());
        window.click("btn-modal-cancel", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-integrity-detail").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_pending_restart_and_effective_refresh_after_core_restart(cx: &mut TestAppContext) {
    struct MockBackendState {
        requested: Settings,
        effective: Settings,
        pending_restart: bool,
    }
    let state = Arc::new(Mutex::new(MockBackendState {
        requested: Settings::default(),
        effective: Settings::default(),
        pending_restart: false,
    }));
    let state_clone = state.clone();

    let (handle, view, _calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| {
            let mut s = state_clone.lock().unwrap();
            match action {
                "GetSettings" => Ok(json!({
                    "ok": true,
                    "data": {
                        "requested": { "settings": s.requested, "revision": "rev-restart-1" },
                        "effective": s.effective,
                        "error": null,
                        "pending_restart": s.pending_restart
                    }
                })),
                "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
                "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
                "UpdateSettings" => {
                    if payload["key"].as_str() == Some("proxy.firefox_port") {
                        s.requested.proxy.firefox_port =
                            payload["value"].as_u64().unwrap_or(7990) as u16;
                        s.pending_restart = true;
                    }
                    Ok(json!({
                        "ok": true,
                        "data": { "pending_restart": s.pending_restart }
                    }))
                }
                _ => Ok(json!({ "ok": true, "data": {} })),
            }
        },
    );

    // 1. Online core, enter Settings, change firefox_port -> 7995 and save.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("proxy.firefox_port", "7995".into(), cx);
        });
        window.render_frame(cx);
        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("settings-pending-restart-alert").is_some());
        assert_eq!(
            window.find("summary-restart-badge").label(),
            Some("有待重启项")
        );

        // Leave another unrelated unsaved draft before switching back to Overview.
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("monitor.metrics_interval_ms", "1500".into(), cx);
        });
        window.click("nav-overview", cx);
        assert_eq!(view.read(cx).panel_state().page, Page::Overview);
    })
    .unwrap();

    // 2. Simulate core restart taking the new port into effective snapshot.
    {
        let mut s = state.lock().unwrap();
        s.effective.proxy.firefox_port = 7995;
        s.pending_restart = false;
    }
    cx.update_window(handle, |_, window, cx| {
        let mut restarted = sample_online_status(false, false);
        restarted.proxy_pid = 9999;
        restarted.settings_pending_restart = false;
        view.update(cx, |panel, cx| {
            panel.apply_event(Event::Status(Ok(restarted)), window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    // 3. Return to Settings: pending_restart alert & badge cleared, effective updated, draft preserved.
    cx.update_window(handle, |_, window, cx| {
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("settings-pending-restart-alert").is_none());
        assert_eq!(
            window.find("summary-restart-badge").label(),
            Some("无待重启项")
        );
        let st = view.read(cx).settings_state();
        assert!(!st.effective_pending_restart(&view.read(cx).panel_state().status));
        assert_eq!(st.effective.as_ref().unwrap().proxy.firefox_port, 7995);
        assert_eq!(st.draft.metrics_interval_ms, "1500");
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_busy_blocks_close_with_visible_banner_guards_chips_and_reload_clears_banner(
    cx: &mut TestAppContext,
) {
    let settings = Settings::default();
    let (handle, view, _calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, _| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-busy-01" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
            "ValidateSettings" => Ok(json!({ "ok": true, "message": "valid", "data": {} })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Validate populates banner, then full reload clears stale banner.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-settings-validate", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("settings-action-banner").is_some());
        window.click("btn-settings-reload", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("settings-action-banner").is_none());

        // Enter busy state on Settings.
        view.update(cx, |panel, cx| {
            panel.set_settings_loading_for_test(true, cx);
        });
        window.render_frame(cx);

        // TargetPreset chip must ignore clicks while busy.
        let before_preset = view.read(cx).settings_state().draft.default_targets;
        window.click(TargetPreset::CoreOnly.id(), cx);
        assert_eq!(
            view.read(cx).settings_state().draft.default_targets,
            before_preset
        );

        // IntegrityMode chip must ignore clicks while busy.
        window.click(SettingsTab::Integrity.id(), cx);
        window.render_frame(cx);
        let before_mode = view.read(cx).settings_state().draft.integrity_routes;
        window.click("integrity-routes-strict", cx);
        assert_eq!(
            view.read(cx).settings_state().draft.integrity_routes,
            before_mode
        );

        // Window close while settings.is_busy() must be blocked with visible alert on both Settings & Overview.
        let allowed_while_busy = view.update(cx, |panel, cx| panel.handle_close_request(cx));
        assert!(!allowed_while_busy);
        window.render_frame(cx);
        assert!(window.try_find("close-blocked-banner").is_some());

        window.click("nav-overview", cx);
        window.render_frame(cx);
        assert!(window.try_find("close-blocked-banner").is_some());

        // Clearing busy hides the close-blocked banner and permits closing.
        view.update(cx, |panel, cx| {
            panel.set_settings_loading_for_test(false, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("close-blocked-banner").is_none());
        let allowed_after_done = view.update(cx, |panel, cx| panel.handle_close_request(cx));
        assert!(allowed_after_done);
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_firefox_profile_rename_validation_guard_submit_and_error(cx: &mut TestAppContext) {
    let settings = Arc::new(Mutex::new(settings_with_all_modules()));
    let settings_clone = settings.clone();
    let profiles_state = Arc::new(Mutex::new(vec![
        json!({ "id": "default", "name": "默认配置", "path": "data/firefox-profiles/default", "selected": false, "running": false }),
        json!({ "id": "work-b", "name": "work-b", "path": "data/firefox-profiles/work-b", "selected": true, "running": true }),
        json!({ "id": "work-c", "name": "work-c", "path": "data/firefox-profiles/work-c", "selected": false, "running": false }),
    ]));
    let profiles_clone = profiles_state.clone();

    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| match action {
            "GetSettings" => {
                let s = settings_clone.lock().unwrap().clone();
                Ok(json!({
                    "ok": true,
                    "data": {
                        "requested": { "settings": s, "revision": "rev-rename-01" },
                        "effective": s,
                        "error": null,
                        "pending_restart": false
                    }
                }))
            }
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": *profiles_clone.lock().unwrap() })),
            "RenameProfile" => {
                let obj = payload.as_object().expect("RenameProfile payload object");
                assert_eq!(obj.len(), 2, "payload must contain only id and new_name");
                let old_id = obj.get("id").and_then(Value::as_str).unwrap_or_default();
                let new_name = obj
                    .get("new_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if new_name == "work_err" {
                    return Ok(json!({
                        "ok": false,
                        "message": "The destination directory already exists.",
                        "error": {
                            "code": "PROFILE_EXISTS",
                            "field": "new_name",
                            "message": "目标文件夹已存在",
                            "suggestion": "请更换未占用的目录名"
                        }
                    }));
                }
                let mut list = profiles_clone.lock().unwrap();
                for item in list.iter_mut() {
                    if item["id"].as_str() == Some(old_id) {
                        item["id"] = json!(new_name);
                        item["name"] = json!(new_name);
                        item["path"] = json!(format!("data/firefox-profiles/{new_name}"));
                    }
                }
                let mut st = sample_online_status(false, false);
                st.firefox_selected_profile = new_name.to_string();
                st.firefox_selected_path = format!("data/firefox-profiles/{new_name}");
                st.firefox_selected_profile_valid = true;
                st.firefox_profile_issues = Vec::new();
                Ok(json!({
                    "ok": true,
                    "message": "renamed",
                    "data": *list,
                    "status": st
                }))
            }
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    // 1. While Firefox is running, Rename must be blocked.
    cx.update_window(handle, |_, window, cx| {
        let mut running = sample_online_status(false, true);
        running.firefox_selected_profile = "work-b".into();
        running.firefox_running_profile = "work-b".into();
        view.update(cx, |panel, cx| {
            panel.apply_event(Event::Status(Ok(running)), window, cx);
        });
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(SettingsTab::FirefoxProfiles.id(), cx);
        window.render_frame(cx);
        assert!(window.try_find("firefox-in-use-alert").is_some());
        window.click("btn-rename-profile-work-b", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-rename-profile").is_none());
    })
    .unwrap();

    // 2. Stop Firefox & reload: default stays protected, work-b opens rename modal.
    {
        let mut list = profiles_state.lock().unwrap();
        list[1]["running"] = json!(false);
    }
    cx.update_window(handle, |_, window, cx| {
        let mut stopped = sample_online_status(false, false);
        stopped.firefox_selected_profile = "work-b".into();
        view.update(cx, |panel, cx| {
            panel.set_modules_for_test(all_modules_enabled(), cx);
            panel.apply_event(Event::Status(Ok(stopped)), window, cx);
        });
        window.click("btn-settings-reload", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // v0.5.0: default profile is no longer protected and can open the rename modal.
        window.click("btn-rename-profile-default", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("modal-rename-profile").is_some(),
            "default profile must be editable in v0.5.0"
        );
        window.click("btn-modal-cancel", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-rename-profile").is_none());

        // Open rename modal for work-b.
        window.click("btn-rename-profile-work-b", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-rename-profile").is_some());

        // Empty input must not dispatch RenameProfile.
        window.click("btn-modal-rename-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(a, _)| a == "RenameProfile")
    );

    // 3. Real-time validation blocks Chinese, Windows reserved name, space, self-same, and duplicate.
    for invalid in ["工作目录", "cOn", "work us", "WORK-B", "WORK-C"] {
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |panel, cx| {
                panel.set_rename_modal_input(invalid, window, cx);
            });
            window.render_frame(cx);
            assert!(
                window.try_find("modal-rename-validation-error").is_some(),
                "expected real-time error for {invalid}"
            );
            assert!(window.try_find("modal-rename-preview").is_none());
            window.click("btn-modal-rename-submit", cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(a, _)| a == "RenameProfile"),
        "invalid inputs must never call RenameProfile"
    );

    // 4. Backend error echoes inside modal and preserves user input.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.set_rename_modal_input("work_err", window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("modal-rename-validation-error").is_none());
        assert!(window.try_find("modal-rename-preview").is_some());
        window.click("btn-modal-rename-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-rename-profile").is_some());
        assert!(window.try_find("modal-rename-error").is_some());
        assert_eq!(view.read(cx).rename_modal_input_value(cx), "work_err");

        // Leave an unrelated unsaved draft to ensure post-rename GetSettings refresh preserves it.
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("monitor.metrics_interval_ms", "1800".into(), cx);
            panel.set_rename_modal_input("work_us", window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("modal-rename-error").is_none());
        window.click("btn-modal-rename-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 5. Successful rename closes modal, updates list, sidebar, and health/path status, and preserves unrelated draft.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-rename-profile").is_none());
        let st = view.read(cx).settings_state();
        assert!(st.profiles.iter().all(|p| p.id != "work-b"));
        let renamed = st
            .profiles
            .iter()
            .find(|p| p.id == "work_us")
            .expect("renamed profile present");
        assert_eq!(renamed.path, "data/firefox-profiles/work_us");
        assert!(renamed.selected);
        assert_eq!(st.draft.metrics_interval_ms, "1800");
        let panel_status = &view.read(cx).panel_state().status;
        assert_eq!(panel_status.firefox_selected_profile, "work_us");
        assert_eq!(
            panel_status.firefox_selected_path,
            "data/firefox-profiles/work_us"
        );
        assert!(panel_status.firefox_selected_profile_valid);
        assert!(panel_status.firefox_profile_issues.is_empty());

        // 6. Verify submit_profile_modal re-entrancy guard blocks rapid duplicate clicks.
        window.click("btn-create-profile", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-create-profile").is_some());
        window.click("modal-input-profile-id", cx);
        window.input("work-dup", cx);
        view.update(cx, |panel, cx| {
            panel.submit_profile_modal(true, window, cx);
            panel.submit_profile_modal(true, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    let create_count = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, _)| a == "CreateProfile")
        .count();
    assert_eq!(
        create_count, 1,
        "submit_profile_modal must reject re-entrant duplicate submissions while busy"
    );

    let rename_payloads: Vec<Value> = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, _)| a == "RenameProfile")
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(
        rename_payloads,
        vec![
            json!({ "id": "work-b", "new_name": "work_err" }),
            json!({ "id": "work-b", "new_name": "work_us" }),
        ]
    );
}

#[gpui_kit::test]
fn startup_profile_issues_alert_nonblocking_and_overview_disables_only_firefox(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(Mutex::new(Vec::<Action>::new()));
    let actions_clone = actions.clone();
    let settings = settings_with_all_modules();
    let settings_disp: SettingsDispatcher = Arc::new(move |action, _| match action {
        "GetSettings" => Ok(json!({
            "ok": true,
            "data": {
                "requested": { "settings": settings, "revision": "rev-issue-01" },
                "effective": settings,
                "error": null,
                "pending_restart": false
            }
        })),
        "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
        "ListProfiles" => Ok(json!({
            "ok": true,
            "data": [
                {
                    "id": "default",
                    "name": "默认配置",
                    "path": "data/firefox-profiles/default",
                    "selected": true,
                    "running": false,
                    "exists": false,
                    "owner_valid": false,
                    "issue_code": "PROFILE_DIR_MISSING",
                    "issue_message": "磁盘目录不存在"
                }
            ]
        })),
        _ => Ok(json!({ "ok": true, "data": {} })),
    });

    let opening = cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Dark, cx);
        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            let dispatcher: ActionDispatcher = Arc::new(move |action| {
                actions_clone.lock().unwrap().push(action);
                Ok(())
            });
            cx.new(|cx| {
                ControlPanelView::new_with_settings(
                    None,
                    dispatcher,
                    settings_disp,
                    None,
                    window,
                    cx,
                )
            })
        })
    });
    let (handle, view) = finish_open_window(cx, opening, "open test panel");

    // 1. Selected profile missing -> non-blocking startup dialog opens, ONLY Firefox start disabled.
    let mut selected_missing = sample_online_status(false, false);
    selected_missing.firefox_selected_profile = "default".into();
    selected_missing.firefox_selected_profile_valid = false;
    selected_missing.firefox_profile_issues = vec![antigravity_panel::model::ProfileIssue {
        id: "default".into(),
        name: "默认配置".into(),
        path: "data/firefox-profiles/default".into(),
        code: "PROFILE_DIR_MISSING".into(),
        message: "磁盘目录不存在".into(),
        selected: true,
    }];

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.set_modules_for_test(all_modules_enabled(), cx);
            panel.apply_event(Event::Status(Ok(selected_missing.clone())), window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("modal-profile-issues").is_some());
        let st = view.read(cx).panel_state();
        assert!(
            !st.can_start_firefox(),
            "selected missing profile disables Firefox start"
        );
        assert!(st.can_start_app(), "App start must remain enabled");

        // Click "稍后处理" -> closes dialog and same issue signature does not reopen on next poll.
        window.click("btn-profile-issues-later", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-profile-issues").is_none());

        view.update(cx, |panel, cx| {
            panel.apply_event(Event::Status(Ok(selected_missing)), window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("modal-profile-issues").is_none());

        // App start still works normally while Firefox start is blocked.
        window.click("btn-start-firefox", cx);
        window.click("btn-start-app", cx);
    })
    .unwrap();
    assert_eq!(*actions.lock().unwrap(), vec![Action::StartApp]);

    // 2. Non-selected profile missing -> new signature reopens dialog, Firefox start stays enabled,
    //    and clicking "前往设置处理" jumps straight to Settings Tab 6.
    let mut unselected_missing = sample_online_status(false, false);
    unselected_missing.firefox_selected_profile = "default".into();
    unselected_missing.firefox_selected_profile_valid = true;
    unselected_missing.firefox_profile_issues = vec![antigravity_panel::model::ProfileIssue {
        id: "orphan-old".into(),
        name: "旧目录".into(),
        path: "data/firefox-profiles/orphan-old".into(),
        code: "PROFILE_DIR_MISSING".into(),
        message: "磁盘目录不存在".into(),
        selected: false,
    }];

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Finished {
                    message: "ok".into(),
                    error: false,
                    admin_required: false,
                },
                window,
                cx,
            );
            panel.apply_event(Event::Status(Ok(unselected_missing)), window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("modal-profile-issues").is_some());
        assert!(
            view.read(cx).panel_state().can_start_firefox(),
            "non-selected missing profile must not disable Firefox start"
        );

        window.click("btn-profile-issues-goto-settings", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-profile-issues").is_none());
        assert_eq!(view.read(cx).panel_state().page, Page::Settings);
        assert_eq!(
            view.read(cx).settings_state().active_tab,
            SettingsTab::FirefoxProfiles
        );
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn settings_firefox_delete_confirmation_relocate_and_missing_record_flows(cx: &mut TestAppContext) {
    let settings = settings_with_all_modules();
    let profiles_state = Arc::new(Mutex::new(vec![
        json!({
            "id": "default", "name": "默认配置", "path": "data/firefox-profiles/default",
            "selected": true, "running": false,
            "exists": true, "owner_valid": true, "issue_code": "", "issue_message": ""
        }),
        json!({
            "id": "work-b", "name": "work-b", "path": "data/firefox-profiles/work-b",
            "selected": false, "running": false,
            "exists": true, "owner_valid": true, "issue_code": "", "issue_message": ""
        }),
        json!({
            "id": "missing-old", "name": "旧目录", "path": "data/firefox-profiles/missing-old",
            "selected": false, "running": false,
            "exists": false, "owner_valid": false,
            "issue_code": "PROFILE_DIR_MISSING", "issue_message": "磁盘目录不存在"
        }),
        json!({
            "id": "dead-rec", "name": "失联目录", "path": "data/firefox-profiles/dead-rec",
            "selected": false, "running": false,
            "exists": false, "owner_valid": false,
            "issue_code": "PROFILE_DIR_MISSING", "issue_message": "磁盘目录不存在"
        }),
    ]));
    let profiles_clone = profiles_state.clone();
    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-v05-01" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": *profiles_clone.lock().unwrap() })),
            "DeleteProfile" => {
                let obj = payload.as_object().expect("DeleteProfile payload");
                assert_eq!(
                    obj.len(),
                    2,
                    "DeleteProfile accepts only id and delete_files"
                );
                let id = obj["id"].as_str().unwrap_or_default();
                let mut list = profiles_clone.lock().unwrap();
                list.retain(|item| item["id"].as_str() != Some(id));
                Ok(json!({ "ok": true, "message": "deleted", "data": *list }))
            }
            "RelocateProfile" => {
                let obj = payload.as_object().expect("RelocateProfile payload");
                assert_eq!(obj.len(), 2, "RelocateProfile accepts only id and path");
                let id = obj["id"].as_str().unwrap_or_default();
                let new_path = obj["path"].as_str().unwrap_or_default();
                let mut list = profiles_clone.lock().unwrap();
                for item in list.iter_mut() {
                    if item["id"].as_str() == Some(id) {
                        item["path"] = json!(new_path);
                        item["exists"] = json!(true);
                        item["owner_valid"] = json!(true);
                        item["issue_code"] = json!("");
                        item["issue_message"] = json!("");
                    }
                }
                Ok(json!({ "ok": true, "message": "relocated", "data": *list }))
            }
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 1. Open Tab 6; verify default can open delete modal, and abnormal rows expose relocate + delete-record.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(SettingsTab::FirefoxProfiles.id(), cx);
        window.render_frame(cx);
        assert!(window.try_find("profile-issue-note-missing-old").is_some());
        assert!(window.try_find("btn-rename-profile-missing-old").is_none());
        assert!(window.try_find("btn-delete-profile-default").is_some());

        // High-danger delete modal on work-b defaults to safe record-only mode (delete_files = false).
        window.click("btn-delete-profile-work-b", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-delete-profile").is_some());
        assert!(
            window.try_find("modal-input-delete-confirm").is_none(),
            "delete modal should default to safe record-only mode"
        );

        // Opting into permanent disk deletion exposes the exact-name confirmation input.
        window.click("btn-delete-mode-files", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-input-delete-confirm").is_some());

        // Empty or wrong case must NOT dispatch DeleteProfile.
        window.click("btn-modal-delete-submit", cx);
        view.update(cx, |panel, cx| {
            panel.set_delete_confirm_input("WORK-B", window, cx);
        });
        window.render_frame(cx);
        window.click("btn-modal-delete-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(a, _)| a == "DeleteProfile"),
        "mismatched confirmation must not delete files"
    );

    // 2. Exact match "work-b" unlocks delete_files=true submission.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.set_delete_confirm_input("work-b", window, cx);
        });
        window.render_frame(cx);
        window.click("btn-modal-delete-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-delete-profile").is_none());
        assert!(
            view.read(cx)
                .settings_state()
                .profiles
                .iter()
                .all(|p| p.id != "work-b")
        );

        // 3. Relocate abnormal profile missing-old.
        window.click("btn-relocate-profile-missing-old", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-relocate-profile").is_some());
        view.update(cx, |panel, cx| {
            panel.set_relocate_path_input("data/firefox-profiles/restored-old", window, cx);
        });
        window.render_frame(cx);
        window.click("btn-modal-relocate-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-relocate-profile").is_none());
        let relocated = view
            .read(cx)
            .settings_state()
            .profiles
            .iter()
            .find(|p| p.id == "missing-old")
            .expect("missing-old retained");
        assert!(relocated.is_healthy());
        assert_eq!(relocated.path, "data/firefox-profiles/restored-old");

        // 4. Direct "删除记录" on abnormal profile dead-rec calls DeleteProfile with delete_files=false.
        window.click("btn-delete-record-dead-rec", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            view.read(cx)
                .settings_state()
                .profiles
                .iter()
                .all(|p| p.id != "dead-rec")
        );
    })
    .unwrap();

    let recorded = calls.lock().unwrap();
    let delete_payloads: Vec<Value> = recorded
        .iter()
        .filter(|(a, _)| a == "DeleteProfile")
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(
        delete_payloads,
        vec![
            json!({ "id": "work-b", "delete_files": true }),
            json!({ "id": "dead-rec", "delete_files": false }),
        ]
    );
    let relocate_payloads: Vec<Value> = recorded
        .iter()
        .filter(|(a, _)| a == "RelocateProfile")
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(
        relocate_payloads,
        vec![json!({ "id": "missing-old", "path": "data/firefox-profiles/restored-old" })]
    );
}

#[gpui_kit::test]
fn worker_channel_disconnect_clears_busy_and_allows_window_close_and_startup_error_stays_closeable(
    cx: &mut TestAppContext,
) {
    let (tx, rx) = antigravity_panel::async_runtime::event_channel::<Event>();
    let settings = Settings::default();
    let settings_disp: SettingsDispatcher = Arc::new(move |action, _| match action {
        "GetSettings" => Ok(json!({
            "ok": true,
            "data": {
                "requested": { "settings": settings, "revision": "rev-disc-01" },
                "effective": settings,
                "error": null,
                "pending_restart": false
            }
        })),
        "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
        "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
        _ => Ok(json!({ "ok": true, "data": {} })),
    });

    let opening = cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Dark, cx);
        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            let dispatcher: ActionDispatcher = Arc::new(|_| Ok(()));
            cx.new(|cx| {
                ControlPanelView::new_with_settings(
                    None,
                    dispatcher,
                    settings_disp,
                    Some(rx),
                    window,
                    cx,
                )
            })
        })
    });
    let (handle, view) = finish_open_window(cx, opening, "open worker disconnect test panel");

    // 1. Enter busy state via an action, verify window close is blocked.
    assert!(
        tx.send(Event::Status(Ok(sample_online_status(false, false))))
            .is_ok()
    );
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(120));
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-verify", cx);
        window.render_frame(cx);
        assert!(view.read(cx).panel_state().busy);
        let allowed = view.update(cx, |panel, cx| panel.handle_close_request(cx));
        assert!(!allowed, "busy action should initially block window close");
        window.render_frame(cx);
        assert!(window.try_find("close-blocked-banner").is_some());
    })
    .unwrap();

    // 2. Simulate background worker crash / exit by dropping the sender.
    drop(tx);
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(150));
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let st = view.read(cx).panel_state();
        assert!(
            !st.busy,
            "worker channel disconnect must clear busy so UI does not deadlock"
        );
        assert!(st.notice_error);
        assert_eq!(st.status_badge_text, "后台中断");
        assert!(
            st.activity.iter().any(|entry| entry.tag == "后台中断"),
            "disconnect must record an activity entry"
        );
        assert!(window.try_find("close-blocked-banner").is_none());
        let allowed_after_disconnect = view.update(cx, |panel, cx| panel.handle_close_request(cx));
        assert!(
            allowed_after_disconnect,
            "window must be closeable after worker disconnect"
        );
    })
    .unwrap();

    // 3. Startup error window uses read-only `startup_error` (not `busy`), so it stays closeable.
    let err_opening = cx.update(|cx| {
        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| ControlPanelView::new_startup_error("未找到项目根目录".into(), window, cx))
        })
    });
    let (err_handle, err_view) = finish_open_window(cx, err_opening, "open startup error panel");

    cx.update_window(err_handle, |_, window, cx| {
        window.render_frame(cx);
        let st = err_view.read(cx).panel_state();
        assert!(!st.busy, "startup error view must not borrow busy=true");
        assert!(st.startup_error);
        assert!(!st.can_refresh());
        let closeable = err_view.update(cx, |panel, cx| panel.handle_close_request(cx));
        assert!(closeable, "startup error window must allow closing");
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_proxy_profiles_register_rename_delete_and_redacted_inspect_modal(
    cx: &mut TestAppContext,
) {
    let settings = Settings::default();
    let proxy_rows = Arc::new(Mutex::new(vec![
        json!({
            "id": "main_exit", "name": "主线代理配置", "config": "proxy/main.yaml",
            "target_group": "PROXY", "exists": true, "valid": true,
            "issue_code": "", "issue_message": "", "selected": true, "active": true,
            "source_sha256": "1111222233334444"
        }),
        json!({
            "id": "backup_node", "name": "备用节点配置", "config": "proxy/backup.yaml",
            "target_group": "PROXY", "exists": true, "valid": true,
            "issue_code": "", "issue_message": "", "selected": false, "active": false,
            "source_sha256": "5555666677778888"
        }),
    ]));
    let unreg_files = Arc::new(Mutex::new(vec!["proxy/tokyo-lab.yaml".to_string()]));
    let rows_clone = proxy_rows.clone();
    let unreg_clone = unreg_files.clone();

    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-v06-proxy" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
            "ListProxyProfiles" => Ok(json!({
                "ok": true,
                "data": {
                    "profiles": *rows_clone.lock().unwrap(),
                    "unregistered_files": *unreg_clone.lock().unwrap()
                }
            })),
            "RegisterProxyProfile" => {
                let id = payload["id"].as_str().unwrap_or_default().to_string();
                let name = payload["name"].as_str().unwrap_or_default().to_string();
                let config = payload["config"].as_str().unwrap_or_default().to_string();
                rows_clone.lock().unwrap().push(json!({
                    "id": id, "name": name, "config": config,
                    "target_group": "PROXY", "exists": true, "valid": true,
                    "issue_code": "", "issue_message": "", "selected": false, "active": false,
                    "source_sha256": "9999aaaabbbbcccc"
                }));
                unreg_clone.lock().unwrap().retain(|f| f != &config);
                Ok(json!({ "ok": true, "message": "代理配置已登记。", "data": null }))
            }
            "RenameProxyProfile" => {
                let obj = payload.as_object().expect("RenameProxyProfile payload");
                assert_eq!(
                    obj.len(),
                    2,
                    "RenameProxyProfile must pass only id and name"
                );
                let id = obj["id"].as_str().unwrap_or_default();
                let name = obj["name"].as_str().unwrap_or_default();
                for row in rows_clone.lock().unwrap().iter_mut() {
                    if row["id"].as_str() == Some(id) {
                        row["name"] = json!(name);
                    }
                }
                Ok(json!({ "ok": true, "message": "代理配置显示名称已保存。", "data": null }))
            }
            "InspectProxyProfile" => Ok(json!({
                "ok": true,
                "message": "已生成脱敏预览。",
                "data": {
                    "id": payload["id"],
                    "name": "主线代理配置",
                    "config": "proxy/main.yaml",
                    "abs_path": "C:/Tools/antigravity-launcher/data/proxy/main.yaml",
                    "bytes": 240,
                    "sha256": "9a4f1b2c3d4e5f60718293a4b5c6e810",
                    "redacted_content": "mode: rule\nproxies:\n  - name: Main\n    server: '[REDACTED]'\n    uuid: '[REDACTED]'\n"
                }
            })),
            "DeleteProxyProfile" => {
                let obj = payload.as_object().expect("DeleteProxyProfile payload");
                assert_eq!(obj.len(), 2);
                let id = obj["id"].as_str().unwrap_or_default();
                rows_clone
                    .lock()
                    .unwrap()
                    .retain(|r| r["id"].as_str() != Some(id));
                Ok(json!({ "ok": true, "message": "代理配置已按请求删除。", "data": null }))
            }
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    let revealed_paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let revealed_clone = revealed_paths.clone();

    // 1. Open Settings -> ProxyProfiles tab via Overview "管理" button.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.set_explorer_handler_for_test(Arc::new(move |path| {
                revealed_clone
                    .lock()
                    .unwrap()
                    .push(path.to_string_lossy().replace('\\', "/"));
                Ok(())
            }));
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("btn-manage-proxy-profiles", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 2. One-click quick-register from unregistered_files.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings_state().active_tab,
            SettingsTab::ProxyProfiles
        );
        assert_eq!(view.read(cx).settings_state().proxy_profiles.len(), 2);
        assert_eq!(
            view.read(cx).settings_state().unregistered_proxy_files,
            vec!["proxy/tokyo-lab.yaml".to_string()]
        );

        view.update(cx, |panel, cx| {
            panel.open_register_proxy_modal(Some("proxy/tokyo-lab.yaml".into()), window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("modal-register-proxy-profile").is_some());
        window.click("btn-modal-register-proxy-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 3. Rename backup_node display name, then inspect main_exit & click Explorer button.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-register-proxy-profile").is_none());
        assert_eq!(view.read(cx).settings_state().proxy_profiles.len(), 3);
        assert!(
            view.read(cx)
                .settings_state()
                .unregistered_proxy_files
                .is_empty()
        );

        let backup = view.read(cx).settings_state().proxy_profiles[1].clone();
        view.update(cx, |panel, cx| {
            panel.open_rename_proxy_modal(&backup, window, cx);
            panel.set_proxy_rename_input("东京备用线路", window, cx);
        });
        window.render_frame(cx);
        window.click("btn-modal-rename-proxy-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings_state().proxy_profiles[1].name,
            "东京备用线路"
        );

        let main = view.read(cx).settings_state().proxy_profiles[0].clone();
        view.update(cx, |panel, cx| {
            panel.open_inspect_proxy_modal(&main, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-inspect-proxy-profile").is_some());
        assert!(window.try_find("modal-inspect-redacted-alert").is_some());
        assert!(window.try_find("modal-inspect-proxy-content").is_some());
        window.click("btn-modal-inspect-explorer", cx);
        window.click("btn-modal-inspect-close", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-inspect-proxy-profile").is_none());
    })
    .unwrap();
    assert_eq!(
        *revealed_paths.lock().unwrap(),
        vec!["C:/Tools/antigravity-launcher/data/proxy/main.yaml".to_string()]
    );

    // 4. Delete backup_node: default record-only, opt-in permanent file delete requires exact ID match.
    cx.update_window(handle, |_, window, cx| {
        let backup = view.read(cx).settings_state().proxy_profiles[1].clone();
        view.update(cx, |panel, cx| {
            panel.open_delete_proxy_modal(&backup, window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("modal-delete-proxy-profile").is_some());
        assert!(
            window
                .try_find("modal-input-proxy-delete-confirm")
                .is_none()
        );

        window.click("btn-delete-proxy-mode-file", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("modal-input-proxy-delete-confirm")
                .is_some()
        );

        // Mismatched confirmation must not submit.
        view.update(cx, |panel, cx| {
            panel.set_proxy_delete_confirm_input("BACKUP_NODE", window, cx);
        });
        window.render_frame(cx);
        window.click("btn-modal-delete-proxy-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(a, _)| a == "DeleteProxyProfile")
    );

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.set_proxy_delete_confirm_input("backup_node", window, cx);
        });
        window.render_frame(cx);
        window.click("btn-modal-delete-proxy-submit", cx);
        window.render_frame(cx);

        // Attempting to toggle delete mode while async submission is in flight must be ignored.
        window.click("btn-delete-proxy-mode-record", cx);
        window.render_frame(cx);
        match &view.read(cx).settings_state().modal {
            Some(SettingsModal::DeleteProxyProfile {
                delete_file,
                confirm_input,
                submitting,
                ..
            }) => {
                assert!(*submitting);
                assert!(
                    *delete_file,
                    "delete mode must stay locked while submission is in flight"
                );
                assert_eq!(confirm_input, "backup_node");
            }
            other => panic!("expected submitting DeleteProxyProfile modal, got {other:?}"),
        }
    })
    .unwrap();
    cx.run_until_parked();

    let recorded = calls.lock().unwrap();
    assert!(recorded.iter().any(|(a, p)| {
        a == "DeleteProxyProfile" && p == &json!({ "id": "backup_node", "delete_file": true })
    }));
}

#[gpui_kit::test]
fn overview_and_settings_hotspot_dual_mode_guards_and_passphrase_redaction(
    cx: &mut TestAppContext,
) {
    let settings = Arc::new(Mutex::new(settings_with_all_modules()));
    let settings_clone = settings.clone();
    let dispatched = Arc::new(Mutex::new(Vec::<Action>::new()));
    let dispatched_clone = dispatched.clone();
    let settings_calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let settings_calls_clone = settings_calls.clone();

    let opening = cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Dark, cx);
        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
            cx,
        );
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let act_disp: ActionDispatcher = Arc::new(move |act| {
                    dispatched_clone.lock().unwrap().push(act);
                    Ok(())
                });
                let set_disp: SettingsDispatcher = Arc::new(move |action, payload| {
                    settings_calls_clone
                        .lock()
                        .unwrap()
                        .push((action.to_string(), payload.clone()));
                    let mut s = settings_clone.lock().unwrap();
                    match action {
                        "GetSettings" => {
                            let mut sv = serde_json::to_value(&*s).unwrap();
                            let hs = sv["hotspot"].as_object_mut().unwrap();
                            let configured = !s.hotspot.passphrase.is_empty();
                            hs.remove("passphrase");
                            hs.insert("passphrase_configured".into(), json!(configured));
                            Ok(json!({
                                "ok": true,
                                "data": {
                                    "requested": { "settings": sv, "revision": "rev-hs-01" },
                                    "effective": sv,
                                    "error": null,
                                    "pending_restart": false
                                }
                            }))
                        }
                        "UpdateSettings" => {
                            if payload["key"] == "hotspot.passphrase" {
                                s.hotspot.passphrase =
                                    payload["value"].as_str().unwrap_or_default().into();
                            } else if payload["key"] == "hotspot.ssid" {
                                s.hotspot.ssid =
                                    payload["value"].as_str().unwrap_or_default().into();
                            } else if payload["key"] == "hotspot.band" {
                                s.hotspot.band =
                                    payload["value"].as_str().unwrap_or_default().into();
                            }
                            Ok(json!({ "ok": true, "data": { "pending_restart": false } }))
                        }
                        "ListProxyProfiles" => Ok(json!({
                            "ok": true,
                            "data": { "profiles": [], "unregistered_files": [] }
                        })),
                        _ => Ok(json!({ "ok": true, "data": [] })),
                    }
                });
                cx.new(|cx| {
                    ControlPanelView::new_with_settings(None, act_disp, set_disp, None, window, cx)
                })
            },
        )
    });
    let (handle, view) = finish_open_window(cx, opening, "open hotspot test window");

    // 1. Overview: proxy mode with stopped main core disables StartHotspot, switching to normal dispatches SetHotspotMode.
    cx.update_window(handle, |_, window, cx| {
        let mut stopped = sample_online_status(false, false);
        stopped.proxy_running = false;
        stopped.listeners_ready = false;
        stopped.hotspot_mode = "proxy".into();
        view.update(cx, |panel, cx| {
            panel.set_modules_for_test(all_modules_enabled(), cx);
            panel.apply_event(Event::Status(Ok(stopped)), window, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            window.find("hotspot-mode-badge").label(),
            Some("跟随代理配置")
        );
        window.click("btn-start-hotspot", cx);
        assert!(dispatched.lock().unwrap().is_empty());

        window.click("btn-hotspot-mode-normal", cx);
    })
    .unwrap();
    assert_eq!(
        *dispatched.lock().unwrap(),
        vec![Action::SetHotspotMode("normal".into())]
    );

    // 2. Settings Hotspot tab: save passphrase and verify plaintext never leaks into save previews or activity log.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Finished {
                    message: "热点模式已保存。".into(),
                    error: false,
                    admin_required: false,
                },
                window,
                cx,
            );
        });
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(SettingsTab::Hotspot.id(), cx);
        window.render_frame(cx);
        assert!(window.try_find("settings-tab-content-hotspot").is_some());

        window.click("btn-hotspot-band-5", cx);
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("hotspot.ssid", "Studio-AP".into(), cx);
            panel.on_settings_field_changed("hotspot.passphrase", "TopSecret99!".into(), cx);
        });
        window.render_frame(cx);
        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let st = view.read(cx).settings_state();
        assert!(st.hotspot_passphrase_configured);
        assert!(st.draft.hotspot_passphrase.is_empty());
        assert_eq!(st.draft.hotspot_ssid, "Studio-AP");
        assert_eq!(st.draft.hotspot_band, "5ghz");
        // Verify passphrase NEVER leaked to last_batch_results or activity entries!
        for item in &st.last_batch_results {
            assert!(!item.value_preview.contains("TopSecret99!"));
            if item.key == "hotspot.passphrase" {
                assert_eq!(item.value_preview, "••••••••");
            }
        }
        for entry in &view.read(cx).panel_state().activity {
            assert!(!entry.message.contains("TopSecret99!"));
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn non_admin_hotspot_elevation_modal_releases_and_reacquires_lock_on_fallback(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().expect("temp workspace for panel.lock");
    let root = temp.path().to_path_buf();
    let lock = InstanceLock::acquire(root.clone()).expect("acquire panel.lock");
    let lock_for_probe = Arc::clone(&lock);
    let saw_lock_released = Arc::new(Mutex::new(false));
    let saw_released_clone = saw_lock_released.clone();
    let dispatched = Arc::new(Mutex::new(Vec::<Action>::new()));
    let dispatched_clone = dispatched.clone();

    let lock_for_view = Arc::clone(&lock);
    let root_for_view = root.clone();
    let opening = cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Dark, cx);
        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
            cx,
        );
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let act_disp: ActionDispatcher = Arc::new(move |act| {
                    dispatched_clone.lock().unwrap().push(act);
                    Ok(())
                });
                cx.new(|cx| {
                    let mut panel =
                        ControlPanelView::new(Some(root_for_view), act_disp, None, window, cx);
                    panel.set_modules_for_test(all_modules_enabled(), cx);
                    panel.set_instance_lock(lock_for_view);
                    panel.set_elevation_handler_for_test(Arc::new(move |_| {
                        *saw_released_clone.lock().unwrap() = !lock_for_probe.is_held();
                        Err("用户取消了 UAC 授权。".to_string())
                    }));
                    panel
                })
            },
        )
    });
    let (handle, view) = finish_open_window(cx, opening, "open elevation test panel");

    cx.update_window(handle, |_, window, cx| {
        let mut non_admin = sample_online_status(false, false);
        non_admin.is_admin = false;
        view.update(cx, |panel, cx| {
            panel.apply_event(Event::Status(Ok(non_admin)), window, cx);
        });
        window.render_frame(cx);

        // Clicking StartHotspot as non-admin opens confirmation modal without locking busy.
        window.click("btn-start-hotspot", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-elevation-confirm").is_some());
        assert!(!view.read(cx).panel_state().busy);
        assert!(dispatched.lock().unwrap().is_empty());

        // Clicking "确认提权" releases panel.lock, attempts UAC, fails/cancels, re-acquires panel.lock,
        // and opens fallback guidance modal without crashing or deadlocking busy.
        window.click("btn-elevation-confirm", cx);
        window.render_frame(cx);
        assert!(*saw_lock_released.lock().unwrap());
        assert!(
            lock.is_held(),
            "panel.lock must be re-acquired on UAC cancel"
        );
        assert!(!view.read(cx).panel_state().busy);
        assert!(window.try_find("modal-elevation-confirm").is_none());
        assert!(window.try_find("modal-elevation-failed").is_some());

        // Dismissing fallback modal restores normal interactive state.
        window.click("btn-elevation-failed-ok", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-elevation-failed").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn hotspot_residual_session_unavailable_and_off_states_expose_stop_cleanup_action(
    cx: &mut TestAppContext,
) {
    let (handle, view, dispatched) = open_test_panel(cx);

    cx.update_window(handle, |_, window, cx| {
        // Case 1: Admin mode, WinRT reports unavailable & sidecar dead, but residual session persists.
        let mut residual_unavail = sample_online_status(false, false);
        residual_unavail.is_admin = true;
        residual_unavail.hotspot_mode = "proxy".into();
        residual_unavail.hotspot_running = false;
        residual_unavail.hotspot_core_pid = 0;
        residual_unavail.hotspot_state = "unavailable".into();
        residual_unavail.hotspot_session_active = true;
        view.update(cx, |panel, cx| {
            panel.set_modules_for_test(all_modules_enabled(), cx);
            panel.apply_event(Event::Status(Ok(residual_unavail)), window, cx);
        });
        window.render_frame(cx);

        assert!(window.try_find("btn-start-hotspot").is_none());
        assert!(window.try_find("btn-stop-hotspot").is_some());
        assert!(view.read(cx).panel_state().can_stop_hotspot());
        assert!(!view.read(cx).panel_state().can_switch_hotspot_mode());
        assert!(!view.read(cx).panel_state().can_stop_proxy());
        assert!(!view.read(cx).panel_state().proxy_profile_editable());

        window.click("btn-stop-hotspot", cx);
        window.render_frame(cx);
        assert_eq!(
            dispatched.lock().unwrap().as_slice(),
            &[Action::StopHotspot]
        );

        // Complete action and test Case 2: non-admin + half-failed "off" state with residual session.
        let mut residual_off = sample_online_status(false, false);
        residual_off.is_admin = false;
        residual_off.hotspot_mode = "proxy".into();
        residual_off.hotspot_running = false;
        residual_off.hotspot_core_pid = 0;
        residual_off.hotspot_state = "off".into();
        residual_off.hotspot_session_active = true;
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Finished {
                    message: "等待清理".into(),
                    error: false,
                    admin_required: false,
                },
                window,
                cx,
            );
            panel.apply_event(Event::Status(Ok(residual_off)), window, cx);
        });
        window.render_frame(cx);

        assert!(window.try_find("btn-stop-hotspot").is_some());
        assert!(view.read(cx).panel_state().can_stop_hotspot());
        window.click("btn-stop-hotspot", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("modal-elevation-confirm").is_some(),
            "non-admin clicking cleanup on residual hotspot must open elevation confirmation modal"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn hotspot_unconfigured_passphrase_blocks_start_and_failed_lock_reacquire_updates_dialog(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().expect("temp workspace for panel.lock");
    let root = temp.path().to_path_buf();
    let lock = InstanceLock::acquire(root.clone()).expect("acquire panel.lock");
    let competing_holder: Arc<Mutex<Option<Arc<InstanceLock>>>> = Arc::new(Mutex::new(None));
    let competing_clone = Arc::clone(&competing_holder);
    let dispatched = Arc::new(Mutex::new(Vec::<Action>::new()));
    let dispatched_clone = dispatched.clone();

    let lock_for_view = Arc::clone(&lock);
    let root_for_view = root.clone();
    let root_for_uac = root.clone();
    let opening = cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Light, cx);
        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
            cx,
        );
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let act_disp: ActionDispatcher = Arc::new(move |act| {
                    dispatched_clone.lock().unwrap().push(act);
                    Ok(())
                });
                cx.new(|cx| {
                    let mut panel =
                        ControlPanelView::new(Some(root_for_view), act_disp, None, window, cx);
                    panel.set_modules_for_test(all_modules_enabled(), cx);
                    panel.set_instance_lock(lock_for_view);
                    panel.set_elevation_handler_for_test(Arc::new(move |_| {
                        // Simulate another instance grabbing panel.lock before UAC returns failure.
                        let taken = InstanceLock::acquire(root_for_uac.clone())
                            .expect("competing instance acquires released lock");
                        *competing_clone.lock().unwrap() = Some(taken);
                        Err("用户取消了 UAC 授权。".to_string())
                    }));
                    panel
                })
            },
        )
    });
    let (handle, view) = finish_open_window(cx, opening, "open elevation test panel");

    cx.update_window(handle, |_, window, cx| {
        // 1. Unconfigured passphrase must disable start before triggering UAC dialog.
        let mut no_pass = sample_online_status(false, false);
        no_pass.is_admin = false;
        no_pass.hotspot_passphrase_configured = false;
        view.update(cx, |panel, cx| {
            panel.apply_event(Event::Status(Ok(no_pass)), window, cx);
        });
        window.render_frame(cx);
        assert!(!view.read(cx).panel_state().can_start_hotspot());
        window.click("btn-start-hotspot", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-elevation-confirm").is_none());
        assert!(dispatched.lock().unwrap().is_empty());

        // 2. Once passphrase is configured, UAC failure where lock reacquire fails sets lock_reacquired=false.
        let mut with_pass = sample_online_status(false, false);
        with_pass.is_admin = false;
        with_pass.hotspot_passphrase_configured = true;
        view.update(cx, |panel, cx| {
            panel.apply_event(Event::Status(Ok(with_pass)), window, cx);
        });
        window.render_frame(cx);
        window.click("btn-start-hotspot", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-elevation-confirm").is_some());

        window.click("btn-elevation-confirm", cx);
        window.render_frame(cx);
        assert!(!lock.is_held());
        assert!(window.try_find("modal-elevation-failed").is_some());
        assert!(window.try_find("elevation-failed-guidance").is_some());
        match &view.read(cx).panel_state().elevation_dialog {
            Some(ElevationDialog::Failed {
                reason,
                lock_reacquired,
            }) => {
                assert!(!lock_reacquired);
                assert!(reason.contains("重新持有实例锁失败"));
            }
            other => panic!("expected ElevationDialog::Failed, got {other:?}"),
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_inspect_proxy_stale_callback_does_not_overwrite_reopened_modal(
    cx: &mut TestAppContext,
) {
    let default_settings = Settings::default();
    let profiles = sample_proxy_profiles();
    let profiles_for_handler = profiles.clone();

    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "message": "ok",
                "data": {
                    "requested": { "settings": default_settings, "revision": "rev-inspect-01" },
                    "effective": default_settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({
                "ok": true,
                "data": [
                    { "id": "default", "name": "默认配置", "path": "firefox/profile", "selected": true, "running": false }
                ]
            })),
            "ListProxyProfiles" => Ok(json!({
                "ok": true,
                "data": {
                    "profiles": profiles_for_handler,
                    "unregistered_files": []
                }
            })),
            "InspectProxyProfile" => {
                let id = payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if id == "main_exit" {
                    Ok(json!({
                        "ok": true,
                        "message": "ok",
                        "data": {
                            "id": "main_exit",
                            "name": "主线代理配置",
                            "config": "proxy/main.yaml",
                            "abs_path": "C:/Tools/antigravity-launcher/data/proxy/main.yaml",
                            "bytes": 32,
                            "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                            "redacted_content": "proxies:\n  - name: main-stale\n"
                        }
                    }))
                } else {
                    Ok(json!({
                        "ok": true,
                        "message": "ok",
                        "data": {
                            "id": "backup_node",
                            "name": "备用节点配置",
                            "config": "proxy/backup.yaml",
                            "abs_path": "C:/Tools/antigravity-launcher/data/proxy/backup.yaml",
                            "bytes": 34,
                            "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                            "redacted_content": "proxies:\n  - name: backup-fresh\n"
                        }
                    }))
                }
            }
            other => Err(format!("unexpected settings action: {other}")),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("nav-settings", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.click("settings-tab-proxy-profiles", cx);
        window.render_frame(cx);
        // Rapidly open profile 0 ("main_exit"), close, and open profile 1 ("backup_node") before
        // async responses drain.
        view.update(cx, |panel, cx| {
            panel.open_inspect_proxy_modal(&profiles[0], window, cx);
            panel.close_settings_modal(cx);
            panel.open_inspect_proxy_modal(&profiles[1], window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let mut inspect_ids: Vec<String> = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(act, _)| act == "InspectProxyProfile")
            .filter_map(|(_, p)| p.get("id").and_then(|v| v.as_str()).map(String::from))
            .collect();
        inspect_ids.sort();
        assert_eq!(inspect_ids, vec!["backup_node", "main_exit"]);
        match &view.read(cx).settings_state().modal {
            Some(SettingsModal::InspectProxyProfile {
                profile_id,
                loading,
                file: Some(file),
                ..
            }) => {
                assert_eq!(profile_id, "backup_node");
                assert!(!loading);
                assert_eq!(file.id, "backup_node");
                assert!(file.redacted_content.contains("backup-fresh"));
            }
            other => panic!("expected fresh backup_node inspect modal, got {other:?}"),
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_hotspot_normal_dns_validation_render_and_save(cx: &mut TestAppContext) {
    let settings = Arc::new(Mutex::new(settings_with_all_modules()));
    let settings_clone = Arc::clone(&settings);

    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| {
            let mut s = settings_clone.lock().unwrap();
            match action {
                "GetSettings" => {
                    let mut sv = serde_json::to_value(&*s).unwrap();
                    let hs = sv["hotspot"].as_object_mut().unwrap();
                    let configured = !s.hotspot.passphrase.is_empty();
                    hs.remove("passphrase");
                    hs.insert("passphrase_configured".into(), json!(configured));
                    Ok(json!({
                        "ok": true,
                        "data": {
                            "requested": { "settings": sv, "revision": "rev-dns-01" },
                            "effective": sv,
                            "error": null,
                            "pending_restart": false
                        }
                    }))
                }
                "UpdateSettings" => {
                    if payload["key"] == "hotspot.normal_dns" {
                        s.hotspot.normal_dns = payload["value"].as_str().unwrap_or_default().into();
                    }
                    Ok(json!({ "ok": true, "data": { "pending_restart": false } }))
                }
                "ListProxyProfiles" => Ok(json!({
                    "ok": true,
                    "data": { "profiles": [], "unregistered_files": [] }
                })),
                _ => Ok(json!({ "ok": true, "data": [] })),
            }
        },
    );

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Status(Ok(sample_online_status(false, false))),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("nav-settings", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(SettingsTab::Hotspot.id(), cx);
        window.render_frame(cx);
        assert!(window.try_find("settings-tab-content-hotspot").is_some());
        assert!(
            window
                .try_find("settings-input-hotspot-normal_dns")
                .is_some()
        );
        assert_eq!(
            view.read(cx).settings_state().draft.hotspot_normal_dns,
            "223.5.5.5"
        );

        // Invalid input containing '@' must be blocked locally without calling UpdateSettings.
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("hotspot.normal_dns", "bad@223.5.5.5".into(), cx);
        });
        window.render_frame(cx);
        window.click("btn-settings-save", cx);
        window.render_frame(cx);
        let st = view.read(cx).settings_state();
        assert!(st.field_errors.contains_key("hotspot.normal_dns"));
    })
    .unwrap();
    cx.run_until_parked();

    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(action, _)| action == "UpdateSettings"),
        "invalid hotspot.normal_dns must not submit UpdateSettings"
    );

    // Valid input submits trimmed value and displays unmasked preview.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("hotspot.normal_dns", " 192.168.31.1:53 ".into(), cx);
        });
        window.render_frame(cx);
        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let st = view.read(cx).settings_state();
        assert!(!st.is_dirty());
        assert!(st.field_errors.is_empty());
        assert_eq!(st.draft.hotspot_normal_dns, "192.168.31.1:53");
        assert_eq!(st.baseline.hotspot_normal_dns, "192.168.31.1:53");
        let saved = st
            .last_batch_results
            .iter()
            .find(|r| r.key == "hotspot.normal_dns")
            .expect("normal_dns save result");
        assert!(saved.ok);
        assert_eq!(saved.value_preview, "192.168.31.1:53");
    })
    .unwrap();

    assert!(calls.lock().unwrap().iter().any(|(action, payload)| {
        action == "UpdateSettings"
            && payload == &json!({ "key": "hotspot.normal_dns", "value": "192.168.31.1:53" })
    }));
}

#[gpui_kit::test]
fn bundled_sarasa_font_registers_and_preserves_mono_family(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Dark, cx);
        let ui_font = cx.theme().font_family.to_string();
        let mono_font = cx.theme().mono_font_family.to_string();
        let bundled = antigravity_panel::assets::BUNDLED_UI_FONT_FAMILIES;
        assert!(!ui_font.is_empty());
        assert!(!mono_font.is_empty());
        assert!(
            !bundled.iter().any(|f| f.eq_ignore_ascii_case(&mono_font)),
            "monospace font family must stay distinct from proportional Sarasa UI SC"
        );
        // DirectWrite returns either "Sarasa UI SC" (en-US) or "更纱黑体 UI SC" (zh-CN).
        let available = cx.text_system().all_font_names();
        let matched: Vec<&String> = available
            .iter()
            .filter(|name| {
                let lower = name.to_ascii_lowercase();
                lower.contains("sarasa") || name.contains("更纱")
            })
            .collect();
        println!(
            "sarasa_font_names={matched:?} selected_ui_font={ui_font:?} selected_mono_font={mono_font:?}"
        );
        let sarasa_registered = available
            .iter()
            .any(|name| bundled.iter().any(|f| name.eq_ignore_ascii_case(f)));
        if sarasa_registered {
            assert!(
                bundled.iter().any(|f| ui_font.eq_ignore_ascii_case(f)),
                "expected bundled Sarasa UI SC family, got {ui_font:?}"
            );
        }
    });
}

#[gpui_kit::test]
fn overview_hotspot_gateway_warning_fits_1180x840_and_triggers_non_admin_elevation(
    cx: &mut TestAppContext,
) {
    let (handle, view, dispatched) = open_test_panel(cx);

    cx.update_window(handle, |_, window, cx| {
        let mut status = sample_online_status(true, false);
        status.is_admin = false;
        status.hotspot_running = true;
        status.hotspot_session_active = true;
        status.hotspot_mode = "proxy".to_string();
        status.hotspot_state = "on".to_string();
        status.hotspot_gateway_ready = false;
        status.hotspot_gateway_ip = "169.254.48.12".to_string();
        status.hotspot_passphrase_configured = true;

        view.update(cx, |panel, cx| {
            panel.set_modules_for_test(all_modules_enabled(), cx);
            panel.apply_event(Event::Status(Ok(status)), window, cx);
        });
        window.render_frame(cx);

        // Decision 007: yellow gateway warning badge + conditional Reset Hotspot button appear.
        assert!(window.try_find("hotspot-gateway-warning-badge").is_some());
        let reset_btn = window.find("btn-reset-hotspot");
        assert_ne!(reset_btn.disabled(), Some(true));
        let bounds = reset_btn.bounds();
        assert!(
            bounds.origin.y + bounds.size.height <= px(DEFAULT_WINDOW_HEIGHT),
            "Reset Hotspot button must fit inside 1180x840 without overflow: {bounds:?}"
        );

        // Throughput baseline at the bottom of Overview still fits strictly within 1180x840!
        let chart = window.find("traffic-chart-card");
        let chart_bounds = chart.bounds();
        assert!(
            chart_bounds.origin.y + chart_bounds.size.height <= px(DEFAULT_WINDOW_HEIGHT),
            "Overview bottom chart must stay within 1180x840 even with gateway warning active: {chart_bounds:?}"
        );

        // Non-admin clicking Reset Hotspot opens on-demand UAC elevation confirmation modal.
        window.click("btn-reset-hotspot", cx);
        window.render_frame(cx);
        assert!(matches!(
            view.read(cx).panel_state().elevation_dialog,
            Some(ElevationDialog::Confirm { .. })
        ));
    })
    .unwrap();

    assert!(
        dispatched.lock().unwrap().is_empty(),
        "non-admin ResetHotspot must confirm elevation before dispatching"
    );
}

#[gpui_kit::test]
fn usage_page_charts_speed_toggle_context_hog_jump_and_uia_semantics(cx: &mut TestAppContext) {
    let (mock_dash, mock_detail) = antigravity_panel::usage_state::sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().expect("sample ledger");
    let settings = Settings::default();

    let (handle, view, _calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, _payload| match action {
            "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
            "GetUsageLedger" => Ok(json!({ "ok": true, "data": mock_ledger })),
            "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-uia-01" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    // Navigate to Page 5 (Usage) via accessible nav button.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let nav_usage = window.find("nav-usage");
        assert_eq!(nav_usage.role(), Some(gpui_kit::Role::Button));
        window.click("nav-usage", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(view.read(cx).panel_state().page, Page::Usage);

        // Verify calm progressive disclosure: analytics cards start collapsed, then expand cleanly.
        assert!(window.try_find("usage-kpi-strip").is_some());
        assert!(window.try_find("usage-chart-trend").is_some());
        // Expand bottom-to-top with fresh frame per toggle so every disclosure row stays in view.
        window.click("usage-disclosure-models", cx);
        window.render_frame(cx);
        assert!(view.read(cx).usage_state().overview_expand_models);
        window.click("usage-disclosure-cache", cx);
        window.render_frame(cx);
        assert!(view.read(cx).usage_state().overview_expand_cache);
        window.click("usage-disclosure-context", cx);
        window.render_frame(cx);
        assert!(view.read(cx).usage_state().overview_expand_context);

        for region_id in [
            "usage-chart-context-composition",
            "usage-chart-trend",
            "usage-chart-congestion-radar",
            "usage-chart-heatmap-52w",
            "usage-chart-cache-diagnostics",
            "usage-chart-compaction-roi",
            "usage-chart-models-table",
        ] {
            let snap = window.find(region_id);
            assert_eq!(
                snap.role(),
                Some(gpui_kit::Role::Region),
                "{region_id} role"
            );
            assert!(
                snap.label().is_some_and(|l| !l.is_empty()),
                "{region_id} must expose accessible summary label"
            );
        }

        // Toggle speed mode e2e -> decode via inline switch.
        assert_eq!(view.read(cx).usage_state().speed_mode, "e2e");
        window.click("usage-speed-inline-toggle", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).usage_state().speed_mode, "decode");

        // Scroll down inside the 1180x840 viewport to bring the expanded Context Hog jump chip into view.
        window.scroll(
            "usage-chart-trend",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-420.))),
            cx,
        );
        window.render_frame(cx);
        // Click top Context Hog quick-jump button (#1) -> jumps to Sessions sub-view and highlights target turn!
        window.click("usage-hog-jump-1", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let usage = view.read(cx).usage_state();
        assert_eq!(
            usage.sub_view,
            antigravity_panel::model::UsageSubView::Sessions
        );
        let highlighted = usage
            .highlighted_turn
            .expect("hog jump must highlight turn");
        assert!(usage.expanded_turns.contains(&highlighted));

        // Verify G3 session search Input exposes accessible label.
        let search = window.find("usage-sessions-search");
        assert!(
            search.label().is_some_and(|l| l.contains("搜索会话")),
            "session search Input must expose aria_label"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn modules_gating_hides_hotspot_and_firefox_by_default_and_surfaces_after_save(
    cx: &mut TestAppContext,
) {
    let disk = Arc::new(Mutex::new(Settings::default()));
    let disk_clone = Arc::clone(&disk);
    let (handle, _view, _calls) =
        open_test_panel_with_settings(cx, DEFAULT_WINDOW_WIDTH, 1100.0, move |action, payload| {
            let mut s = disk_clone.lock().unwrap();
            match action {
                "GetSettings" => {
                    let mut sv = serde_json::to_value(&*s).unwrap();
                    let hs = sv["hotspot"].as_object_mut().unwrap();
                    hs.remove("passphrase");
                    hs.insert("passphrase_configured".into(), json!(false));
                    Ok(json!({
                        "ok": true,
                        "data": {
                            "requested": { "settings": sv, "revision": "rev-mod" },
                            "effective": sv,
                            "error": null,
                            "pending_restart": false
                        }
                    }))
                }
                "UpdateSettings" => {
                    let key = payload["key"].as_str().unwrap_or("");
                    let val = payload["value"].as_bool().unwrap_or(false);
                    if key == "modules.hotspot" {
                        s.modules.hotspot = val;
                    } else if key == "modules.firefox" {
                        s.modules.firefox = val;
                    }
                    Ok(json!({ "ok": true, "data": { "pending_restart": false } }))
                }
                "GetRuntimeComponents" => Ok(json!({
                    "ok": true,
                    "data": {
                        "manifest_version": 1,
                        "components": [],
                        "ready_for_launch": true,
                        "missing_required": []
                    }
                })),
                _ => Ok(json!({ "ok": true, "data": [] })),
            }
        });

    // Default: both optional modules are OFF -> hidden on Overview and in Settings tabs.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("service-row-hotspot").is_none());
        assert!(window.try_find("service-row-firefox").is_none());
        assert!(window.try_find("btn-start-hotspot").is_none());
        assert!(window.try_find("btn-start-firefox").is_none());

        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(SettingsTab::Hotspot.id()).is_none());
        assert!(window.try_find(SettingsTab::FirefoxProfiles.id()).is_none());
        assert!(window.try_find(SettingsTab::Components.id()).is_some());
        assert!(window.try_find(TargetPreset::AppAndFirefox.id()).is_none());
        assert!(window.try_find(TargetPreset::FirefoxOnly.id()).is_none());
        assert!(window.try_find(TargetPreset::AppOnly.id()).is_some());

        // Turn both modules ON and Save.
        window.click("switch-module-hotspot", cx);
        window.click("switch-module-firefox", cx);
        window.render_frame(cx);
        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(SettingsTab::Hotspot.id()).is_some());
        assert!(window.try_find(SettingsTab::FirefoxProfiles.id()).is_some());
        assert!(window.try_find(TargetPreset::AppAndFirefox.id()).is_some());
        assert!(window.try_find(TargetPreset::FirefoxOnly.id()).is_some());

        window.click("nav-overview", cx);
        window.render_frame(cx);
        assert!(window.try_find("service-row-hotspot").is_some());
        assert!(window.try_find("service-row-firefox").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn update_pill_opens_standalone_notes_window_and_dismiss_hides_pill(cx: &mut TestAppContext) {
    let opened_urls = Arc::new(Mutex::new(Vec::<String>::new()));
    let opened_clone = Arc::clone(&opened_urls);
    let calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let calls_clone = Arc::clone(&calls);
    let update_state = Arc::new(Mutex::new(json!({
        "current_version": "0.7.4",
        "latest_version": "0.8.0",
        "latest_tag": "v0.8.0",
        "release_name": "v0.8.0 Open-Source Modular Release",
        "html_url": "https://github.com/grshlogan/antigravity-grsh-launcher/releases/tag/v0.8.0",
        "published_at": "2026-12-22T02:00:00Z",
        "release_notes": "- Unified runtime/data layout\n- Standalone release notes window",
        "release_notes_truncated": false,
        "assets": [
            {
                "name": "Antigravity-Control.exe",
                "size": 57581568u64,
                "browser_download_url": "https://github.com/grshlogan/antigravity-grsh-launcher/releases/download/v0.8.0/Antigravity-Control.exe",
                "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            }
        ],
        "assets_sha256": {},
        "update_available": true,
        "dismissed_version": "",
        "dismissed": false,
        "checked_at_ms": 1797798000000u64,
        "network_route": "direct",
        "last_error": null,
        "cached": false
    })));
    let update_clone = Arc::clone(&update_state);

    let (handle, view, _) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, payload| {
            calls_clone
                .lock()
                .unwrap()
                .push((action.to_string(), payload.clone()));
            match action {
                "GetUpdateState" | "CheckAppUpdate" => {
                    Ok(json!({ "ok": true, "data": *update_clone.lock().unwrap() }))
                }
                "DismissUpdateVersion" => {
                    let mut st = update_clone.lock().unwrap();
                    st["dismissed_version"] = payload["version"].clone();
                    st["dismissed"] = json!(true);
                    Ok(json!({ "ok": true, "data": st.clone() }))
                }
                "UpdateSettings" => Ok(json!({ "ok": true, "data": { "pending_restart": false } })),
                _ => Ok(json!({ "ok": true, "data": {} })),
            }
        },
    );

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.set_url_open_handler_for_test(Arc::new(move |url| {
                opened_clone.lock().unwrap().push(url.to_string());
                Ok(())
            }));
            panel.check_app_update(true, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("titlebar-update-pill").is_some());
        // Double-click guard: opening twice before awaiting must reuse one window.
        window.click("titlebar-update-pill", cx);
        window.click("titlebar-update-pill", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let notes_handle = cx
        .update_window(handle, |_, _, cx| {
            view.read(cx)
                .update_window_handle_for_test()
                .expect("standalone UpdateNotesWindow handle must be recorded")
        })
        .unwrap();

    cx.update_window(notes_handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("update-notes-window").is_some());
        assert!(window.try_find("update-notes-body").is_some());
        assert!(window.try_find("update-notes-assets").is_some());

        window.click("btn-update-open-releases", cx);
        window.click("btn-update-disable-auto", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(notes_handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-update-dismiss", cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert_eq!(
        *opened_urls.lock().unwrap(),
        vec!["https://github.com/grshlogan/antigravity-grsh-launcher/releases/tag/v0.8.0"]
    );
    let recorded = calls.lock().unwrap();
    assert!(recorded.iter().any(|(a, p)| {
        a == "UpdateSettings" && p["key"] == "update.auto_check" && p["value"] == false
    }));
    assert!(
        recorded
            .iter()
            .any(|(a, p)| a == "DismissUpdateVersion" && p["version"] == "0.8.0")
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("titlebar-update-pill").is_none());
        let st = view.read(cx).settings_state();
        assert_eq!(st.baseline.update_dismissed_version, "0.8.0");
        assert_eq!(st.draft.update_dismissed_version, "0.8.0");
        if let Some(req) = st.requested.as_ref() {
            assert_eq!(req.update.dismissed_version, "0.8.0");
        }
        if let Some(eff) = st.effective.as_ref() {
            assert_eq!(eff.update.dismissed_version, "0.8.0");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_components_tab_renders_seven_components_and_handles_install_and_import(
    cx: &mut TestAppContext,
) {
    let settings = Settings::default();
    let sample_components = json!([
        { "id": "mihomo", "display_name": "mihomo Proxy Core", "pinned_version": "v1.19.34", "license": "GPL-3.0", "required": true, "gated_by_module": null, "module_enabled": true, "mode": "download_or_import", "target_slot": "runtime/bin", "entry_rel": "mihomo.exe", "official_page": "https://github.com/MetaCubeX/mihomo/releases/tag/v1.19.34", "download_url": "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.34/mihomo.zip", "can_download": true, "archive_sha256": "5a0231811a80b27477ebdee15684b41946d01afbd2114534e9a4b256125ca147", "installed": false, "installed_path": null, "actual_sha256": null, "expected_sha256": "5a0231811a80b27477ebdee15684b41946d01afbd2114534e9a4b256125ca147", "checksum_matched": null, "status": "missing" },
        { "id": "node", "display_name": "Node.js Runtime (LTS)", "pinned_version": "v24.22.0", "license": "MIT", "required": true, "gated_by_module": null, "module_enabled": true, "mode": "download_or_import", "target_slot": "runtime/bin", "entry_rel": "node.exe", "official_page": "https://nodejs.org/dist/v24.22.0/", "download_url": "https://nodejs.org/dist/v24.22.0/win-x64/node.exe", "can_download": true, "archive_sha256": "ba93f9a70bd86fce3ebbb39ec758501458453467aa92a34a0a3602d1e3fc2b9c", "installed": true, "installed_path": "runtime/bin/node.exe", "actual_sha256": "ba93f9a70bd86fce3ebbb39ec758501458453467aa92a34a0a3602d1e3fc2b9c", "expected_sha256": "ba93f9a70bd86fce3ebbb39ec758501458453467aa92a34a0a3602d1e3fc2b9c", "checksum_matched": true, "status": "installed" },
        { "id": "proxy-hook", "display_name": "Antigravity Proxy Hook", "pinned_version": "v2.6.23", "license": "upstream-see-repo", "required": true, "gated_by_module": null, "module_enabled": true, "mode": "download_or_import", "target_slot": "runtime/components/proxy/v2.6.23-ide-lite", "entry_rel": "version.dll", "official_page": "https://github.com/yuaotian/antigravity-proxy/releases/tag/v2.6.23", "download_url": "https://github.com/yuaotian/antigravity-proxy/releases/download/v2.6.23/hook.zip", "installed": true, "installed_path": "runtime/components/proxy/v2.6.23-ide-lite/version.dll", "actual_sha256": "0c9aed838265efb8d0623c4e89cf1f73750892a6bbc9f6a445e72ad77b98ebd5", "expected_sha256": "0c9aed838265efb8d0623c4e89cf1f73750892a6bbc9f6a445e72ad77b98ebd5", "checksum_matched": true, "status": "installed" },
        { "id": "langpack", "display_name": "Antigravity Chinese Langpack", "pinned_version": "v1.13.0", "license": "MIT", "required": false, "gated_by_module": "langpack", "module_enabled": true, "mode": "download_or_import", "target_slot": "runtime/components/langpack/v1.13.0", "entry_rel": "dict/config.json", "official_page": "https://github.com/CHANPAJN/antigravity-langpack/releases/tag/v1.13.0", "download_url": "https://github.com/CHANPAJN/antigravity-langpack/releases/download/v1.13.0/lp.zip", "installed": true, "installed_path": "runtime/components/langpack/v1.13.0/dict/config.json", "actual_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "expected_sha256": null, "checksum_matched": null, "status": "installed" },
        { "id": "firefox", "display_name": "Mozilla Firefox (Isolated)", "pinned_version": "latest", "license": "MPL-2.0", "required": false, "gated_by_module": "firefox", "module_enabled": false, "mode": "guided_import_or_download", "target_slot": "runtime/firefox", "entry_rel": "firefox.exe", "official_page": "https://www.mozilla.org/firefox/all/", "download_url": "https://download.mozilla.org/?product=firefox-latest-ssl&os=win64&lang=en-US", "installed": false, "installed_path": null, "actual_sha256": null, "expected_sha256": null, "checksum_matched": null, "status": "disabled_by_module" },
        { "id": "app", "display_name": "Google Antigravity Desktop", "pinned_version": "user-provided", "license": "Proprietary (Google LLC)", "required": true, "gated_by_module": null, "module_enabled": true, "mode": "guided_import_only", "target_slot": "runtime/app", "entry_rel": "Antigravity.exe", "official_page": "https://antigravity.google/download", "download_url": null, "installed": false, "installed_path": null, "actual_sha256": null, "expected_sha256": null, "checksum_matched": null, "status": "missing" },
        { "id": "cli", "display_name": "Google Antigravity CLI", "pinned_version": "user-provided", "license": "Proprietary (Google LLC)", "required": false, "gated_by_module": null, "module_enabled": true, "mode": "guided_import_only", "target_slot": "runtime/cli", "entry_rel": "agy.exe", "official_page": "https://antigravity.google/download", "download_url": null, "installed": false, "installed_path": null, "actual_sha256": null, "expected_sha256": null, "checksum_matched": null, "status": "missing" }
    ]);

    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        1200.,
        move |action, payload| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-comp" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetRuntimeComponents" => Ok(json!({
                "ok": true,
                "data": {
                    "manifest_version": 1,
                    "components": sample_components,
                    "ready_for_launch": false,
                    "missing_required": ["mihomo", "app"]
                }
            })),
            "VerifyRuntimeComponents" => Ok(json!({
                "ok": true,
                "data": {
                    "manifest_version": 1,
                    "components": sample_components,
                    "all_required_ready": false,
                    "issues": [{ "id": "mihomo", "code": "COMPONENT_MISSING", "message": "缺少必需组件 mihomo。" }]
                }
            })),
            "InstallRuntimeComponent" => Ok(json!({
                "ok": true,
                "data": { "id": payload["id"], "installed": true, "warnings": [] }
            })),
            "ImportRuntimeComponent" => Ok(json!({
                "ok": true,
                "data": {
                    "id": payload["id"],
                    "installed": true,
                    "checksum_matched": false,
                    "warnings": [{ "code": "CHECKSUM_DIFFERS_FROM_PINNED", "message": "校验和与固定基准不同。" }]
                }
            })),
            _ => Ok(json!({ "ok": true, "data": [] })),
        },
    );

    // Load components and verify Overview missing-component banner navigates to Components tab.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| panel.reload_runtime_components(cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("overview-missing-components-banner")
                .is_some()
        );
        window.click("btn-goto-runtime-components", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings_state().active_tab,
            SettingsTab::Components
        );
        for row_id in [
            "component-row-mihomo",
            "component-row-node",
            "component-row-proxy-hook",
            "component-row-langpack",
            "component-row-firefox",
            "component-row-app",
            "component-row-cli",
        ] {
            assert!(window.try_find(row_id).is_some(), "missing {row_id}");
        }
        // Only components with verified archive checksums/can_download expose the download button.
        assert!(window.try_find("btn-component-install-mihomo").is_some());
        assert!(
            window
                .try_find("btn-component-install-proxy-hook")
                .is_none()
        );
        assert!(window.try_find("btn-component-install-langpack").is_none());
        // Accessible button labels include the component name for UIA disambiguation.
        assert_eq!(
            window
                .find_by_label("官方下载校验 · mihomo Proxy Core")
                .path()
                .last(),
            Some(&gpui_kit::ElementId::from("btn-component-install-mihomo"))
        );
        assert_eq!(
            window
                .find_by_label("本地离线导入 · Google Antigravity Desktop")
                .path()
                .last(),
            Some(&gpui_kit::ElementId::from("btn-component-import-app"))
        );
        // Verify & Download mihomo.
        window.click("btn-components-verify", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("components-verify-issues").is_some());
        window.click("btn-component-install-mihomo", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Successful install clears stale verification issues.
        assert!(window.try_find("components-verify-issues").is_none());
        window.click("btn-component-import-app", cx);
        window.render_frame(cx);
        assert!(window.try_find("modal-import-component").is_some());
        view.update(cx, |panel, cx| {
            panel.set_component_import_path_input("D:/Downloads/Antigravity", window, cx);
        });
        window.render_frame(cx);
        window.click("btn-modal-import-component-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-import-component").is_none());
        assert!(window.try_find("components-warnings").is_some());
    })
    .unwrap();

    let recorded = calls.lock().unwrap();
    assert!(recorded.iter().any(|(a, _)| a == "VerifyRuntimeComponents"));
    assert!(
        recorded
            .iter()
            .any(|(a, p)| a == "InstallRuntimeComponent" && p["id"] == "mihomo")
    );
    assert!(recorded.iter().any(|(a, p)| {
        a == "ImportRuntimeComponent"
            && p["id"] == "app"
            && p["source_path"] == "D:/Downloads/Antigravity"
    }));
}

#[gpui_kit::test]
fn accounts_page_auto_refreshes_ledger_after_next_due_grace_window(cx: &mut TestAppContext) {
    let ledger_calls = Arc::new(Mutex::new(0usize));
    let ledger_calls_clone = Arc::clone(&ledger_calls);
    let past_due = 1_700_000_000_000u64;
    let refreshed_due = 1_900_000_000_000u64;

    let (mut dash, _) = antigravity_panel::usage_state::sample_mock_dashboard();
    let mut initial_ledger = dash.ledger.clone().unwrap();
    initial_ledger.quota_auto_cli = true;
    initial_ledger.auto_probe_status = Some(antigravity_panel::model::UsageAutoProbeStatus {
        interval_min: 5,
        next_due_ms: Some(past_due),
        last_success_ms: Some(past_due - 300_000),
        ..Default::default()
    });
    dash.ledger = Some(initial_ledger.clone());
    let updated_ledger = {
        let mut l = initial_ledger.clone();
        l.auto_probe_status = Some(antigravity_panel::model::UsageAutoProbeStatus {
            interval_min: 5,
            next_due_ms: Some(refreshed_due),
            last_success_ms: Some(past_due + 1_000),
            ..Default::default()
        });
        l
    };

    let (handle, view, _calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, _| match action {
            "GetUsageDashboard" => Ok(json!({ "ok": true, "data": dash })),
            "GetUsageLedger" => {
                let mut count = ledger_calls_clone.lock().unwrap();
                *count += 1;
                Ok(json!({ "ok": true, "data": &updated_ledger }))
            }
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": Settings::default(), "revision": "rev-acc" },
                    "effective": Settings::default(),
                    "error": null,
                    "pending_restart": false
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.click("nav-usage-accounts", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let count_after_load = *ledger_calls.lock().unwrap();
    assert_eq!(
        count_after_load, 0,
        "reload_usage_dashboard must consume embedded ledger instead of firing redundant GetUsageLedger"
    );

    // Trigger quiet refresh past the grace buffer and verify next_due_ms advances.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.refresh_usage_ledger_quietly(past_due + 15_000, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert_eq!(*ledger_calls.lock().unwrap(), 1);
    cx.update_window(handle, |_, _, cx| {
        assert_eq!(
            view.read(cx)
                .usage_state()
                .ledger
                .auto_probe_status
                .as_ref()
                .and_then(|s| s.next_due_ms),
            Some(refreshed_due)
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_local_parse_redacts_proxy_credentials_and_blocks_placeholder_overwrite(
    cx: &mut TestAppContext,
) {
    let initial = Settings {
        bootstrap: ag_settings::Bootstrap {
            proxy_url: "http://***@127.0.0.1:7890".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let (handle, view, calls) = open_test_panel_with_settings(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        move |action, _| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": initial, "revision": "rev-redact" },
                    "effective": initial,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetRuntimeComponents" => Ok(json!({
                "ok": true,
                "data": {
                    "manifest_version": 1,
                    "components": [],
                    "ready_for_launch": false,
                    "missing_required": []
                }
            })),
            _ => Ok(json!({ "ok": true, "data": [] })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 1. Malformed scheme with embedded credentials must redact value_preview on LOCAL_PARSE.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed(
                "update.proxy_url",
                "socks4://user:SuperSecret@127.0.0.1:7890".into(),
                cx,
            );
        });
        window.render_frame(cx);
        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let st = view.read(cx).settings_state();
        assert_eq!(st.last_batch_results.len(), 1);
        let item = &st.last_batch_results[0];
        assert!(!item.ok);
        assert_eq!(
            item.error.as_ref().map(|e| e.code.as_str()),
            Some("LOCAL_PARSE")
        );
        assert_eq!(item.value_preview, "socks4://***@127.0.0.1:7890");
        assert!(!item.value_preview.contains("SuperSecret"));
        assert!(!item.value_preview.contains("user:"));

        // 2. Editing only the port of a redacted placeholder must fail locally without saving ***@.
        view.update(cx, |panel, cx| {
            panel.on_settings_field_changed("update.proxy_url", String::new(), cx);
            panel.on_settings_field_changed(
                "bootstrap.proxy_url",
                "http://***@127.0.0.1:7891".into(),
                cx,
            );
        });
        window.render_frame(cx);
        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, _, cx| {
        let st = view.read(cx).settings_state();
        assert_eq!(st.last_batch_results.len(), 1);
        let item = &st.last_batch_results[0];
        assert_eq!(item.key, "bootstrap.proxy_url");
        assert_eq!(
            item.error.as_ref().map(|e| e.code.as_str()),
            Some("LOCAL_PARSE")
        );
        assert!(
            item.error
                .as_ref()
                .is_some_and(|e| e.message.contains("***@"))
        );
    })
    .unwrap();

    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(action, _)| action == "UpdateSettings"),
        "neither LOCAL_PARSE case may dispatch UpdateSettings"
    );
}

#[gpui_kit::test]
fn pure_cli_mode_hides_app_and_shows_cli_integration_card(cx: &mut TestAppContext) {
    let pure_cli_modules = ag_settings::Modules {
        app: false,
        hotspot: false,
        firefox: false,
        langpack: true,
        usage: true,
    };
    let settings = Settings {
        modules: pure_cli_modules.clone(),
        ..Default::default()
    };
    let (handle, view, _calls) =
        open_test_panel_with_settings(cx, 1280.0, 1100.0, move |action, _payload| match action {
            "GetSettings" => Ok(json!({
                "ok": true,
                "message": "ok",
                "data": {
                    "requested": { "settings": settings, "revision": "abcdef0123456789" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "GetIntegrity" => Ok(json!({ "ok": true, "data": [] })),
            "ListProfiles" => Ok(json!({ "ok": true, "data": [] })),
            "ListProxyProfiles" => Ok(json!({ "ok": true, "data": [] })),
            "GetRuntimeComponents" => Ok(json!({
                "ok": true,
                "data": {
                    "components": [],
                    "ready_for_launch": true,
                    "missing_required": []
                }
            })),
            "GetCliIntegration" => Ok(json!({
                "ok": true,
                "data": {
                    "shim_path": "ag-cli.exe",
                    "shim_present": true,
                    "cli_path": "runtime/cli/agy.exe",
                    "cli_present": true,
                    "portable_enabled": true,
                    "portable_home_dir": "data/antigravity-home",
                    "force_file_token_storage": true,
                    "app_module_enabled": false,
                    "proxy_running": true,
                    "cli_auth_state": "not_signed_in",
                    "cli_token_file_present": false,
                    "login_command": "\"ag-cli.exe\" --ag-no-server login --no-browser",
                    "pebrel_command": "\"ag-cli.exe\""
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        });

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.set_modules_for_test(pure_cli_modules.clone(), cx);
            panel.apply_event(
                Event::Status(Ok(CoreStatus {
                    app_module_enabled: false,
                    cli_ready: true,
                    proxy_running: true,
                    listeners_ready: true,
                    ..CoreStatus::default()
                })),
                window,
                cx,
            );
            panel.reload_cli_integration(cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("service-row-app").is_none());
        assert!(window.try_find("service-row-langpack").is_none());
        assert!(window.try_find("service-row-cli-mode").is_some());
        assert!(window.try_find("btn-overview-cli-copy-pebrel").is_some());
        assert!(window.try_find("btn-overview-cli-copy-login").is_some());

        view.update(cx, |panel, cx| {
            panel.goto_settings_tab(SettingsTab::General, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("settings-tab-langpack").is_none());
        assert!(window.try_find("switch-module-app").is_some());

        view.update(cx, |panel, cx| {
            panel.goto_settings_tab(SettingsTab::Components, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("card-cli-integration").is_some());
        assert!(window.try_find("cli-pure-mode-pill").is_some());
        assert!(window.try_find("cli-auth-status-badge").is_some());
        assert!(window.try_find("btn-cli-copy-pebrel").is_some());
        assert!(window.try_find("btn-cli-copy-login").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn solo_exact_mode_bar_and_non_family_account_visibility(cx: &mut TestAppContext) {
    let (mut dash, _) = antigravity_panel::usage_state::sample_mock_dashboard();
    let ledger = dash.ledger.as_mut().expect("mock ledger");
    ledger.accounts.clear();
    ledger
        .accounts
        .push(antigravity_panel::model::UsageAccountSummary {
            id: "ultra-fam".into(),
            label: "Ultra 家庭组".into(),
            tier: "ultra".into(),
            is_family_pool: true,
            share_budget_pct: 50.0,
            is_currently_solo: true,
            active_solo_window_id: Some("sw-1".into()),
            manual_weekly_pool_usd: Some(2400.0),
            effective_manual_weekly_pool_usd: 2400.0,
            family_share_5h_bucket: Some("gemini".into()),
            family_share_5h: Some(antigravity_panel::model::UsageFamilyShare {
                window: "5h".into(),
                pool_used_delta_pct: 20.0,
                my_est_pct: 20.0,
                others_est_pct: 0.0,
                budget_pct: 50.0,
                level: "ok".into(),
                precision: "exact_solo".into(),
                formula_id: "manual_reference".into(),
                truncated_by_pool_cap: false,
            }),
            family_share_models: vec![
                antigravity_panel::model::UsageCalibrationEstimate {
                    formula_id: "manual_reference".into(),
                    calibration_method: "manual_reference".into(),
                    label: "手动参考周池".into(),
                    window: "5h".into(),
                    bucket: "gemini".into(),
                    pool_capacity_usd_est: 2400.0,
                    sample_count: 0,
                    pool_used_delta_pct: 20.0,
                    my_est_pct: 10.0,
                    others_est_pct: 10.0,
                    budget_pct: 50.0,
                    level: "ok".into(),
                    precision: "estimated".into(),
                    truncated_by_pool_cap: true,
                    ..Default::default()
                },
                antigravity_panel::model::UsageCalibrationEstimate {
                    formula_id: "solo_window_calibrated".into(),
                    calibration_method: "solo_window_linear".into(),
                    label: "本账号独享反推".into(),
                    window: "5h".into(),
                    bucket: "gemini".into(),
                    pool_capacity_usd_est: 2000.0,
                    sample_count: 3,
                    pool_used_delta_pct: 20.0,
                    my_est_pct: 12.0,
                    others_est_pct: 8.0,
                    budget_pct: 50.0,
                    level: "ok".into(),
                    precision: "estimated".into(),
                    truncated_by_pool_cap: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
    ledger
        .accounts
        .push(antigravity_panel::model::UsageAccountSummary {
            id: "pro-solo".into(),
            label: "Pro 独享号".into(),
            tier: "pro".into(),
            is_family_pool: false,
            share_budget_pct: 100.0,
            is_currently_solo: true,
            active_solo_window_id: Some("sw-2".into()),
            effective_manual_weekly_pool_usd: 400.0,
            family_share_models: vec![antigravity_panel::model::UsageCalibrationEstimate {
                formula_id: "solo_window_calibrated".into(),
                calibration_method: "solo_window_linear".into(),
                label: "本账号独享反推".into(),
                window: "5h".into(),
                bucket: "gemini".into(),
                pool_capacity_usd_est: 420.0,
                sample_count: 2,
                pool_used_delta_pct: 15.0,
                my_est_pct: 9.0,
                others_est_pct: 6.0,
                budget_pct: 100.0,
                level: "ok".into(),
                precision: "estimated".into(),
                truncated_by_pool_cap: false,
                ..Default::default()
            }],
            ..Default::default()
        });
    let ledger_clone = ledger.clone();

    let (handle, _view, _calls) =
        open_test_panel_with_settings(cx, 1280.0, 1100.0, move |action, _| match action {
            "GetUsageDashboard" => Ok(json!({ "ok": true, "data": dash })),
            "GetUsageLedger" => Ok(json!({ "ok": true, "data": ledger_clone })),
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": Settings::default(), "revision": "rev-solo" },
                    "effective": Settings::default(),
                    "error": null,
                    "pending_restart": false
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        });

    cx.update_window(handle, |_, window, cx| {
        window.click("nav-usage-accounts", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let fam_5h = window
            .find("usage-family-bar-ultra-fam-5h")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            fam_5h.contains("20.0%/50.0%") && fam_5h.contains("独享直信"),
            "active solo bar must display exact_solo 20.0%/50.0%, got: {fam_5h}"
        );
        assert!(
            !fam_5h.contains("10.0%") && !fam_5h.contains("12.0%") && !fam_5h.contains("估算"),
            "active solo bar must not display shared-pool estimate, got: {fam_5h}"
        );
        assert!(
            window
                .try_find("usage-calib-truncated-ultra-fam-5h")
                .is_none()
        );
        assert!(
            window
                .try_find("btn-usage-calib-ultra-fam-manual_reference")
                .is_some()
        );
        assert!(
            window
                .try_find("btn-usage-calib-ultra-fam-solo_window_calibrated")
                .is_some()
        );

        assert!(window.try_find("usage-family-bar-pro-solo").is_some());
        assert!(
            window
                .try_find("btn-usage-calib-pro-solo-solo_window_calibrated")
                .is_some()
        );
        let solo_5h = window
            .find("usage-family-bar-pro-solo-5h")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            solo_5h.contains("15.0%/100.0%") && solo_5h.contains("独享直信"),
            "non-family solo account must render exact_solo bar, got: {solo_5h}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn disabling_app_module_reconciles_target_preset_and_cli_notice_clears(cx: &mut TestAppContext) {
    let mut initial = Settings::default();
    initial.modules.app = true;
    initial.modules.firefox = false;
    initial.lifecycle.default_targets = vec!["app".into()];
    let disk = Arc::new(Mutex::new(initial));
    let disk_clone = Arc::clone(&disk);
    let saved_calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let saved_clone = Arc::clone(&saved_calls);

    let (handle, view, _calls) =
        open_test_panel_with_settings(cx, DEFAULT_WINDOW_WIDTH, 1100.0, move |action, payload| {
            let mut s = disk_clone.lock().unwrap();
            match action {
                "GetSettings" => {
                    let mut sv = serde_json::to_value(&*s).unwrap();
                    let hs = sv["hotspot"].as_object_mut().unwrap();
                    hs.remove("passphrase");
                    hs.insert("passphrase_configured".into(), json!(false));
                    Ok(json!({
                        "ok": true,
                        "data": {
                            "requested": { "settings": sv, "revision": "rev-preset" },
                            "effective": sv,
                            "error": null,
                            "pending_restart": false
                        }
                    }))
                }
                "UpdateSettings" => {
                    let key = payload["key"].as_str().unwrap_or("");
                    saved_clone
                        .lock()
                        .unwrap()
                        .push((key.to_string(), payload["value"].clone()));
                    if key == "modules.app" {
                        s.modules.app = payload["value"].as_bool().unwrap_or(true);
                    } else if key == "lifecycle.default_targets" {
                        s.lifecycle.default_targets = payload["value"]
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                    }
                    Ok(json!({ "ok": true, "data": { "pending_restart": false } }))
                }
                "GetCliIntegration" => Ok(json!({
                    "ok": true,
                    "data": {
                        "shim_path": "ag-cli.exe",
                        "shim_present": true,
                        "cli_path": "runtime/cli/agy.exe",
                        "cli_present": true,
                        "portable_enabled": true,
                        "portable_home_dir": "data/antigravity-home",
                        "force_file_token_storage": true,
                        "app_module_enabled": s.modules.app,
                        "proxy_running": false,
                        "cli_auth_state": "not_signed_in",
                        "cli_token_file_present": false,
                        "login_command": "\"ag-cli.exe\" --ag-no-server login --no-browser",
                        "pebrel_command": "\"ag-cli.exe\""
                    }
                })),
                _ => Ok(json!({ "ok": true, "data": [] })),
            }
        });

    cx.update_window(handle, |_, window, cx| {
        window.click("nav-settings", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings_state().draft.default_targets,
            TargetPreset::AppOnly
        );
        window.click("switch-module-app", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).settings_state().draft.default_targets,
            TargetPreset::CoreOnly
        );
        window.click("btn-settings-save", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let recorded = saved_calls.lock().unwrap();
    assert!(
        recorded
            .iter()
            .any(|(k, v)| k == "lifecycle.default_targets" && v == &json!([])),
        "saving after disabling modules.app must reconcile default_targets to []: {recorded:?}"
    );
    drop(recorded);

    // Navigate to Components tab, trigger CLI copy notice, then advance clock 4s to auto-clear.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.goto_settings_tab(SettingsTab::Components, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-cli-copy-login", cx);
        window.render_frame(cx);
        assert!(window.try_find("cli-copied-notice").is_some());
    })
    .unwrap();

    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(4));
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("cli-copied-notice").is_none(),
            "cli-copied-notice must auto-clear after 4s"
        );

        // R04-N01: Direct Settings tab click clears cli_copied_notice immediately.
        window.click("btn-cli-copy-login", cx);
        window.render_frame(cx);
        assert!(window.try_find("cli-copied-notice").is_some());
        window.click(SettingsTab::General.id(), cx);
        window.render_frame(cx);
        window.click(SettingsTab::Components.id(), cx);
        window.render_frame(cx);
        assert!(
            window.try_find("cli-copied-notice").is_none(),
            "direct Settings tab click must clear cli_copied_notice"
        );
    })
    .unwrap();
}
