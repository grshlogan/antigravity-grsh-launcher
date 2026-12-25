use crate::{
    backend::{Action, Event},
    model::{
        CoreStatus, UsageAccountSummary, UsageDashboard, UsageFamilyShare, UsageLedger,
        UsageSessionDetail, fingerprint_short_display, fmt_account_display, fmt_opt_ms_sec,
        fmt_opt_pct, fmt_opt_tokens, fmt_opt_tps, format_native_session_heading,
        lifecycle_event_label, lifecycle_state_label, precision_badge_text, session_short_code,
    },
    panel::{ActionDispatcher, ControlPanelView, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH},
    settings_state::SettingsDispatcher,
    state::{ElevationDialog, Page, PanelState, SemanticTone},
    theme::{install_panel_theme, panel_theme_color_hex},
    usage_charts::{is_ttl_warning, translate_ttl_source},
    usage_settings::{
        CAPSULE_SLOT_OPTIONS, family_share_tone, format_auto_probe_status_summary,
        format_calibration_fit_meta, format_solo_window_range, parse_action_error,
        parse_manual_weekly_pool_usd, parse_solo_window_datetime_ms, parse_yyyy_mm_dd_utc_ms,
        resolve_display_family_share, validate_auto_match_fingerprint, validate_capsule_thresholds,
        validate_price_override_row, validate_quota_probe_interval_min, validate_solo_window_form,
        validate_solo_window_submission, validate_usage_account_form, validate_usd_cny_rate,
    },
    usage_state::{UsagePageState, sample_mock_dashboard},
};
use gpui_kit::{
    AppContext as _, Bounds, Entity, Role, TestAppContext, WindowBounds, WindowOptions,
    component::ThemeMode, px, size, test::TestWindowExt as _,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[test]
fn precision_badge_text_maps_exact_and_estimated_explicitly() {
    assert_eq!(precision_badge_text("exact"), "精确");
    assert_eq!(precision_badge_text("EXACT"), "精确");
    assert_eq!(precision_badge_text("estimated"), "估算");
    assert_eq!(precision_badge_text("ESTIMATED"), "估算");
    assert_eq!(precision_badge_text("local-opt"), "估算");
    assert_eq!(precision_badge_text(""), "估算");
}

#[test]
fn null_metric_discipline_renders_em_dash_and_never_zero() {
    assert_eq!(fmt_opt_tokens(None), "—");
    assert_ne!(fmt_opt_tokens(None), "0");
    assert_eq!(fmt_opt_tokens(Some(0)), "0");
    assert_eq!(fmt_opt_tokens(Some(14_800)), "14.8K");
    assert_eq!(fmt_opt_tokens(Some(2_840_000)), "2.84M");

    assert_eq!(fmt_opt_ms_sec(None), "—");
    assert_eq!(fmt_opt_ms_sec(Some(f64::NAN)), "—");
    assert_eq!(fmt_opt_ms_sec(Some(-5.0)), "—");
    assert_eq!(fmt_opt_ms_sec(Some(890.0)), "890ms");
    assert_eq!(fmt_opt_ms_sec(Some(1_450.0)), "1.45s");

    assert_eq!(fmt_opt_tps(None), "—");
    assert_eq!(fmt_opt_tps(Some(f64::INFINITY)), "—");
    assert_eq!(fmt_opt_tps(Some(-1.0)), "—");
    assert_eq!(fmt_opt_tps(Some(58.24)), "58.2 t/s");

    assert_eq!(fmt_opt_pct(None), "—");
    assert_eq!(fmt_opt_pct(Some(f64::NAN)), "—");
    assert_ne!(fmt_opt_pct(None), "0%");
    assert_eq!(fmt_opt_pct(Some(68.0)), "68.0%");
}

#[test]
fn unattributed_and_known_account_display_labels() {
    assert_eq!(fmt_account_display("unattributed", &[]), "未归属");
    assert_eq!(fmt_account_display("UNATTRIBUTED", &[]), "未归属");
    assert_eq!(fmt_account_display("", &[]), "未归属");
    assert_eq!(fmt_account_display("   ", &[]), "未归属");

    let accounts = vec![
        UsageAccountSummary {
            id: "ultra-family".into(),
            label: "Ultra 20x 三人家庭组".into(),
            tier: "ultra".into(),
            is_family_pool: true,
            share_budget_pct: 33.3,
            attributed_tokens_total: 100_000,
            attributed_cost_usd_est: 0.45,
            ..Default::default()
        },
        UsageAccountSummary {
            id: "blank-label".into(),
            label: "   ".into(),
            tier: "pro".into(),
            is_family_pool: false,
            share_budget_pct: 100.0,
            ..Default::default()
        },
    ];
    assert_eq!(
        fmt_account_display("ultra-family", &accounts),
        "Ultra 20x 三人家庭组"
    );
    assert_eq!(fmt_account_display("blank-label", &accounts), "blank-label");
    assert_eq!(fmt_account_display("removed-id", &accounts), "removed-id");
}

#[test]
fn core_status_hotspot_gateway_deserialization_and_reset_hotspot_state_guards() {
    let unready_status: CoreStatus = serde_json::from_str(
        r#"{
            "proxy_running": true,
            "listeners_ready": true,
            "hotspot_running": true,
            "hotspot_session_active": true,
            "hotspot_mode": "proxy",
            "hotspot_state": "on",
            "hotspot_gateway_ready": false,
            "hotspot_gateway_ip": "169.254.42.19"
        }"#,
    )
    .expect("deserialize CoreStatus with APIPA hotspot gateway");
    assert_eq!(unready_status.hotspot_state, "on");
    assert!(!unready_status.hotspot_gateway_ready);
    assert_eq!(unready_status.hotspot_gateway_ip, "169.254.42.19");

    let mut panel = PanelState {
        status_known: true,
        status: unready_status,
        ..PanelState::default()
    };
    assert!(panel.hotspot_gateway_unready());
    assert!(panel.can_reset_hotspot());

    // Busy lock blocks ResetHotspot.
    panel.busy = true;
    assert!(!panel.can_reset_hotspot());
    panel.busy = false;

    // Proxy-mode ResetHotspot requires running core with ready listeners (never falls back to direct).
    panel.status.listeners_ready = false;
    assert!(!panel.can_reset_hotspot());

    // Normal-mode ResetHotspot does not require main proxy core.
    panel.status.hotspot_mode = "normal".into();
    panel.status.proxy_running = false;
    assert!(panel.can_reset_hotspot());

    // Healthy gateway (192.168.137.1) clears unready warning and hides reset guard.
    panel.status.hotspot_gateway_ready = true;
    panel.status.hotspot_gateway_ip = "192.168.137.1".into();
    assert!(!panel.hotspot_gateway_unready());
    assert!(!panel.can_reset_hotspot());

    // Off state is not gateway-unready.
    panel.status.hotspot_state = "off".into();
    panel.status.hotspot_gateway_ready = false;
    panel.status.hotspot_gateway_ip.clear();
    assert!(!panel.hotspot_gateway_unready());
    assert!(!panel.can_reset_hotspot());
}

#[test]
fn contract_v1_usage_dashboard_deserializes_ten_categories_baseline_and_subsplit() {
    let raw = r#"{
        "schema_version": 1,
        "generated_at_ms": 1797731000000,
        "index_stale": false,
        "speed_mode": "e2e",
        "filters": { "range": "7d", "model": "", "account_id": "", "workspace": "", "search": "" },
        "kpis": {
            "precision_tokens": "exact",
            "precision_cost": "estimated",
            "sessions_count": 4,
            "requests_count": 32,
            "fresh_input_tokens": 120000,
            "cache_write_tokens": 45000,
            "cache_read_tokens": 980000,
            "visible_output_tokens": 64000,
            "thinking_tokens": 31000,
            "billed_output_tokens": 95000,
            "total_tokens": 1240000,
            "cache_hit_rate": 89.1,
            "cache_saved_tokens": 882000,
            "ttft_latest_ms": null,
            "ttft_p50_ms": 940.0,
            "ttft_p95_ms": 2150.0,
            "latency_p50_ms": 4200.0,
            "tps_e2e_weighted": 55.4,
            "tps_decode_weighted": null,
            "recent_15m_tps_e2e": null,
            "recent_15m_tps_decode": null,
            "recent_15m_samples": 0,
            "recent_fallback_used": true,
            "cost_usd_est": 3.42,
            "cost_cny_est": 24.62,
            "cache_saved_usd_est": 5.10,
            "cache_wasted_tokens_est": 18000,
            "filtered_speed_samples": 3
        },
        "active_context": {
            "session_id": "sess-contract-check",
            "model_id": "gemini-2.5-pro",
            "model_display": "Gemini 2.5 Pro",
            "current_tokens": 200000,
            "effective_limit": 256000,
            "auto_compact_limit": 512000,
            "model_window_limit": 1000000,
            "limit_source": "default",
            "fill_pct": 78.125,
            "precision_total": "exact",
            "precision_breakdown": "estimated",
            "categories": {
                "systemPrompt": 15000,
                "mcpTools": 20000,
                "skills": 10000,
                "userMessages": 12000,
                "assistant": 25000,
                "thinking": 18000,
                "files": 45000,
                "terminal": 20000,
                "web": 5000,
                "summary": 8000,
                "unexposedBaseline": 22000
            },
            "tool_output_subsplit": {
                "command": 20000,
                "file_read": 45000,
                "search": 5000,
                "mcp": 9000,
                "other": 3000
            },
            "top_hogs": [
                {
                    "label": "读取契约文档",
                    "detail": "read_file",
                    "tool": "read_file",
                    "category": "files",
                    "tokens_est": 18400,
                    "turn": 2,
                    "step_index": 5
                }
            ],
            "ttl_remaining_sec": null,
            "ttl_source": "prior",
            "compact_roi": {
                "events_count": 2,
                "avg_freed_pct": 58.5,
                "growth_per_turn": 13200.0,
                "est_turns_left": 5,
                "recommend_compact": true
            }
        }
    }"#;

    let dashboard: UsageDashboard =
        serde_json::from_str(raw).expect("deserialize Contract §4.1 UsageDashboard");
    assert_eq!(dashboard.schema_version, 1);
    assert!(dashboard.kpis.ttft_latest_ms.is_none());
    assert!(dashboard.kpis.tps_decode_weighted.is_none());
    assert_eq!(fmt_opt_ms_sec(dashboard.kpis.ttft_latest_ms), "—");
    assert_eq!(fmt_opt_tps(dashboard.kpis.tps_decode_weighted), "—");

    let cats = &dashboard.active_context.categories;
    let segments = cats.ordered_segments();
    assert_eq!(segments.len(), 11);
    assert_eq!(segments[10], ("未暴露基线", 22_000, true));
    assert_eq!(cats.sum(), 200_000);

    let sub = &dashboard.active_context.tool_output_subsplit;
    assert_eq!(
        (sub.command, sub.file_read, sub.search, sub.mcp, sub.other),
        (20_000, 45_000, 5_000, 9_000, 3_000)
    );
}

#[test]
fn contract_v1_session_detail_and_ledger_family_share_33_3_pct_warnings() {
    let session_raw = r#"{
        "session_id": "sess-parent-01",
        "title": "多子代理并行构建",
        "workspace": "antigravity",
        "account_id": "unattributed",
        "model_display": "Claude Opus 4.6",
        "parent_session_id": null,
        "subagent_count": 1,
        "turns_count": 1,
        "total_tokens": 96000,
        "cache_hit_rate": 82.0,
        "avg_ttft_ms": null,
        "tps_e2e": 44.5,
        "tps_decode": null,
        "current_context": 92000,
        "cost_usd_est": 1.28,
        "compactions": [
            {
                "step_index": 3,
                "ts_ms": 1797730000000,
                "before_tokens": 210000,
                "after_tokens": 84000,
                "freed_tokens": 126000,
                "freed_pct": 60.0,
                "summary_tokens": 7200,
                "recovery_turns": 2
            }
        ],
        "subagents": [
            {
                "session_id": "sess-child-g4",
                "role": "Usage Accounts Engineer",
                "model_display": "Claude Opus 4.6",
                "total_tokens": 38000,
                "turns_count": 1
            }
        ],
        "turns": [
            {
                "turn_number": 1,
                "prompt_title": "实现双账号与三人家庭池卡片",
                "ts_ms": 1797730100000,
                "steps": [
                    {
                        "step_index": 1,
                        "ts_ms": 1797730105000,
                        "model_id": "claude-opus-4-6",
                        "model_display": "Claude Opus 4.6",
                        "fresh_input": 16000,
                        "cache_write": null,
                        "cache_read": 76000,
                        "visible_output": 2800,
                        "thinking": 1200,
                        "billed_output": 4000,
                        "total_tokens": 96000,
                        "context_tokens": 92000,
                        "delta_context": 16000,
                        "ttft_ms": null,
                        "decode_ms": null,
                        "latency_ms": 8900.0,
                        "tps_e2e": 44.5,
                        "tps_decode": null,
                        "speed_regime_used": "e2e",
                        "filter_reason": "buffered_tool_collapse",
                        "cache_event": "hit",
                        "cache_cause_label": null,
                        "wasted_tokens_est": null
                    }
                ]
            }
        ]
    }"#;

    let detail: UsageSessionDetail =
        serde_json::from_str(session_raw).expect("deserialize Contract §4.2 UsageSessionDetail");
    assert_eq!(fmt_account_display(&detail.account_id, &[]), "未归属");
    assert_eq!(detail.subagents.len(), 1);
    assert_eq!(detail.compactions.len(), 1);
    assert!(detail.turns[0].steps[0].cache_write.is_none());
    assert!(detail.turns[0].steps[0].ttft_ms.is_none());

    let ledger_raw = r#"{
        "active_account_id": "ultra-3p-family",
        "quota_auto_cli": false,
        "usd_cny_rate": 7.25,
        "pricing_overrides": [
            {
                "model_pattern": "claude-opus-4-6",
                "input_per_m": 15.0,
                "cache_write_per_m": 18.75,
                "cache_read_per_m": 1.5,
                "output_per_m": 75.0
            }
        ],
        "accounts": [
            {
                "id": "ultra-3p-family",
                "label": "Ultra 20x 三人家庭组",
                "tier": "ultra",
                "is_family_pool": true,
                "share_budget_pct": 33.3,
                "attributed_tokens_total": 4200000,
                "attributed_cost_usd_est": 14.80,
                "latest_quota_5h": {
                    "id": "q-2",
                    "account_id": "ultra-3p-family",
                    "bucket": "gemini",
                    "window": "5h",
                    "remaining_pct": 48.0,
                    "reset_time_iso": "2026-12-20T08:00:00Z",
                    "recorded_at_ms": 1797730800000,
                    "source": "manual"
                },
                "latest_quota_weekly": null,
                "family_share": {
                    "window": "5h",
                    "pool_used_delta_pct": 52.0,
                    "my_est_pct": 29.0,
                    "others_est_pct": 23.0,
                    "budget_pct": 33.3,
                    "level": "warn",
                    "precision": "estimated"
                }
            }
        ],
        "unattributed_sessions": 2,
        "unattributed_tokens": 510000,
        "quota_snapshots": []
    }"#;

    let ledger: UsageLedger =
        serde_json::from_str(ledger_raw).expect("deserialize Contract §4.4 UsageLedger");
    assert_eq!(ledger.active_account_id, "ultra-3p-family");
    assert_eq!(ledger.pricing_overrides.len(), 1);
    let acc = &ledger.accounts[0];
    assert!(acc.is_family_pool);
    assert!((acc.share_budget_pct - 33.3).abs() < 1e-6);
    assert!(acc.latest_quota_weekly.is_none());
    assert_eq!(
        fmt_opt_pct(acc.latest_quota_weekly.as_ref().map(|q| q.remaining_pct)),
        "—"
    );
    assert_eq!(
        family_share_tone(acc.share_budget_pct, acc.family_share.as_ref()),
        SemanticTone::Warning
    );

    // Over 33.3% budget escalates tone to Danger (coral red).
    let over_share = UsageFamilyShare {
        window: "5h".into(),
        pool_used_delta_pct: 60.0,
        my_est_pct: 36.2,
        others_est_pct: 23.8,
        budget_pct: 33.3,
        level: "over".into(),
        precision: "estimated".into(),
        formula_id: "builtin_default".into(),
        truncated_by_pool_cap: false,
    };
    assert_eq!(
        family_share_tone(33.3, Some(&over_share)),
        SemanticTone::Danger
    );

    // Healthy < 80% of 33.3% (< 26.64%) stays Success, None stays Neutral.
    let ok_share = UsageFamilyShare {
        my_est_pct: 18.0,
        level: "ok".into(),
        ..over_share
    };
    assert_eq!(
        family_share_tone(33.3, Some(&ok_share)),
        SemanticTone::Success
    );
    assert_eq!(family_share_tone(33.3, None), SemanticTone::Neutral);

    // Mock sample builder also roundtrips cleanly through JSON.
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    assert_eq!(mock_dash.active_context.categories.sum(), 198_400);
    assert_eq!(mock_detail.turns.len(), 3);
}

#[test]
fn quota_probe_solo_window_and_account_form_validators_enforce_contract_bounds() {
    // Scheduled official CLI probe interval validation (0 = off, 1..=60 minutes)
    assert_eq!(validate_quota_probe_interval_min("0"), Ok(0));
    assert_eq!(validate_quota_probe_interval_min("1"), Ok(1));
    assert_eq!(validate_quota_probe_interval_min("5"), Ok(5));
    assert_eq!(validate_quota_probe_interval_min(" 60 "), Ok(60));
    assert!(validate_quota_probe_interval_min("").is_err());
    assert!(validate_quota_probe_interval_min("61").is_err());
    assert!(validate_quota_probe_interval_min("-1").is_err());
    assert!(validate_quota_probe_interval_min("abc").is_err());

    // R03-F05: Solo window datetime parser delegates to ag_settings::parse_flexible_datetime_ms
    // using local OS timezone offset and supports slash/underscore/lowercase-t/±HHMM forms.
    let local_offset = ag_settings::local_timezone_offset_minutes();
    let start_local =
        parse_solo_window_datetime_ms("2026-12-21 01:00").expect("local start must parse");
    assert_eq!(
        start_local,
        ag_settings::parse_flexible_datetime_ms("2026-12-21 01:00", local_offset)
            .expect("ag_settings must parse local start")
    );
    let start_iso =
        parse_solo_window_datetime_ms("2026-12-20T17:00:00Z").expect("ISO-8601 start must parse");
    assert_eq!(
        parse_solo_window_datetime_ms("2026-12-21 01:00+0800").expect("+0800 must parse"),
        start_iso
    );
    assert_eq!(
        parse_solo_window_datetime_ms("2026-12-21T01:00:00+08:00").expect("+08:00 must parse"),
        start_iso
    );
    let dec22_ref =
        ag_settings::parse_flexible_datetime_ms("2026-12-22 01:00", local_offset).unwrap();
    assert_eq!(
        parse_solo_window_datetime_ms("2026/12/22 01:00").expect("slash form must parse"),
        dec22_ref
    );
    assert_eq!(
        parse_solo_window_datetime_ms("2026-12-22_01:00").expect("underscore form must parse"),
        dec22_ref
    );
    assert_eq!(
        parse_solo_window_datetime_ms("2026-12-22t01:00").expect("lowercase t form must parse"),
        dec22_ref
    );
    assert!(parse_solo_window_datetime_ms("1970-01-01T00:00:00Z").is_err());
    assert!(parse_solo_window_datetime_ms("1970-01-02T00:00:00Z").is_err());

    // Solo window form validation (>=10m, no 24h cap, start < end, no sensitive tokens)
    let (s_ms, e_ms, note) =
        validate_solo_window_form("2026-12-21 01:00", "2026-12-21 06:00", " 凌晨独享 ")
            .expect("valid 5h solo window");
    assert_eq!(e_ms - s_ms, 5 * 3_600_000);
    assert_eq!(note, "凌晨独享");
    assert!(validate_solo_window_form("2026-12-21 06:00", "2026-12-21 01:00", "").is_err());
    assert!(validate_solo_window_form("2026-12-21 01:00", "2026-12-21 01:05", "").is_err());
    // B06/B07 removed the 24h upper limit for solo windows.
    let (long_s, long_e, _) =
        validate_solo_window_form("2026-12-20 01:00", "2026-12-21 02:00", "连续独享 25h")
            .expect("25h solo window must be accepted after removing 24h cap");
    assert_eq!(long_e - long_s, 25 * 3_600_000);
    assert!(
        validate_solo_window_form("2026-12-21 01:00", "2026-12-21 06:00", "user@example.com")
            .is_err()
    );

    // B07 solo window submission modes (fingerprint_zero / unbounded / bounded)
    let (fp_s, fp_e, fp_note) =
        validate_solo_window_submission("fingerprint_zero", "", true, "", "从指纹零点开始")
            .expect("fingerprint_zero + unbounded");
    assert_eq!(fp_s, None);
    assert_eq!(fp_e, None);
    assert_eq!(fp_note, "从指纹零点开始");
    let (ex_s, ex_e, _) =
        validate_solo_window_submission("exact", "2026-12-21 01:00", true, "", "")
            .expect("exact + unbounded");
    assert!(ex_s.is_some());
    assert_eq!(ex_e, None);
    assert!(
        validate_solo_window_submission("exact", "2026-12-21 01:00", false, "2026-12-21 01:05", "")
            .is_err()
    );
    assert!(
        validate_solo_window_submission("exact", "2026-12-20 01:00", false, "2026-12-21 02:00", "")
            .is_ok()
    );

    // B07 manual weekly pool USD validation
    assert_eq!(parse_manual_weekly_pool_usd(""), Ok(None));
    assert_eq!(parse_manual_weekly_pool_usd("   "), Ok(None));
    assert_eq!(parse_manual_weekly_pool_usd("2400"), Ok(Some(2400.0)));
    assert_eq!(parse_manual_weekly_pool_usd("$2400.50"), Ok(Some(2400.5)));
    assert!(parse_manual_weekly_pool_usd("0").is_err());
    assert!(parse_manual_weekly_pool_usd("-10").is_err());
    assert!(parse_manual_weekly_pool_usd("1000001").is_err());

    // B07 solo window range display & exact_solo precision badge
    let open_sw = crate::model::UsageSoloWindow {
        id: "sw-open".into(),
        account_id: "ultra-family".into(),
        start_ms: start_iso,
        start_mode: "fingerprint_zero".into(),
        end_ms: None,
        note: String::new(),
        created_at_ms: start_iso,
    };
    let open_range = format_solo_window_range(&open_sw);
    assert!(open_range.contains("[指纹零点]"));
    assert!(open_range.contains("持续独享中"));
    assert_eq!(precision_badge_text("exact_solo"), "独享直信");

    // B07 structured error mapping
    let not_signed = parse_action_error(
        &Ok(json!({
            "ok": false,
            "error": { "code": "QUOTA_CLI_NOT_SIGNED_IN", "message": "not signed in" }
        })),
        "fallback",
    )
    .expect("QUOTA_CLI_NOT_SIGNED_IN error");
    assert_eq!(not_signed.0, SemanticTone::Warning);
    assert!(not_signed.1.contains("便携 CLI 尚未完成授权"));
    let overlap = parse_action_error(
        &Ok(json!({
            "ok": false,
            "error": { "code": "USAGE_SOLO_WINDOW_OVERLAP", "message": "overlap" }
        })),
        "fallback",
    )
    .expect("USAGE_SOLO_WINDOW_OVERLAP error");
    assert_eq!(overlap.0, SemanticTone::Warning);
    assert!(overlap.1.contains("USAGE_SOLO_WINDOW_OVERLAP"));
    let anchor = parse_action_error(
        &Ok(json!({
            "ok": false,
            "error": { "code": "USAGE_ANCHOR_UNAVAILABLE", "message": "no anchor" }
        })),
        "fallback",
    )
    .expect("USAGE_ANCHOR_UNAVAILABLE error");
    assert_eq!(anchor.0, SemanticTone::Warning);
    assert!(anchor.1.contains("USAGE_ANCHOR_UNAVAILABLE"));

    // Auto probe status summary formatting (disabled vs ok vs error)
    let (tone_off, text_off) = format_auto_probe_status_summary(None, false, 5, start_iso);
    assert_eq!(tone_off, SemanticTone::Neutral);
    assert!(text_off.contains("已关闭"));
    let st_ok = crate::model::UsageAutoProbeStatus {
        last_attempt_ms: start_iso,
        last_success_ms: Some(start_iso),
        next_due_ms: Some(start_iso + 180_000),
        last_result: "ok".into(),
        last_error_code: None,
        consecutive_failures: 0,
        interval_min: 5,
    };
    let (tone_ok, text_ok) = format_auto_probe_status_summary(Some(&st_ok), true, 5, start_iso);
    assert_eq!(tone_ok, SemanticTone::Success);
    assert!(text_ok.contains("定时 5m") && text_ok.contains("关面板持续运行"));
    let st_err = crate::model::UsageAutoProbeStatus {
        last_error_code: Some("QUOTA_CLI_ACCOUNT_MISMATCH".into()),
        consecutive_failures: 2,
        ..st_ok
    };
    let (tone_err, text_err) = format_auto_probe_status_summary(Some(&st_err), true, 5, start_iso);
    assert_eq!(tone_err, SemanticTone::Warning);
    assert!(text_err.contains("QUOTA_CLI_ACCOUNT_MISMATCH") && text_err.contains("连败 2 次"));

    // Account form validation (ASCII id 1..=64, no "unattributed", no email/credentials, tier, 0..=100 budget)
    let family = validate_usage_account_form(
        "ultra_family-01",
        "Ultra 20x 三人家庭组",
        "ultra",
        true,
        "33.3",
    )
    .expect("valid 3-person family account");
    assert_eq!(family.id, "ultra_family-01");
    assert_eq!(family.tier, "ultra");
    assert!(family.is_family_pool);
    assert!((family.share_budget_pct - 33.3).abs() < 1e-6);

    let solo = validate_usage_account_form("pro-solo", "Pro 独享", "pro", false, "")
        .expect("solo account defaults empty share_budget_pct to 100.0");
    assert!(!solo.is_family_pool);
    assert!((solo.share_budget_pct - 100.0).abs() < 1e-6);

    assert!(validate_usage_account_form("unattributed", "未归属", "pro", false, "100").is_err());
    assert!(validate_usage_account_form("Unattributed", "未归属", "pro", false, "100").is_err());
    assert!(
        validate_usage_account_form("user@example.com", "禁止邮箱作为 ID", "pro", false, "100")
            .is_err()
    );
    assert!(validate_usage_account_form("CON", "Windows 保留名", "pro", false, "100").is_err());
    assert!(validate_usage_account_form("中文id", "非 ASCII", "pro", false, "100").is_err());
    assert!(validate_usage_account_form("valid-id", "", "pro", false, "100").is_err());
    assert!(validate_usage_account_form("valid-id", "有效标签", "gold", false, "100").is_err());
    assert!(validate_usage_account_form("valid-id", "家庭组", "ultra", true, "120").is_err());
    assert!(validate_usage_account_form("valid-id", "家庭组", "ultra", true, "").is_err());

    // Capsule 6 slots & thresholds + offline pricing validators
    assert_eq!(CAPSULE_SLOT_OPTIONS.len(), 6);
    assert_eq!(validate_capsule_thresholds("75", "300"), Ok((75, 300)));
    assert!(validate_capsule_thresholds("0", "300").is_err());
    assert!(validate_capsule_thresholds("101", "300").is_err());
    assert!(validate_capsule_thresholds("75", "10").is_err());
    assert!(validate_capsule_thresholds("75", "3601").is_err());

    assert_eq!(validate_usd_cny_rate("7.20"), Ok(7.2));
    assert!(validate_usd_cny_rate("0").is_err());
    assert!(validate_usd_cny_rate("50.1").is_err());

    let price = validate_price_override_row("gemini-2.5-pro", "1.25", "1.56", "0.31", "10.0")
        .expect("valid offline price override");
    assert_eq!(price.model_pattern, "gemini-2.5-pro");
    assert!((price.output_per_m - 10.0).abs() < 1e-6);
    assert!(validate_price_override_row("", "1.0", "0.0", "0.0", "2.0").is_err());
    assert!(validate_price_override_row("gemini", "-1.0", "0.0", "0.0", "2.0").is_err());
}

type RecordedSettingsCalls = Arc<Mutex<Vec<(String, Value)>>>;
type HeadlessUsageHarness = (
    gpui_kit::AnyWindowHandle,
    Entity<ControlPanelView>,
    Arc<Mutex<Vec<Action>>>,
    RecordedSettingsCalls,
);

fn open_headless_usage_panel(
    cx: &mut TestAppContext,
    settings_handler: impl Fn(&str, Value) -> Result<Value, String> + Send + Sync + 'static,
) -> HeadlessUsageHarness {
    open_headless_usage_panel_sized(
        cx,
        DEFAULT_WINDOW_WIDTH,
        DEFAULT_WINDOW_HEIGHT,
        settings_handler,
    )
}

fn open_headless_usage_panel_sized(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
    settings_handler: impl Fn(&str, Value) -> Result<Value, String> + Send + Sync + 'static,
) -> HeadlessUsageHarness {
    cx.update(|cx| {
        gpui_kit::init(cx);
        install_panel_theme(ThemeMode::Dark, cx);
    });
    let actions = Arc::new(Mutex::new(Vec::<Action>::new()));
    let actions_for_disp = actions.clone();
    let action_dispatcher: ActionDispatcher = Arc::new(move |action| {
        actions_for_disp.lock().unwrap().push(action);
        Ok(())
    });

    let settings_calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let calls_for_disp = settings_calls.clone();
    let settings_dispatcher: SettingsDispatcher = Arc::new(move |name, payload| {
        calls_for_disp
            .lock()
            .unwrap()
            .push((name.to_string(), payload.clone()));
        settings_handler(name, payload)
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
                        action_dispatcher,
                        settings_dispatcher,
                        None,
                        window,
                        cx,
                    )
                })
            },
        )
    });
    cx.run_until_parked();
    let (handle, view) = cx
        .foreground_executor
        .block_test(opening)
        .expect("open headless usage test window");
    (handle, view, actions, settings_calls)
}

#[gpui_kit::test]
fn b12_ui_preferences_hydrate_reconcile_and_debounce_partial_saves(cx: &mut TestAppContext) {
    use crate::{model::UsageSubView, state::ProtocolFilter};
    use ag_settings::ui_prefs::UiPreferences;
    use gpui_kit::component::ActiveTheme as _;

    let drain_ready = |cx: &TestAppContext| while cx.background_executor.tick() {};
    let (dashboard, detail) = sample_mock_dashboard();
    let (handle, view, _, calls) = open_headless_usage_panel(cx, move |action, _| match action {
        "GetUsageDashboard" => Ok(json!({"ok": true, "data": dashboard})),
        "GetUsageSession" => Ok(json!({"ok": true, "data": detail})),
        "SaveUiPreferences" => Ok(json!({"ok": true, "data": {
            "ui": UiPreferences::default(), "pending_restart": false,
        }})),
        _ => Ok(json!({"ok": true, "data": {}})),
    });
    let prefs = UiPreferences {
        theme: "light".into(),
        protocol_filter: "tcp".into(),
        remember_last_page: true,
        last_page: "connections".into(),
        lifecycle_expanded: true,
        langpack_expanded: true,
        usage_range: "30d".into(),
        usage_account_id: "missing-account".into(),
        usage_model: "missing-model".into(),
        usage_workspace: "missing-workspace".into(),
        usage_tag: "missing-tag".into(),
        context_chart_cap_tokens: 1_000_000,
        ..Default::default()
    };
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.initialize_ui_preferences(prefs, true, window, cx)
        });
        assert_eq!(cx.theme().mode, ThemeMode::Light);
        let panel = view.read(cx);
        assert_eq!(panel.state.page, Page::Connections);
        assert_eq!(panel.state.protocol_filter, ProtocolFilter::Tcp);
        assert!(panel.settings.lifecycle_expanded && panel.settings.langpack_expanded);
        assert_eq!(panel.usage.context_chart_cap_tokens, 1_000_000);
        assert_eq!(panel.usage.sessions_range, "all");
        view.update(cx, |panel, cx| {
            panel.settings.draft.portable_host_dir_links = r#"[".draft-only"]"#.into();
            panel.usage.filters.search = "transient search".into();
            panel.select_usage_view(UsageSubView::Sessions, window, cx);
        });
    })
    .unwrap();
    drain_ready(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find("usage-sessions-range-badge")
                .label()
                .is_some_and(|text| text.contains("全部"))
        );
        let filters = &view.read(cx).usage.filters;
        assert_eq!(filters.range, "30d");
        assert_eq!(filters.search, "transient search");
        assert!(
            filters.account_id.is_empty()
                && filters.model.is_empty()
                && filters.workspace.is_empty()
                && filters.tag.is_empty()
        );
    })
    .unwrap();
    cx.background_executor
        .advance_clock(Duration::from_millis(200));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.select_usage_view(UsageSubView::Overview, window, cx);
            panel.usage.overview_filters_open = true;
            panel.queue_ui_preferences_save(cx);
        });
    })
    .unwrap();
    drain_ready(cx);
    cx.background_executor
        .advance_clock(Duration::from_millis(399));
    drain_ready(cx);
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(action, _)| action == "SaveUiPreferences")
    );
    cx.background_executor
        .advance_clock(Duration::from_millis(1));
    drain_ready(cx);

    cx.update(|cx| {
        let panel = view.read(cx);
        assert_eq!(
            panel.settings.draft.portable_host_dir_links,
            r#"[".draft-only"]"#
        );
        assert_eq!(panel.usage.sessions_range, "all");
        assert!(!panel.settings.pending_restart);
        assert_eq!(cx.theme().mode, ThemeMode::Light);
    });
    let calls = calls.lock().unwrap();
    let queries: Vec<_> = calls
        .iter()
        .filter(|(name, _)| name == "GetUsageDashboard")
        .map(|(_, payload)| payload)
        .collect();
    assert_eq!(
        queries
            .iter()
            .map(|p| p["range"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["all", "all", "30d"]
    );
    let patches: Vec<_> = calls
        .iter()
        .filter(|(name, _)| name == "SaveUiPreferences")
        .map(|(_, payload)| payload)
        .collect();
    assert_eq!(
        patches,
        [&json!({
            "last_page": "usage_overview", "overview_filters_open": true,
            "usage_account_id": "", "usage_model": "", "usage_workspace": "", "usage_tag": "",
        })]
    );
}

#[gpui_kit::test]
fn b12_snapshot_delete_cancel_error_then_enriched_ledger_success(cx: &mut TestAppContext) {
    use crate::model::UsageSubView;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (mut dashboard, _) = sample_mock_dashboard();
    let mut ledger = dashboard.ledger.take().unwrap();
    ledger.quota_snapshots.truncate(2);
    ledger.solo_windows.clear();
    ledger.auto_probe_status = None;
    let id = ledger.quota_snapshots[0].id.clone();
    let deleted_id = id.clone();
    let survivor = ledger.quota_snapshots[1].id.clone();
    let mut remaining = ledger.clone();
    remaining.quota_snapshots.remove(0);
    remaining.solo_claimed_snapshot_ids.clear();
    let attempts = AtomicUsize::new(0);
    let (handle, view, _, calls) =
        open_headless_usage_panel_sized(cx, 1180., 1900., move |action, payload| {
            assert_eq!(action, "DeleteUsageQuotaSnapshot");
            assert_eq!(payload, json!({"id": deleted_id}));
            if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                Ok(json!({"ok": false, "error": {"code": "USAGE_SNAPSHOT_NOT_FOUND"}}))
            } else {
                Ok(json!({"ok": true, "data": {"deleted_id": deleted_id, "ledger": remaining}}))
            }
        });
    let delete = gpui_kit::SharedString::from(format!("btn-usage-delete-snapshot-{id}"));
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            panel.state.page = Page::Usage;
            panel.usage.sub_view = UsageSubView::Accounts;
            panel.usage.loaded = true;
            panel.usage.accounts_expand_snapshots = true;
            panel.usage.dashboard = dashboard;
            panel.usage.apply_refreshed_ledger(ledger);
            cx.notify();
        });
        window.render_frame(cx);
        assert_eq!(window.find(delete.clone()).role(), Some(Role::Button));
        window.click(delete.clone(), cx);
        window.render_frame(cx);
        window.click("btn-usage-cancel-snapshot-delete", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("btn-usage-confirm-snapshot-delete")
                .is_none()
        );
        assert!(calls.lock().unwrap().is_empty());
        window.click(delete.clone(), cx);
        window.render_frame(cx);
        window.click("btn-usage-confirm-snapshot-delete", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let error = window.find("usage-snapshot-delete-error");
        assert_eq!(error.role(), Some(Role::Alert));
        assert!(error.label().is_some_and(|text| text.contains("已不存在")));
        assert_eq!(view.read(cx).usage.ledger.quota_snapshots.len(), 2);
        window.click("btn-usage-confirm-snapshot-delete", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(delete).is_none());
        assert_eq!(
            window.find("usage-snapshot-delete-success").role(),
            Some(Role::Status)
        );
        let usage = &view.read(cx).usage;
        assert_eq!(usage.ledger.quota_snapshots.len(), 1);
        assert_eq!(usage.ledger.quota_snapshots[0].id, survivor);
        assert!(usage.ledger.solo_claimed_snapshot_ids.is_empty());
        assert_eq!(
            usage
                .dashboard
                .ledger
                .as_ref()
                .unwrap()
                .quota_snapshots
                .len(),
            1
        );
    })
    .unwrap();
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[gpui_kit::test]
fn headless_hotspot_gateway_unready_renders_warning_and_dispatches_reset_or_elevation(
    cx: &mut TestAppContext,
) {
    let (handle, view, dispatched, _) =
        open_headless_usage_panel(cx, |_, _| Ok(json!({ "ok": true, "data": {} })));

    cx.update_window(handle, |_, window, cx| {
        let degraded = CoreStatus {
            proxy_running: true,
            listeners_ready: true,
            api_ready: true,
            proxy_profile_valid: true,
            proxy_profile_matches_selection: true,
            active_route_known: true,
            is_admin: false,
            hotspot_running: true,
            hotspot_session_active: true,
            hotspot_mode: "proxy".into(),
            hotspot_state: "on".into(),
            hotspot_gateway_ready: false,
            hotspot_gateway_ip: "169.254.10.2".into(),
            hotspot_passphrase_configured: true,
            ..CoreStatus::default()
        };
        view.update(cx, |panel, cx| {
            panel.set_modules_for_test(
                ag_settings::Modules {
                    app: true,
                    hotspot: true,
                    firefox: true,
                    langpack: true,
                    usage: true,
                },
                cx,
            );
            panel.apply_event(Event::Status(Ok(degraded)), window, cx);
        });
        window.render_frame(cx);

        assert!(window.try_find("hotspot-gateway-warning-badge").is_some());
        assert!(window.try_find("btn-reset-hotspot").is_some());
        let chart_bounds = window.find("traffic-chart-card").bounds();
        assert!(
            chart_bounds.bottom() <= px(DEFAULT_WINDOW_HEIGHT),
            "overview with ResetHotspot button must stay inside 1180x840 without overflow"
        );

        // Non-admin clicking ResetHotspot opens UAC elevation dialog instead of dispatching directly.
        window.click("btn-reset-hotspot", cx);
        window.render_frame(cx);
        assert!(matches!(
            view.read(cx).panel_state().elevation_dialog,
            Some(ElevationDialog::Confirm { .. })
        ));
        assert!(dispatched.lock().unwrap().is_empty());

        // Dismiss dialog, promote to admin, and verify ResetHotspot dispatches cleanly.
        window.click("btn-elevation-cancel", cx);
        let mut admin_degraded = view.read(cx).panel_state().status.clone();
        admin_degraded.is_admin = true;
        view.update(cx, |panel, cx| {
            panel.apply_event(Event::Status(Ok(admin_degraded)), window, cx);
        });
        window.render_frame(cx);
        window.click("btn-reset-hotspot", cx);
    })
    .unwrap();

    assert_eq!(
        dispatched.lock().unwrap().clone(),
        vec![Action::ResetHotspot(Some("proxy".to_string()))]
    );

    // Once gateway becomes ready (192.168.137.1), warning badge and reset button hide cleanly.
    cx.update_window(handle, |_, window, cx| {
        let mut healthy = view.read(cx).panel_state().status.clone();
        healthy.hotspot_gateway_ready = true;
        healthy.hotspot_gateway_ip = "192.168.137.1".into();
        view.update(cx, |panel, cx| {
            panel.apply_event(
                Event::Finished {
                    message: "受控热点已重置".into(),
                    error: false,
                    admin_required: false,
                },
                window,
                cx,
            );
            panel.apply_event(Event::Status(Ok(healthy)), window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("hotspot-gateway-warning-badge").is_none());
        assert!(window.try_find("btn-reset-hotspot").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn headless_usage_accounts_family_pool_modals_and_pinned_footers_render_and_dispatch(
    cx: &mut TestAppContext,
) {
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().expect("sample mock ledger");
    let settings = ag_settings::Settings::default();

    let (handle, view, _, calls) =
        open_headless_usage_panel_sized(cx, DEFAULT_WINDOW_WIDTH, 1800.0, move |action, _| {
            match action {
                "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
                "GetUsageLedger" => Ok(json!({ "ok": true, "data": mock_ledger })),
                "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
                "GetSettings" => Ok(json!({
                    "ok": true,
                    "data": {
                        "requested": { "settings": settings, "revision": "rev-usage-01" },
                        "effective": settings,
                        "error": null,
                        "pending_restart": false
                    }
                })),
                "ProbeUsageQuotaCli" => Ok(json!({
                    "ok": false,
                    "message": "未能证明 CLI 严格经受控回环代理",
                    "error": {
                        "code": "QUOTA_CLI_PROXY_UNVERIFIED",
                        "field": "usage.quota_auto_cli",
                        "message": "未能证明 CLI 严格经受控回环代理且失败关闭",
                        "suggestion": ""
                    }
                })),
                _ => Ok(json!({ "ok": true, "data": {} })),
            }
        });

    // Navigate to Page 5 (Usage) and let async dashboard + ledger fetch settle.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Switch to Accounts & Calibration subview.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(view.read(cx).panel_state().page, Page::Usage);
        window.click("nav-usage-accounts", cx);
        window.render_frame(cx);

        assert!(window.try_find("usage-accounts-section").is_some());
        assert!(window.try_find("usage-unattributed-pill").is_some());
        assert!(window.try_find("usage-account-card-ultra-family").is_some());
        assert!(window.try_find("usage-family-bar-ultra-family").is_some());
        assert!(
            window
                .try_find("usage-family-bar-ultra-family-5h")
                .is_some()
        );
        assert!(
            window
                .try_find("usage-family-bar-ultra-family-weekly")
                .is_some()
        );
        assert_eq!(
            window
                .find("usage-quota-gemini-weekly-pro-solo-value")
                .label(),
            Some("—"),
            "missing Gemini weekly quota snapshot must render em-dash, never 0%"
        );
        assert_eq!(
            window.find("usage-quota-3p-weekly-pro-solo-value").label(),
            Some("—"),
            "missing 3P weekly quota snapshot must render em-dash, never 0%"
        );

        // Contract v1.6: Manual quota calibration button/modal must be completely removed.
        assert!(
            window
                .try_find("btn-usage-calibrate-ultra-family")
                .is_none()
        );
        assert!(
            window
                .try_find("btn-usage-solo-window-ultra-family")
                .is_some()
        );
        assert!(
            window
                .try_find("usage-auto-probe-status-ultra-family")
                .is_some()
        );

        // Open Solo Window Modal and verify Role::Dialog + pinned footer controls.
        window.click("btn-usage-solo-window-ultra-family", cx);
        window.render_frame(cx);
        let solo_dialog = window.find("usage-modal-solo-window");
        assert_eq!(solo_dialog.role(), Some(Role::Dialog));
        assert!(window.try_find("btn-usage-solo-window-submit").is_some());
        window.click("btn-usage-solo-window-cancel", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-modal-solo-window").is_none());

        // Open Add Account Modal and verify 3-person family preset ("三人家庭组 (33.3%)").
        window.click("btn-usage-add-account", cx);
        window.render_frame(cx);
        let acct_dialog = window.find("usage-modal-account");
        assert_eq!(acct_dialog.role(), Some(Role::Dialog));
        window.click("btn-usage-preset-family-3p", cx);
        window.render_frame(cx);
        assert!(view.read(cx).usage_inputs.account_family_pool);
        assert_eq!(
            view.read(cx)
                .usage_inputs
                .account_share_pct
                .read(cx)
                .value()
                .as_ref(),
            "33.3"
        );
        window.click("btn-usage-account-cancel", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-modal-account").is_none());

        // Trigger ProbeUsageQuotaCli and verify structured QUOTA_CLI_PROXY_UNVERIFIED banner.
        window.click("btn-usage-probe-ultra-family", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let (_, banner_msg) = view
            .read(cx)
            .usage
            .banner
            .as_ref()
            .expect("ProbeUsageQuotaCli failure must surface in usage banner");
        assert!(
            banner_msg.contains("QUOTA_CLI_PROXY_UNVERIFIED"),
            "banner must clearly display structured error code, got: {banner_msg}"
        );
    })
    .unwrap();

    let recorded_actions: Vec<String> = calls
        .lock()
        .unwrap()
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    assert!(recorded_actions.contains(&"GetUsageDashboard".to_string()));
    assert!(!recorded_actions.contains(&"GetUsageLedger".to_string()));
    assert!(recorded_actions.contains(&"ProbeUsageQuotaCli".to_string()));
}

#[test]
fn v11_native_heading_lifecycle_fingerprint_and_date_helpers() {
    assert_eq!(session_short_code("", "A1B2-C3D4-E5F6"), "a1b2c3d4");
    assert_eq!(session_short_code("ABCD1234", "other"), "abcd1234");
    assert_eq!(
        format_native_session_heading(
            "antigravity",
            "C:/Tools/antigravity-launcher",
            "原生用量统计",
            "a1b2c3d4",
            "a1b2c3d4-full-uuid"
        ),
        "[antigravity] 原生用量统计 · a1b2c3d4"
    );

    assert_eq!(lifecycle_state_label("active", true), "运行中");
    assert_eq!(lifecycle_state_label("idle", true), "静止");
    assert_eq!(lifecycle_state_label("killed", true), "已中断");
    assert_eq!(
        lifecycle_state_label("archived_by_host", true),
        "反重力已归档"
    );
    assert_eq!(
        lifecycle_state_label("deleted_by_host", true),
        "源库已删 · 账本保留"
    );
    assert_eq!(lifecycle_state_label("idle", false), "源库已删 · 账本保留");

    assert_eq!(lifecycle_event_label("created"), "创建对话");
    assert_eq!(lifecycle_event_label("account_switched"), "账号切换");
    assert_eq!(lifecycle_event_label("compacted"), "上下文压缩");
    assert_eq!(lifecycle_event_label("model_switched"), "切换模型");
    assert_eq!(lifecycle_event_label("forked"), "分支分叉");
    assert_eq!(lifecycle_event_label("killed"), "会话中断");
    assert_eq!(lifecycle_event_label("archived_by_host"), "反重力已归档");
    assert_eq!(lifecycle_event_label("restored_by_host"), "反重力已恢复");
    assert_eq!(
        lifecycle_event_label("deleted_by_host"),
        "源库已删 · 账本保留"
    );

    assert_eq!(fingerprint_short_display(""), "未绑定");
    assert_eq!(fingerprint_short_display("9F4A21C8E7B03D12"), "9f4a21c8");
    assert_eq!(fingerprint_short_display("user@example.com"), "格式无效");
    assert_eq!(
        validate_auto_match_fingerprint("9f4a21c8e7b03d12").unwrap(),
        "9f4a21c8e7b03d12"
    );
    assert!(validate_auto_match_fingerprint("user@example.com").is_err());
    assert!(validate_auto_match_fingerprint("short").is_err());

    assert_eq!(parse_yyyy_mm_dd_utc_ms("", false).unwrap(), None);
    let start_ms = parse_yyyy_mm_dd_utc_ms("2026-12-20", false)
        .unwrap()
        .unwrap();
    let end_ms = parse_yyyy_mm_dd_utc_ms("2026-12-20", true)
        .unwrap()
        .unwrap();
    assert_eq!(end_ms - start_ms, 86_399_999);
    assert!(parse_yyyy_mm_dd_utc_ms("2024-02-29", false).is_ok());
    assert!(parse_yyyy_mm_dd_utc_ms("2026-02-29", false).is_err());

    // v1.0 JSON without any v1.1 fields must deserialize cleanly with safe defaults.
    let v10_dash: UsageDashboard = serde_json::from_value(json!({
        "schema_version": 1,
        "sessions": [{ "session_id": "s-v10", "title": "旧版对话", "total_tokens": 5000 }]
    }))
    .expect("v1.0 UsageDashboard backward compatible");
    assert_eq!(v10_dash.sessions.len(), 1);
    assert!(v10_dash.sessions[0].source_present);
    assert_eq!(v10_dash.sessions[0].lifecycle_state, "idle");
    assert_eq!(v10_dash.sessions[0].rollup_total_tokens, 0);
    assert_eq!(v10_dash.sessions[0].rollup_cost_usd_est, 0.0);

    let v10_detail: UsageSessionDetail =
        serde_json::from_value(json!({ "session_id": "s-v10", "total_tokens": 5000 }))
            .expect("v1.0 UsageSessionDetail backward compatible");
    assert!(v10_detail.source_present);
    assert_eq!(v10_detail.rollup_total_tokens, 0);
    assert!(v10_detail.step_series.is_empty());

    let v10_ledger: UsageLedger = serde_json::from_value(json!({
        "active_account_id": "pro-solo",
        "accounts": [{ "id": "pro-solo", "label": "Pro 独享", "tier": "pro" }]
    }))
    .expect("v1.0 UsageLedger backward compatible");
    assert_eq!(v10_ledger.accounts[0].auto_match_fingerprint, "");
    assert!(v10_ledger.unclaimed_fingerprints.is_empty());
}

#[gpui_kit::test]
fn headless_usage_v11_active_account_fingerprint_bind_conflict_and_unclaimed_claim(
    cx: &mut TestAppContext,
) {
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().expect("sample mock ledger");
    let settings = ag_settings::Settings::default();

    let (handle, view, _, calls) = open_headless_usage_panel_sized(
        cx,
        DEFAULT_WINDOW_WIDTH,
        2400.0,
        move |action, payload| match action {
            "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
            "GetUsageLedger" => Ok(json!({ "ok": true, "data": mock_ledger })),
            "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-v11" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "SetUsageActiveAccount" => Ok(json!({ "ok": true, "data": mock_ledger })),
            "BindUsageCurrentAccount" => {
                if payload.get("force").and_then(Value::as_bool) == Some(true) {
                    Ok(json!({ "ok": true, "data": mock_ledger }))
                } else {
                    Ok(json!({
                        "ok": false,
                        "message": "该指纹已绑定至其他账号",
                        "error": {
                            "code": "ACCOUNT_FINGERPRINT_CONFLICT",
                            "field": "auto_match_fingerprint",
                            "message": "当前登录指纹已绑定至「Ultra 家庭共享组」",
                            "suggestion": "确认覆盖后将解除原账号绑定"
                        }
                    }))
                }
            }
            "SaveUsageAccount" => Ok(json!({ "ok": true, "data": mock_ledger })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Switch to Accounts tab and click "设为激活" on pro-solo -> must dispatch SetUsageActiveAccount!
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage-accounts", cx);
        window.render_frame(cx);

        assert!(
            window
                .try_find("usage-unclaimed-fingerprints-banner")
                .is_some()
        );
        window.click("btn-usage-activate-pro-solo", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Verify exact action name SetUsageActiveAccount (and zero SetActiveUsageAccount).
    {
        let recorded = calls.lock().unwrap();
        assert!(
            recorded.iter().any(|(name, payload)| {
                name == "SetUsageActiveAccount"
                    && payload.get("account_id").and_then(Value::as_str) == Some("pro-solo")
            }),
            "must dispatch exact action name SetUsageActiveAccount, got: {:?}",
            *recorded
        );
        assert!(
            !recorded
                .iter()
                .any(|(name, _)| name == "SetActiveUsageAccount"),
            "legacy typo SetActiveUsageAccount must never be dispatched"
        );
    }

    // Trigger BindUsageCurrentAccount on pro-solo -> conflict modal opens -> confirm with force: true.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-usage-account-bind-pro-solo", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let conflict_dialog = window.find("usage-modal-bind-conflict");
        assert_eq!(conflict_dialog.role(), Some(Role::Dialog));
        window.click("btn-usage-bind-conflict-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();

    {
        let recorded = calls.lock().unwrap();
        assert!(
            recorded.iter().any(|(name, payload)| {
                name == "BindUsageCurrentAccount"
                    && payload.get("account_id").and_then(Value::as_str) == Some("pro-solo")
                    && payload.get("force").and_then(Value::as_bool) == Some(true)
            }),
            "confirming conflict modal must send BindUsageCurrentAccount with force: true"
        );
    }

    // Open unclaimed fingerprint merge modal and submit -> SaveUsageAccount with auto_match_fingerprint.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-usage-unclaimed-merge-c3e91a04", cx);
        window.render_frame(cx);
        let claim_dialog = window.find("usage-modal-claim-fp");
        assert_eq!(claim_dialog.role(), Some(Role::Dialog));
        window.click("btn-usage-claim-fp-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    {
        let recorded = calls.lock().unwrap();
        assert!(
            recorded.iter().any(|(name, payload)| {
                name == "SaveUsageAccount"
                    && payload
                        .pointer("/account/auto_match_fingerprint")
                        .and_then(Value::as_str)
                        == Some("c3e91a04b2f8d711")
            }),
            "claiming unclaimed fingerprint must bind 16-hex SHA-256 fingerprint via SaveUsageAccount"
        );
    }
    cx.read(|cx| {
        assert!(view.read(cx).usage.claim_fp_modal.is_none());
    });
}

#[gpui_kit::test]
fn headless_usage_v11_sessions_rollup_cascade_timeline_curves_segment_batch_and_annotation(
    cx: &mut TestAppContext,
) {
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().expect("sample mock ledger");
    let settings = ag_settings::Settings::default();

    let (handle, view, _, calls) = open_headless_usage_panel_sized(
        cx,
        DEFAULT_WINDOW_WIDTH,
        3400.0,
        move |action, payload| match action {
            "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
            "GetUsageLedger" => Ok(json!({ "ok": true, "data": mock_ledger })),
            "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-v11-sess" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            "AssignUsageSessionAccount" | "AssignUsageStepsAccount" => {
                Ok(json!({ "ok": true, "data": mock_ledger }))
            }
            "BatchAssignUsageAccount" => Ok(json!({
                "ok": true,
                "data": {
                    "updated_sessions": 2,
                    "updated_steps": 9,
                    "ledger": mock_ledger
                }
            })),
            "SaveUsageSessionAnnotation" => Ok(json!({
                "ok": true,
                "data": {
                    "session_id": payload.get("session_id").cloned().unwrap_or(json!("sess-01-quiet-console")),
                    "annotation": {
                        "tags": payload.get("tags").cloned().unwrap_or(json!([])),
                        "note": payload.get("note").cloned().unwrap_or(json!("")),
                        "pinned": payload.get("pinned").cloned().unwrap_or(json!(false)),
                        "exclude_from_totals": payload.get("exclude_from_totals").cloned().unwrap_or(json!(false)),
                        "updated_at_ms": 1_797_731_200_000i64
                    }
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Sessions starts a query for its independent range; wait before editing attribution.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage-sessions", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Inspect rollup line, tri-axis curves, timeline, annotation, & UUID copy.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let rollup = window.find("usage-session-rollup-bar");
        let rollup_aria = rollup.label().unwrap_or_default().to_string();
        assert!(
            rollup_aria.contains("本任务总计（主对话 + 2 个子 Agent）")
                && rollup_aria.contains("3.52M tok")
                && rollup_aria.contains("¥57.31")
                && rollup_aria.contains("总账不重复计"),
            "rollup bar must render task total with subagent count and non-double-count note, got: {rollup_aria}"
        );

        assert!(window.try_find("usage-session-tri-curves").is_some());
        window.click("usage-session-tab-lifecycle", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-session-timeline").is_some());
        // Naked 1-click overwrite chips must be removed (Contract v1.4 anti-misclick).
        assert!(window.try_find("usage-assign-account-pro-solo").is_none());
        assert!(window.try_find("usage-assign-account-unattributed").is_none());

        // Copy full UUID button
        window.click("btn-usage-copy-uuid", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).usage.copied_session_id.as_deref(),
            Some("sess-01-quiet-console")
        );

        // Open anti-misclick modal -> WholeSession mode with default cascade_subagents = true -> submit pro-solo
        window.click("btn-usage-open-adjust-attribution", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-modal-adjust-attribution").is_some());
        window.click("btn-usage-adjust-mode-whole", cx);
        window.render_frame(cx);
        assert!(window.try_find("chk-usage-adjust-cascade").is_some());
        window.click("btn-usage-adjust-target-pro-solo", cx);
        window.click("btn-usage-adjust-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Open modal again, uncheck cascade_subagents -> must send cascade_subagents: false
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-usage-open-adjust-attribution", cx);
        window.render_frame(cx);
        window.click("btn-usage-adjust-mode-whole", cx);
        window.render_frame(cx);
        window.click("chk-usage-adjust-cascade", cx);
        window.click("btn-usage-adjust-target-unattributed", cx);
        window.click("btn-usage-adjust-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Already on Lifecycle tab -> anti-misclick segment adjust opens pre-filled modal -> submit AssignUsageStepsAccount for segment 1
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-usage-seg-1-adjust", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-modal-adjust-attribution").is_some());
        window.click("btn-usage-adjust-target-ultra-family", cx);
        window.click("btn-usage-adjust-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Switch to Annotation tab -> save with default cascade_subagents = false and exclude_from_totals on
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("usage-session-tab-annotation", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-session-annotation").is_some());
        assert!(
            window
                .try_find("chk-usage-annotation-cascade-subagents")
                .is_some()
        );
        assert!(!view.read(cx).usage.annotation_cascade_subagents);
        window.click("btn-usage-ann-exclude", cx);
        window.render_frame(cx);
        window.click("btn-usage-save-annotation", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Check annotation cascade_subagents and save again -> cascade_subagents: true
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("chk-usage-annotation-cascade-subagents", cx);
        window.render_frame(cx);
        assert!(view.read(cx).usage.annotation_cascade_subagents);
        window.click("btn-usage-save-annotation", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Open Batch Assign Modal from header -> verify Role::Dialog, only_unattributed default true, submit!
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-usage-batch-assign", cx);
        window.render_frame(cx);
        let batch_dialog = window.find("usage-modal-batch-assign");
        assert_eq!(batch_dialog.role(), Some(Role::Dialog));
        assert!(
            view.read(cx)
                .usage
                .batch_assign_modal
                .as_ref()
                .expect("batch modal open")
                .only_unattributed
        );
        window.click("btn-usage-batch-assign-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let recorded = calls.lock().unwrap();
    assert!(
        recorded.iter().any(|(name, p)| {
            name == "AssignUsageSessionAccount"
                && p.get("account_id").and_then(Value::as_str) == Some("pro-solo")
                && p.get("cascade_subagents").and_then(Value::as_bool) == Some(true)
        }),
        "whole-session assign with default checkbox must pass cascade_subagents: true"
    );
    assert!(
        recorded.iter().any(|(name, p)| {
            name == "AssignUsageSessionAccount"
                && p.get("account_id").and_then(Value::as_str) == Some("unattributed")
                && p.get("cascade_subagents").and_then(Value::as_bool) == Some(false)
        }),
        "whole-session assign after unchecking must pass cascade_subagents: false"
    );
    assert!(
        recorded.iter().any(|(name, p)| {
            name == "AssignUsageStepsAccount"
                && p.get("session_id").and_then(Value::as_str) == Some("sess-01-quiet-console")
                && p.get("start_step_idx").and_then(Value::as_i64) == Some(121)
                && p.get("end_step_idx").and_then(Value::as_i64) == Some(270)
                && p.get("account_id").and_then(Value::as_str) == Some("ultra-family")
        }),
        "single-segment assign must dispatch AssignUsageStepsAccount with step bounds 121..=270"
    );
    assert!(
        recorded.iter().any(|(name, p)| {
            name == "SaveUsageSessionAnnotation"
                && p.get("exclude_from_totals").and_then(Value::as_bool) == Some(true)
                && p.get("cascade_subagents").and_then(Value::as_bool) == Some(false)
        }),
        "annotation save with default checkbox must pass cascade_subagents: false"
    );
    assert!(
        recorded.iter().any(|(name, p)| {
            name == "SaveUsageSessionAnnotation"
                && p.get("cascade_subagents").and_then(Value::as_bool) == Some(true)
        }),
        "annotation save after checking must pass cascade_subagents: true"
    );
    assert!(
        recorded.iter().any(|(name, p)| {
            name == "BatchAssignUsageAccount"
                && p.get("project_id").and_then(Value::as_str) == Some("proj-antigravity")
                && p.get("only_unattributed").and_then(Value::as_bool) == Some(true)
        }),
        "batch assign modal must dispatch BatchAssignUsageAccount with project_id and only_unattributed: true"
    );
}

#[test]
fn b03_real_node_lifecycle_object_detail_and_null_fields_deserialize_cleanly() {
    use crate::model::{LifecycleEvent, UsageSessionDetail};

    let raw = json!({
        "session_id": "d9bcaff3-5964-4081-b0f9-2f63b707c2c6",
        "short_code": "d9bcaff3",
        "title": "实机联调会话",
        "workspace": "antigravity",
        "project_id": "proj-1",
        "project_label": "antigravity",
        "lifecycle_state": "active",
        "source_present": true,
        "account_id": "unattributed",
        "lifecycle_events": [
            {
                "event_type": "created",
                "ts_ms": 1796384214039i64,
                "step_idx": null,
                "event_key": "created",
                "summary": "创建对话并首次入账",
                "detail": {}
            },
            {
                "event_type": "compacted",
                "ts_ms": 1796481519000i64,
                "step_idx": 400,
                "event_key": "compact",
                "summary": "上下文压缩：509.7K → 27.1K（释放 94.7%）",
                "detail": {
                    "before_tokens": 509707,
                    "after_tokens": 27076,
                    "freed_tokens": 482631,
                    "freed_pct": 94.69
                }
            },
            {
                "event_type": "account_switched",
                "ts_ms": 1797769758420i64,
                "step_idx": 2009,
                "event_key": "unattributed->draft:7e1b8901",
                "summary": "账号切换：未归属 → 待认领 · 7e1b8901",
                "detail": {
                    "from_account_id": "unattributed",
                    "to_account_id": "draft:7e1b8901"
                }
            },
            {
                "event_type": "model_switched",
                "ts_ms": 1797698859788i64,
                "step_idx": 1926,
                "event_key": "a->b",
                "summary": "切换模型：gemini helium → Gemini neon",
                "detail": {
                    "from_model": "gemini helium",
                    "to_model": "gemini neon",
                    "to_display": "Gemini neon"
                }
            },
            {
                "event_type": "killed",
                "ts_ms": 1797698900000i64,
                "step_idx": -1,
                "summary": "会话被中断",
                "detail": "兼容旧字符串明细"
            }
        ],
        "compactions": [
            {
                "step_index": 400,
                "ts_ms": 1796481519000i64,
                "before_tokens": 509707,
                "after_tokens": 27076,
                "freed_tokens": 482631,
                "freed_pct": 94.69,
                "summary_tokens": 5883
            }
        ],
        "turns": [
            {
                "turn_number": 1,
                "prompt_title": "测试",
                "ts_ms": 1796384214000i64,
                "steps": [
                    {
                        "step_index": 1,
                        "ts_ms": 1796384214039i64,
                        "model_id": "gemini",
                        "model_display": "Gemini",
                        "account_id": "unattributed"
                    }
                ]
            }
        ]
    });

    let detail: UsageSessionDetail =
        serde_json::from_value(raw).expect("real node UsageSessionDetail must deserialize");
    assert_eq!(detail.lifecycle_events.len(), 5);
    assert_eq!(detail.lifecycle_events[0].step_idx, None);
    assert_eq!(detail.lifecycle_events[0].detail, "");
    assert_eq!(
        detail.lifecycle_events[1].detail,
        "509.7K → 27.1K · 释放 94.7%"
    );
    assert_eq!(
        detail.lifecycle_events[2].detail,
        "未归属 → 待认领 · 7e1b8901"
    );
    assert_eq!(
        detail.lifecycle_events[3].detail,
        "gemini helium → Gemini neon"
    );
    assert_eq!(detail.lifecycle_events[4].detail, "兼容旧字符串明细");

    // Verify standalone LifecycleEvent handles null detail too
    let null_ev: LifecycleEvent = serde_json::from_value(json!({
        "event_type": "created",
        "detail": null
    }))
    .expect("null detail must deserialize");
    assert_eq!(null_ev.detail, "");
}

fn hex_relative_luminance(hex: &str) -> f64 {
    let clean = hex.trim().trim_start_matches('#');
    assert!(clean.len() == 6, "expected 6-digit hex color, got {hex}");
    let r = u8::from_str_radix(&clean[0..2], 16).unwrap() as f64 / 255.0;
    let g = u8::from_str_radix(&clean[2..4], 16).unwrap() as f64 / 255.0;
    let b = u8::from_str_radix(&clean[4..6], 16).unwrap() as f64 / 255.0;
    let lin = |c: f64| {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

fn wcag_contrast_ratio(hex_a: &str, hex_b: &str) -> f64 {
    let la = hex_relative_luminance(hex_a);
    let lb = hex_relative_luminance(hex_b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn v12_antigravity_dark_switch_thumb_contrast_and_inversion() {
    let dark_primary = panel_theme_color_hex("Antigravity Dark", "primary.background")
        .expect("dark primary.background");
    let dark_switch_bg = panel_theme_color_hex("Antigravity Dark", "switch.background")
        .expect("dark switch.background");
    let dark_thumb = panel_theme_color_hex("Antigravity Dark", "switch.thumb.background")
        .expect("dark switch.thumb.background");
    let light_thumb = panel_theme_color_hex("Antigravity Light", "switch.thumb.background")
        .expect("light switch.thumb.background");

    // Dark thumb must be dark (strictly inverted from Light #ffffff).
    assert!(
        hex_relative_luminance(&dark_thumb) < 0.05,
        "Antigravity Dark switch.thumb.background must be dark, got {dark_thumb}"
    );
    assert!(
        hex_relative_luminance(&light_thumb) > 0.9,
        "Antigravity Light switch.thumb.background must remain bright white, got {light_thumb}"
    );

    let on_contrast = wcag_contrast_ratio(&dark_primary, &dark_thumb);
    let off_contrast = wcag_contrast_ratio(&dark_switch_bg, &dark_thumb);
    assert!(
        on_contrast >= 10.0,
        "Dark Switch ON state (primary.background {dark_primary} vs thumb {dark_thumb}) must have high contrast (>=10:1), got {on_contrast:.2}:1"
    );
    assert!(
        off_contrast >= 2.8,
        "Dark Switch OFF state (switch.background {dark_switch_bg} vs thumb {dark_thumb}) must be clearly legible (>=2.8:1), got {off_contrast:.2}:1"
    );
}

#[test]
fn v12_dual_pool_quotas_and_dual_window_family_share_deserialization_and_fallback() {
    // 1. Full v1.2 dual-pool + dual-window payload
    let full_v12: UsageAccountSummary = serde_json::from_value(json!({
        "id": "ultra-family",
        "label": "Ultra 家庭共享组",
        "tier": "ultra",
        "is_family_pool": true,
        "share_budget_pct": 33.3,
        "latest_quota_gemini_5h": {
            "id": "g5", "account_id": "ultra-family", "bucket": "gemini", "window": "5h",
            "remaining_pct": 68.0, "reset_time_iso": "2026-12-21T05:00:00Z", "recorded_at_ms": 100, "source": "cli"
        },
        "latest_quota_gemini_weekly": {
            "id": "gw", "account_id": "ultra-family", "bucket": "gemini", "window": "weekly",
            "remaining_pct": 81.5, "reset_time_iso": "2026-12-26T00:00:00Z", "recorded_at_ms": 100, "source": "cli"
        },
        "latest_quota_3p_5h": {
            "id": "p5", "account_id": "ultra-family", "bucket": "3p", "window": "5h",
            "remaining_pct": 54.0, "reset_time_iso": "2026-12-21T05:00:00Z", "recorded_at_ms": 100, "source": "cli"
        },
        "latest_quota_3p_weekly": {
            "id": "pw", "account_id": "ultra-family", "bucket": "3p", "window": "weekly",
            "remaining_pct": 72.0, "reset_time_iso": "2026-12-26T00:00:00Z", "recorded_at_ms": 100, "source": "manual"
        },
        "family_share_5h": {
            "window": "5h", "pool_used_delta_pct": 49.5, "my_est_pct": 31.8,
            "others_est_pct": 17.7, "budget_pct": 33.3, "level": "warn", "precision": "estimated"
        },
        "family_share_weekly": {
            "window": "weekly", "pool_used_delta_pct": 28.0, "my_est_pct": 15.2,
            "others_est_pct": 12.8, "budget_pct": 33.3, "level": "ok", "precision": "estimated"
        },
        "family_share_5h_bucket": "gemini",
        "family_share_weekly_bucket": "3p"
    }))
    .expect("v1.2 UsageAccountSummary must deserialize");

    assert_eq!(
        full_v12
            .resolved_quota("gemini", "5h")
            .map(|s| s.remaining_pct),
        Some(68.0)
    );
    assert_eq!(
        full_v12
            .resolved_quota("gemini", "weekly")
            .map(|s| s.remaining_pct),
        Some(81.5)
    );
    assert_eq!(
        full_v12.resolved_quota("3p", "5h").map(|s| s.remaining_pct),
        Some(54.0)
    );
    assert_eq!(
        full_v12
            .resolved_quota("3p", "weekly")
            .map(|s| s.remaining_pct),
        Some(72.0)
    );

    let shares = full_v12.resolved_family_shares();
    assert_eq!(shares.len(), 2, "5h must never hide weekly family share");
    assert_eq!(shares[0].0, "5h");
    assert_eq!(shares[0].1, Some("gemini"));
    assert_eq!(shares[0].2.my_est_pct, 31.8);
    assert_eq!(shares[1].0, "weekly");
    assert_eq!(shares[1].1, Some("3p"));
    assert_eq!(shares[1].2.my_est_pct, 15.2);

    // 2. Legacy v1.0/v1.1 JSON without new fields must gracefully fall back by bucket
    let legacy: UsageAccountSummary = serde_json::from_value(json!({
        "id": "legacy-acct",
        "label": "旧版账号",
        "tier": "ultra",
        "is_family_pool": true,
        "share_budget_pct": 33.3,
        "latest_quota_5h": {
            "id": "lg5", "account_id": "legacy-acct", "bucket": "gemini", "window": "5h",
            "remaining_pct": 60.0, "reset_time_iso": null, "recorded_at_ms": 50, "source": "manual"
        },
        "latest_quota_weekly": {
            "id": "lpw", "account_id": "legacy-acct", "bucket": "3p", "window": "weekly",
            "remaining_pct": 85.0, "reset_time_iso": null, "recorded_at_ms": 50, "source": "manual"
        },
        "family_share": {
            "window": "weekly", "pool_used_delta_pct": 20.0, "my_est_pct": 12.0,
            "others_est_pct": 8.0, "budget_pct": 33.3, "level": "ok", "precision": "estimated"
        }
    }))
    .expect("legacy UsageAccountSummary must deserialize");

    assert_eq!(
        legacy
            .resolved_quota("gemini", "5h")
            .map(|s| s.remaining_pct),
        Some(60.0)
    );
    assert!(legacy.resolved_quota("gemini", "weekly").is_none());
    assert!(legacy.resolved_quota("3p", "5h").is_none());
    assert_eq!(
        legacy
            .resolved_quota("3p", "weekly")
            .map(|s| s.remaining_pct),
        Some(85.0)
    );

    let legacy_shares = legacy.resolved_family_shares();
    assert_eq!(legacy_shares.len(), 1);
    assert_eq!(legacy_shares[0].0, "weekly");
    assert_eq!(legacy_shares[0].1, Some("3p"));
    assert_eq!(legacy_shares[0].2.my_est_pct, 12.0);
}

#[test]
fn v12_ttl_live_countdown_and_ttl_warn_sec_threshold() {
    let mut state = UsagePageState::new();
    let t0 = Instant::now();
    state.dashboard.active_context.ttl_remaining_sec = Some(218);
    state.dashboard_loaded_at = Some(t0);

    assert_eq!(state.effective_ttl_remaining_sec_at(t0), Some(218));
    assert_eq!(
        state.effective_ttl_remaining_sec_at(t0 + Duration::from_secs(18)),
        Some(200)
    );
    assert_eq!(
        state.effective_ttl_remaining_sec_at(t0 + Duration::from_secs(218)),
        Some(0)
    );
    assert_eq!(
        state.effective_ttl_remaining_sec_at(t0 + Duration::from_secs(999)),
        Some(0)
    );

    // Threshold strictly respects ttl_warn_sec instead of hardcoded 120s.
    assert!(is_ttl_warning(Some(218), 300));
    assert!(!is_ttl_warning(Some(218), 180));
    assert!(is_ttl_warning(Some(180), 180));
    assert!(is_ttl_warning(Some(0), 180));
    assert!(!is_ttl_warning(None, 300));

    // Missing TTL remains None (renders em-dash), never coerced to 0.
    state.dashboard.active_context.ttl_remaining_sec = None;
    assert_eq!(
        state.effective_ttl_remaining_sec_at(t0 + Duration::from_secs(5)),
        None
    );

    // Contract §9.2 source labels
    assert_eq!(translate_ttl_source("learned"), "安全估算");
    assert_eq!(translate_ttl_source("prior"), "默认先验");
}

#[gpui_kit::test]
fn headless_usage_v12_dual_pool_dual_family_switches_and_ttl_timer_lifecycle(
    cx: &mut TestAppContext,
) {
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().expect("sample mock ledger");
    let settings = ag_settings::Settings::default();

    let (handle, view, _, _) =
        open_headless_usage_panel_sized(cx, DEFAULT_WINDOW_WIDTH, 2400.0, move |action, _| {
            match action {
                "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
                "GetUsageLedger" => Ok(json!({ "ok": true, "data": mock_ledger })),
                "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
                "GetSettings" => Ok(json!({
                    "ok": true,
                    "data": {
                        "requested": { "settings": settings, "revision": "rev-v12" },
                        "effective": settings,
                        "error": null,
                        "pending_restart": false
                    }
                })),
                _ => Ok(json!({ "ok": true, "data": {} })),
            }
        });

    // Enter Usage page -> TTL timer must start and dashboard_loaded_at must be stamped.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(view.read(cx).usage.dashboard_loaded_at.is_some());
        assert!(
            view.read(cx)._usage_ttl_timer.is_some(),
            "TTL 1s ticker must be active on Page::Usage when ttl_remaining_sec > 0"
        );

        // Switch to Accounts view and verify 4 dual-pool gauges, 2 family-share rows, and both Switch states.
        window.click("nav-usage-accounts", cx);
        window.render_frame(cx);

        assert_eq!(
            window
                .find("usage-quota-gemini-5h-ultra-family-value")
                .label(),
            Some("68.0%")
        );
        assert_eq!(
            window
                .find("usage-quota-gemini-weekly-ultra-family-value")
                .label(),
            Some("81.5%")
        );
        assert_eq!(
            window.find("usage-quota-3p-5h-ultra-family-value").label(),
            Some("54.0%")
        );
        assert_eq!(
            window
                .find("usage-quota-3p-weekly-ultra-family-value")
                .label(),
            Some("72.0%")
        );

        let fs_5h = window
            .find("usage-family-bar-ultra-family-5h")
            .label()
            .unwrap_or_default()
            .to_string();
        let fs_weekly = window
            .find("usage-family-bar-ultra-family-weekly")
            .label()
            .unwrap_or_default()
            .to_string();
        // Under v1.6 default priority, solo_window_calibrated is selected first.
        assert!(
            fs_5h.contains("Gemini · 5h窗口") && fs_5h.contains("35.9%"),
            "5h family share row must display pool+window and solo_window_calibrated estimate, got: {fs_5h}"
        );
        assert!(
            fs_weekly.contains("Gemini · 周窗口") && fs_weekly.contains("20.3%"),
            "weekly family share row must display pool+window and solo_window_calibrated estimate, got: {fs_weekly}"
        );

        // Switching to builtin_default shows built-in fallback estimates.
        window.click("btn-usage-calib-ultra-family-builtin_default", cx);
        window.render_frame(cx);
        let fs_5h_def = window
            .find("usage-family-bar-ultra-family-5h")
            .label()
            .unwrap_or_default()
            .to_string();
        let fs_weekly_def = window
            .find("usage-family-bar-ultra-family-weekly")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            fs_5h_def.contains("Gemini · 5h窗口") && fs_5h_def.contains("31.8%"),
            "builtin_default 5h estimate mismatch, got: {fs_5h_def}"
        );
        assert!(
            fs_weekly_def.contains("Gemini · 周窗口") && fs_weekly_def.contains("19.2%"),
            "builtin_default weekly estimate mismatch, got: {fs_weekly_def}"
        );

        assert!(view.read(cx).usage.overlay_enabled);
        assert!(!view.read(cx).usage.ledger.quota_auto_cli);

        // Leave Page::Usage -> TTL ticker must cancel immediately (no background idle spin).
        window.click("nav-overview", cx);
        window.render_frame(cx);
        assert!(
            view.read(cx)._usage_ttl_timer.is_none(),
            "leaving Page::Usage must cancel the 1s TTL ticker immediately"
        );
    })
    .unwrap();
}

#[test]
fn v14_ttl_override_validation_and_source_labels() {
    use crate::usage_settings::validate_ttl_override_sec;
    assert_eq!(validate_ttl_override_sec("0"), Ok(0));
    assert_eq!(validate_ttl_override_sec(""), Ok(0));
    assert_eq!(validate_ttl_override_sec("60"), Ok(60));
    assert_eq!(validate_ttl_override_sec("600"), Ok(600));
    assert_eq!(validate_ttl_override_sec("3600"), Ok(3600));
    assert!(validate_ttl_override_sec("59").is_err());
    assert!(validate_ttl_override_sec("3601").is_err());
    assert!(validate_ttl_override_sec("abc").is_err());

    assert_eq!(translate_ttl_source("manual"), "自定义 TTL");
    assert_eq!(translate_ttl_source("learned"), "安全估算");
    assert_eq!(translate_ttl_source("prior"), "默认先验");
}

#[test]
fn v14_session_curve_viewport_zoom_pan_and_min_bucket_cache_bust() {
    use crate::usage_charts::{CACHE_HIT_MAX_BARS, bucket_cache_hit_min};
    use crate::usage_state::{SessionCurveViewport, build_mock_long_step_series};

    let series = build_mock_long_step_series();
    assert_eq!(series.len(), 360);

    let mut vp = SessionCurveViewport::full(series.len());
    assert_eq!((vp.start, vp.end), (0, 360));
    assert_eq!(vp.zoom_percent(), 100);

    // Zoom in around right side (anchor 0.75) -> span shrinks, anchor stays bounded
    vp.zoom_at(0.5, 0.75);
    let span1 = vp.visible_len();
    assert!((1..360).contains(&span1));
    assert!(vp.end <= 360);

    // Drag pan right (positive dx) pulls earlier steps into view and clamps at 0
    vp.last_canvas_width = 500.0;
    let s0 = vp.start;
    let e0 = vp.end;
    vp.pan_by_delta_px(s0, e0, 200.0);
    assert!(vp.start < s0);
    vp.pan_by_delta_px(s0, e0, 99999.0);
    assert_eq!(vp.start, 0);
    assert_eq!(vp.end, span1);

    // Reset restores full overview
    vp.reset();
    assert_eq!((vp.start, vp.end), (0, 360));

    // Min-bucketing > 120 points must preserve the lowest cache hit valley AND cache_bust markers
    let buckets = bucket_cache_hit_min(&series, CACHE_HIT_MAX_BARS);
    assert_eq!(buckets.len(), CACHE_HIT_MAX_BARS);
    let global_min = series
        .iter()
        .filter_map(|p| p.cache_hit_rate)
        .fold(f64::INFINITY, f64::min);
    let bucket_min = buckets
        .iter()
        .filter_map(|b| b.min_rate)
        .fold(f64::INFINITY, f64::min);
    assert!(
        (bucket_min - global_min).abs() < 1e-6,
        "min-bucketing must preserve exact minimum valley ({global_min}), got {bucket_min}"
    );
    assert_eq!(
        buckets.iter().filter(|b| b.cache_bust).count(),
        4,
        "all 4 cache_bust markers must survive downsampling"
    );
}

#[test]
fn v14_cache_hit_good_color_decoupled_from_first_account_series() {
    use crate::theme::PanelPalette;
    use crate::usage_charts::cache_hit_good_color;

    for palette in [PanelPalette::light(), PanelPalette::dark()] {
        assert_ne!(
            cache_hit_good_color(palette),
            palette.chart_series[0],
            "cache hit >=70% color must never collide with first account series color"
        );
    }
}

#[test]
fn v14_hover_step_index_mapping_and_fixed_readout_format() {
    use crate::model::StepSeriesPoint;
    use crate::usage_charts::format_step_hover_readout;
    use crate::usage_state::SessionCurveViewport;

    let vp = SessionCurveViewport::full(360);
    assert_eq!(vp.step_index_at_ratio(0.0, 360), Some(0));
    assert_eq!(vp.step_index_at_ratio(1.0, 360), Some(359));
    assert_eq!(vp.step_index_at_ratio(0.5, 360), Some(180));

    let accounts = vec![UsageAccountSummary {
        id: "ultra-family".into(),
        label: "Ultra 家庭共享组".into(),
        ..Default::default()
    }];
    let pt = StepSeriesPoint {
        step_idx: 173,
        turn_number: 15,
        ts_ms: 1_797_728_410_000,
        account_id: "ultra-family".into(),
        model_display: "Gemini 2.5 Pro".into(),
        context_tokens: Some(152_400),
        cache_hit_rate: Some(41.2),
        ttft_ms: Some(1_120.0),
        tps_e2e: Some(53.1),
        tps_decode: Some(71.4),
        compacted: false,
        cache_bust: true,
    };
    let line = format_step_hover_readout(&pt, &accounts, false);
    assert!(
        line.starts_with("步 #173 · ")
            && line.contains("Ultra 家庭共享组")
            && line.contains("上下文 152.4K")
            && line.contains("缓存命中 41.2%（缓存突变）")
            && line.contains("首字 1.12s")
            && line.contains("53.1 t/s"),
        "unexpected readout format: {line}"
    );
}

#[test]
fn v14_calibration_estimate_deserialization_multi_formula_and_contamination_warning() {
    let raw: UsageLedger = serde_json::from_value(json!({
        "active_account_id": "ultra-family",
        "solo_claimed_snapshot_ids": ["snap-1"],
        "accounts": [{
            "id": "ultra-family",
            "label": "Ultra",
            "is_family_pool": true,
            "family_share_models": [{
                "formula_id": "solo_window_calibrated",
                "label": "本号独用窗口标定",
                "window": "5h",
                "bucket": "gemini",
                "pool_capacity_usd_est": 88.5,
                "sample_count": 4,
                "contamination_warning": true,
                "pool_used_delta_pct": 49.5,
                "my_est_pct": 35.9,
                "others_est_pct": 13.6,
                "budget_pct": 33.3,
                "level": "over",
                "precision": "estimated"
            }]
        }]
    }))
    .expect("v1.4 UsageLedger must deserialize");

    assert_eq!(raw.solo_claimed_snapshot_ids, vec!["snap-1"]);
    let est = &raw.accounts[0].family_share_models[0];
    assert_eq!(est.formula_id, "solo_window_calibrated");
    assert_eq!(est.sample_count, 4);
    assert!(est.contamination_warning);
    assert!((est.pool_capacity_usd_est - 88.5).abs() < 1e-6);
}

#[gpui_kit::test]
fn headless_usage_v14_anti_misclick_attribution_modal_and_restore_payload(cx: &mut TestAppContext) {
    let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_cb = calls.clone();
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().expect("sample mock ledger");
    let settings = ag_settings::Settings::default();

    let (handle, _, _, _) = open_headless_usage_panel_sized(
        cx,
        DEFAULT_WINDOW_WIDTH,
        2200.0,
        move |action, payload| {
            calls_cb
                .lock()
                .unwrap()
                .push((action.to_string(), payload.clone()));
            match action {
                "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
                "GetUsageLedger" | "RestoreUsageSessionAttribution" => {
                    Ok(json!({ "ok": true, "data": mock_ledger }))
                }
                "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
                "GetSettings" => Ok(json!({
                    "ok": true,
                    "data": {
                        "requested": { "settings": settings, "revision": "rev-v14" },
                        "effective": settings,
                        "error": null,
                        "pending_restart": false
                    }
                })),
                _ => Ok(json!({ "ok": true, "data": {} })),
            }
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage-sessions", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("usage-assign-account-pro-solo").is_none());
        assert!(window.try_find("usage-curve-readout-bar").is_some());

        window.click("btn-usage-open-adjust-attribution", cx);
        window.render_frame(cx);
        assert!(window.try_find("btn-usage-adjust-mode-range").is_some());
        assert!(window.try_find("btn-usage-adjust-mode-seg").is_some());
        assert!(window.try_find("btn-usage-adjust-mode-whole").is_some());

        // Restore confirmation flow -> strict payload { session_id, cascade_subagents }
        window.click("btn-usage-adjust-restore", cx);
        window.render_frame(cx);
        window.click("btn-usage-adjust-restore-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let recorded = calls.lock().unwrap();
    let restore_call = recorded
        .iter()
        .find(|(name, _)| name == "RestoreUsageSessionAttribution")
        .expect("RestoreUsageSessionAttribution must be called");
    let obj = restore_call.1.as_object().expect("JSON object payload");
    assert_eq!(obj.len(), 2, "strict deny_unknown_fields payload keys");
    assert_eq!(
        obj.get("session_id").and_then(Value::as_str),
        Some("sess-01-quiet-console")
    );
    assert_eq!(
        obj.get("cascade_subagents").and_then(Value::as_bool),
        Some(true)
    );
}

#[gpui_kit::test]
fn headless_usage_v14_multi_formula_solo_claimed_ttl_override_and_reset_ledger(
    cx: &mut TestAppContext,
) {
    let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_cb = calls.clone();
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().expect("sample mock ledger");
    let settings = ag_settings::Settings::default();

    let (handle, view, _, _) = open_headless_usage_panel_sized(
        cx,
        DEFAULT_WINDOW_WIDTH,
        3400.0,
        move |action, payload| {
            calls_cb
                .lock()
                .unwrap()
                .push((action.to_string(), payload.clone()));
            match action {
                "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
                "GetUsageLedger" | "SetUsageQuotaSoloClaimed" => {
                    Ok(json!({ "ok": true, "data": mock_ledger }))
                }
                "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
                "ResetUsageLedger" => Ok(json!({
                    "ok": true,
                    "data": {
                        "reset_at_ms": 1_797_798_000_000u64,
                        "backup_dir": "data/usage/backups/reset-test",
                        "cleared_sessions": 3usize,
                        "cleared_steps": 360usize,
                        "ledger": mock_ledger
                    }
                })),
                "GetSettings" => Ok(json!({
                    "ok": true,
                    "data": {
                        "requested": { "settings": settings, "revision": "rev-v14" },
                        "effective": settings,
                        "error": null,
                        "pending_restart": false
                    }
                })),
                _ => Ok(json!({ "ok": true, "data": {} })),
            }
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage-accounts", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Switch formula to solo_window_calibrated -> contamination alert renders
        window.click("btn-usage-calib-ultra-family-solo_window_calibrated", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("usage-calib-contamination-ultra-family-5h")
                .is_some(),
            "contamination warning must render for solo_window_calibrated"
        );

        // Expand snapshots disclosure and toggle solo_claimed checkbox on q-1797730800000-2
        window.click("usage-disclosure-snapshots", cx);
        window.render_frame(cx);
        window.click("chk-usage-snap-solo-q-1797730800000-2", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Expand capsule disclosure -> switch TTL mode to custom -> pre-fills 600 -> save
        window.click("usage-disclosure-capsule", cx);
        window.render_frame(cx);
        window.click("usage-ttl-mode-custom", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx)
                .usage_inputs
                .ttl_override_sec
                .read(cx)
                .value()
                .as_ref(),
            "600"
        );
        window.click("btn-usage-save-capsule", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Expand maintenance disclosure -> open reset ledger modal -> confirm
        window.click("usage-disclosure-maintenance", cx);
        window.render_frame(cx);
        window.click("btn-usage-open-reset-ledger", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-modal-reset-ledger").is_some());
        window.click("btn-usage-reset-ledger-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let recorded = calls.lock().unwrap();
    assert!(recorded.iter().any(|(name, p)| {
        name == "SetUsageQuotaSoloClaimed"
            && p.as_object().is_some_and(|o| o.len() == 2)
            && p.get("snapshot_id").and_then(Value::as_str) == Some("q-1797730800000-2")
            && p.get("solo_claimed").and_then(Value::as_bool) == Some(false)
    }));
    assert!(recorded.iter().any(|(name, p)| {
        name == "UpdateSettings"
            && p.get("key").and_then(Value::as_str) == Some("usage.ttl_override_sec")
            && p.get("value").and_then(Value::as_u64) == Some(600)
    }));
    assert!(recorded.iter().any(|(name, p)| {
        name == "ResetUsageLedger"
            && p.as_object().is_some_and(|o| o.len() == 2)
            && p.get("confirm").and_then(Value::as_str) == Some("RESET_USAGE_LEDGER")
            && p.get("clear_quota_snapshots").and_then(Value::as_bool) == Some(true)
    }));
}

#[test]
fn v073_tree_build_collapse_and_lt_connectors() {
    use crate::model::{UsageSessionSummary, UsageSubagentRow};
    use crate::usage_sessions::{build_flat_session_tree, format_subagent_tree_label};
    use crate::usage_state::SessionTreeRowKind;
    use std::collections::{BTreeMap, BTreeSet};

    let make_sess = |id: &str, proj: &str, title: &str, parent: Option<&str>| {
        serde_json::from_value::<UsageSessionSummary>(serde_json::json!({
            "session_id": id,
            "project_label": proj,
            "title": title,
            "short_code": id.chars().take(8).collect::<String>(),
            "parent_session_id": parent,
            "turns_count": 3,
            "total_tokens": 1000
        }))
        .unwrap()
    };

    let rows = vec![
        make_sess(
            "sess-a1-uuid",
            "antigravity",
            "[antigravity] 主对话 A1",
            None,
        ),
        make_sess(
            "sess-a1-sub1",
            "antigravity",
            "子代理调研员",
            Some("sess-a1-uuid"),
        ),
        make_sess(
            "8894f1cd-afae-4908",
            "antigravity",
            "Turn 1",
            Some("sess-a1-uuid"),
        ),
        make_sess(
            "deadbeef-0000-0000",
            "antigravity",
            "Turn 1",
            Some("sess-a1-uuid"),
        ),
        make_sess("sess-a2-uuid", "antigravity", "主对话 A2", None),
        make_sess("sess-b1-uuid", "other-proj", "项目 B 对话", None),
    ];
    let detail_subs = vec![
        UsageSubagentRow {
            session_id: "8894f1cd-afae-4908".to_string(),
            role: "research".to_string(),
            model_display: "Gemini 4 Neon".to_string(),
            turns_count: 1,
            total_tokens: 400,
        },
        UsageSubagentRow {
            session_id: "sess-a1-sub2".to_string(),
            role: "审查子代理".to_string(),
            model_display: "Gemini".to_string(),
            turns_count: 1,
            total_tokens: 200,
        },
    ];
    let cached_roles = BTreeMap::new();

    assert_eq!(
        format_subagent_tree_label("Turn 1", Some("research"), "8894f1cd", "8894f1cd-x", "ag"),
        "research · 8894f1cd"
    );
    assert_eq!(
        format_subagent_tree_label("Turn 1", None, "deadbeef", "deadbeef-x", "ag"),
        "子代理 · deadbeef"
    );
    assert_eq!(
        format_subagent_tree_label(
            "[ag] 自定义子任务",
            Some("self"),
            "12345678",
            "12345678-x",
            "ag"
        ),
        "自定义子任务"
    );

    // Default: projects expanded, conversations collapsed (unless selected child)
    let collapsed = BTreeSet::new();
    let mut expanded_convs = BTreeSet::new();
    let flat = build_flat_session_tree(
        &rows,
        Some("sess-a1-uuid"),
        &detail_subs,
        &cached_roles,
        Some("sess-a1-uuid"),
        &collapsed,
        &expanded_convs,
    );
    assert_eq!(flat.len(), 5); // 2 projects + 3 root convs
    assert!(matches!(
        &flat[1].kind,
        SessionTreeRowKind::Conversation { title, has_subagents: true, expanded: false, .. }
        if title == "主对话 A1"
    ));
    assert!(!flat[1].is_last_sibling);
    assert!(flat[2].is_last_sibling);

    // Expand A1 -> shows custom title, role+code for "Turn 1" with role, fallback+code without role, and detail-only subagent
    expanded_convs.insert("sess-a1-uuid".to_string());
    let flat_exp = build_flat_session_tree(
        &rows,
        Some("sess-a1-uuid"),
        &detail_subs,
        &cached_roles,
        Some("sess-a1-uuid"),
        &collapsed,
        &expanded_convs,
    );
    assert_eq!(flat_exp.len(), 9);
    assert!(matches!(
        &flat_exp[2].kind,
        SessionTreeRowKind::Subagent { name, .. } if name == "子代理调研员"
    ));
    assert!(flat_exp[2].parent_continues);
    assert!(!flat_exp[2].is_last_sibling);
    assert!(matches!(
        &flat_exp[3].kind,
        SessionTreeRowKind::Subagent { name, .. } if name == "research · 8894f1cd"
    ));
    assert!(matches!(
        &flat_exp[4].kind,
        SessionTreeRowKind::Subagent { name, .. } if name == "子代理 · deadbeef"
    ));
    assert!(matches!(
        &flat_exp[5].kind,
        SessionTreeRowKind::Subagent { name, .. } if name.starts_with("审查子代理 · ")
    ));
    assert!(flat_exp[5].parent_continues);
    assert!(flat_exp[5].is_last_sibling);

    // Cached role survives when switching away from detail_parent_id
    let mut cached_with_role = BTreeMap::new();
    cached_with_role.insert("8894f1cd-afae-4908".to_string(), "research".to_string());
    let flat_cached = build_flat_session_tree(
        &rows,
        Some("sess-a2-uuid"),
        &[],
        &cached_with_role,
        Some("sess-a2-uuid"),
        &collapsed,
        &expanded_convs,
    );
    assert!(matches!(
        &flat_cached[3].kind,
        SessionTreeRowKind::Subagent { name, .. } if name == "research · 8894f1cd"
    ));

    // Independent project collapse hides only antigravity children
    let mut collapsed_ag = BTreeSet::new();
    collapsed_ag.insert("antigravity".to_string());
    let flat_col = build_flat_session_tree(
        &rows,
        Some("sess-a1-uuid"),
        &detail_subs,
        &cached_roles,
        None,
        &collapsed_ag,
        &expanded_convs,
    );
    assert_eq!(flat_col.len(), 3); // proj antigravity + proj other-proj + sess-b1

    // Selecting a child subagent auto-expands its parent conversation branch
    let flat_auto = build_flat_session_tree(
        &rows,
        Some("sess-a1-uuid"),
        &detail_subs,
        &cached_roles,
        Some("sess-a1-sub1"),
        &BTreeSet::new(),
        &BTreeSet::new(),
    );
    assert_eq!(flat_auto.len(), 9);
}

#[test]
fn v073_adaptive_cache_bars_soft_cap_and_minmax_decimation() {
    use crate::usage_charts::{
        bucket_cache_hit_min, compute_cache_hit_max_bars, compute_soft_cap_max,
        decimate_polyline_minmax,
    };
    use crate::usage_state::build_mock_long_step_series;

    assert_eq!(compute_cache_hit_max_bars(100.0), 48);
    assert_eq!(compute_cache_hit_max_bars(600.0), 150);
    assert_eq!(compute_cache_hit_max_bars(4000.0), 360);

    let series = build_mock_long_step_series();
    let max_bars = compute_cache_hit_max_bars(600.0);
    let buckets = bucket_cache_hit_min(&series, max_bars);
    assert_eq!(buckets.len(), max_bars);
    assert!(buckets.iter().all(|b| b.step_count >= 1));
    assert!(buckets.iter().map(|b| b.bust_count).sum::<usize>() == 4);
    assert!(buckets.iter().any(|b| match (b.min_rate, b.max_rate) {
        (Some(mn), Some(mx)) => mx >= mn,
        _ => false,
    }));

    // Extreme TTFT outlier (39.4s) should soft-cap when normal samples are ~1.2s
    let mut ttft: Vec<Option<f64>> = (0..20).map(|i| Some(1000.0 + (i as f64) * 50.0)).collect();
    ttft.push(Some(39_450.0));
    let (scale_max, raw_max, clipped) = compute_soft_cap_max(&ttft, 100.0);
    assert!(clipped);
    assert!((raw_max - 39_450.0).abs() < 1e-6);
    assert!(scale_max < 5_000.0);

    // Min-Max decimation keeps vertex count <= 2*cols while preserving exact peak and trough
    let mut wave: Vec<Option<f64>> = (0..400).map(|_| Some(50.0)).collect();
    wave[123] = Some(999.0);
    wave[277] = Some(1.0);
    let dec = decimate_polyline_minmax(&wave, 40);
    assert!(dec.len() <= 80);
    assert!(dec.iter().any(|&(_, v)| (v - 999.0).abs() < 1e-6));
    assert!(dec.iter().any(|&(_, v)| (v - 1.0).abs() < 1e-6));
}

#[test]
fn v073_minimap_drag_resize_and_wheel_passthrough_guard() {
    use crate::usage_state::{OUTER_SCROLL_COOLDOWN_MS, SessionCurveViewport};
    use std::time::{Duration, Instant};

    let mut vp = SessionCurveViewport::full(400);
    vp.minimap_width = 400.0;
    vp.start = 100;
    vp.end = 200;

    // Pan right moves window right
    assert!(vp.minimap_pan_by_delta_px(100, 200, 50.0));
    assert_eq!((vp.start, vp.end), (150, 250));

    // Resize left edge moves start, keeps end
    assert!(vp.minimap_resize_left_px(150, 250, -30.0));
    assert_eq!((vp.start, vp.end), (120, 250));

    // Resize right edge moves end, keeps start
    assert!(vp.minimap_resize_right_px(120, 250, 40.0));
    assert_eq!((vp.start, vp.end), (120, 290));

    // Jump centers window around ratio
    assert!(vp.minimap_jump_to_ratio(0.25));
    assert_eq!(vp.end - vp.start, 170);

    // Wheel pass-through inertia guard
    let t0 = Instant::now();
    vp.note_outer_detail_scroll(t0);
    assert!(!vp.should_minimap_capture_wheel(t0 + Duration::from_millis(120)));
    let t_after = t0 + Duration::from_millis(OUTER_SCROLL_COOLDOWN_MS + 10);
    assert!(vp.should_minimap_capture_wheel(t_after));
    // Stays armed across continuous ticks even if slightly spaced
    assert!(vp.should_minimap_capture_wheel(t_after + Duration::from_millis(200)));
    // Disarming on pointer leave resets hold
    vp.disarm_minimap_wheel();
    vp.note_outer_detail_scroll(t_after + Duration::from_millis(250));
    assert!(!vp.should_minimap_capture_wheel(t_after + Duration::from_millis(300)));
}

#[gpui_kit::test]
fn v073_sessions_4tabs_tree_and_accounts_fit_1180x840(cx: &mut TestAppContext) {
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().unwrap();
    let settings = ag_settings::Settings::default();
    let (handle, _view, _, _) = open_headless_usage_panel_sized(
        cx,
        DEFAULT_WINDOW_WIDTH,
        840.0,
        move |action, _payload| match action {
            "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
            "GetUsageLedger" => Ok(json!({ "ok": true, "data": mock_ledger })),
            "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-v073" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        },
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage-sessions", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("usage-curve-minimap").is_some());
        assert!(window.try_find("usage-session-tab-timeline").is_some());
        assert!(window.try_find("usage-session-tab-lifecycle").is_some());
        assert!(window.try_find("usage-session-tab-subagents").is_some());
        assert!(window.try_find("usage-session-tab-annotation").is_some());

        // Collapse project 0 -> verify conversation row hides, then re-expand
        assert!(
            window
                .try_find("usage-session-item-sess-01-quiet-console")
                .is_some()
        );
        window.click("usage-tree-project-0", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("usage-session-item-sess-01-quiet-console")
                .is_none(),
            "collapsing project must hide child conversations"
        );
        window.click("usage-tree-project-0", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("usage-session-item-sess-01-quiet-console")
                .is_some()
        );

        // Verify all 4 lazy tabs switch cleanly
        window.click("usage-session-tab-lifecycle", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-session-timeline").is_some());
        window.click("usage-session-tab-subagents", cx);
        window.render_frame(cx);
        window.click("usage-session-tab-annotation", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-context-hogs-bar").is_some());
        assert!(window.try_find("usage-session-annotation").is_some());
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.click("nav-usage-accounts", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for id in [
            "usage-disclosure-snapshots",
            "usage-disclosure-capsule",
            "usage-disclosure-maintenance",
        ] {
            let snap = window
                .try_find(id)
                .unwrap_or_else(|| panic!("expected disclosure row {id}"));
            let bottom = f32::from(snap.bounds().bottom());
            assert!(
                bottom <= 840.0,
                "disclosure row {id} bottom ({bottom:.1}px) overflows 840px viewport"
            );
        }
    })
    .unwrap();
}

#[test]
fn v16_and_v15_models_deserialize_cleanly() {
    use crate::model::{UsageModelRow, UsageSessionDetail, UsageSessionSummary};

    let ledger: UsageLedger = serde_json::from_value(json!({
        "active_account_id": "ultra-family",
        "solo_windows": [{
            "id": "sw-1",
            "account_id": "ultra-family",
            "start_ms": 1_797_700_000_000u64,
            "end_ms": 1_797_718_000_000u64,
            "note": "凌晨独享",
            "created_at_ms": 1_797_720_000_000u64
        }],
        "auto_probe_status": {
            "last_attempt_ms": 1_797_730_800_000u64,
            "last_success_ms": 1_797_730_800_000u64,
            "next_due_ms": 1_797_731_100_000u64,
            "last_result": "ok",
            "last_error_code": null,
            "consecutive_failures": 0,
            "interval_min": 5
        },
        "accounts": [{
            "id": "ultra-family",
            "label": "Ultra",
            "is_family_pool": true,
            "family_share_models": [{
                "formula_id": "solo_window_calibrated",
                "label": "独用窗口标定",
                "window": "weekly",
                "bucket": "gemini",
                "pool_capacity_usd_est": 812.0,
                "sample_count": 3,
                "r_squared": 0.972,
                "truncated_by_pool_cap": true,
                "calibration_method": "wls_linear"
            }]
        }]
    }))
    .expect("v1.6 UsageLedger must deserialize");
    assert_eq!(ledger.solo_windows.len(), 1);
    assert_eq!(
        ledger.auto_probe_status.as_ref().map(|s| s.interval_min),
        Some(5)
    );
    let est = &ledger.accounts[0].family_share_models[0];
    assert_eq!(est.r_squared, Some(0.972));
    assert!(est.truncated_by_pool_cap);
    assert_eq!(est.calibration_method, "wls_linear");

    let model_row: UsageModelRow = serde_json::from_value(json!({
        "model_id": "gemini-2.5-pro",
        "efforts_breakdown": [{ "effort": "High", "requests": 12, "total_tokens": 50000 }]
    }))
    .expect("v1.5 UsageModelRow must deserialize");
    assert_eq!(model_row.efforts_breakdown.len(), 1);
    assert_eq!(model_row.efforts_breakdown[0].effort, "High");

    let summary: UsageSessionSummary = serde_json::from_value(json!({
        "session_id": "s-1",
        "distinct_model_count": 2,
        "models_used": [{ "model_id": "m1", "model_display": "M1", "steps_count": 3, "total_tokens": 1000, "cost_usd_est": 0.1, "share_pct": 100.0, "efforts": ["High"] }],
        "is_orchestrator": true,
        "orchestrator_roles": {
            "planner_model_id": "p1",
            "planner_model_display": "Planner",
            "executor_model_id": "e1",
            "executor_model_display": "Executor"
        }
    }))
    .expect("v1.5 UsageSessionSummary must deserialize");
    assert_eq!(summary.distinct_model_count, 2);
    assert!(summary.is_orchestrator);
    let detail: UsageSessionDetail = serde_json::from_value(json!({
        "session_id": "s-1",
        "distinct_model_count": 2,
        "models_used": [{ "model_id": "m1", "model_display": "M1", "steps_count": 3, "total_tokens": 1000, "cost_usd_est": 0.1, "share_pct": 100.0, "efforts": ["High"] }]
    }))
    .expect("v1.5 UsageSessionDetail must deserialize");
    assert_eq!(detail.models_used.len(), 1);
}

#[gpui_kit::test]
fn v074_solo_window_auto_probe_truncation_warning_and_review_r09_fixes(cx: &mut TestAppContext) {
    let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_cb = calls.clone();
    let (mock_dash, mock_detail) = sample_mock_dashboard();
    let mock_ledger = mock_dash.ledger.clone().expect("sample mock ledger");
    let settings = ag_settings::Settings::default();

    let (handle, view, _, _) = open_headless_usage_panel_sized(
        cx,
        DEFAULT_WINDOW_WIDTH,
        3400.0,
        move |action, payload| {
            calls_cb
                .lock()
                .unwrap()
                .push((action.to_string(), payload.clone()));
            match action {
                "GetUsageDashboard" => Ok(json!({ "ok": true, "data": mock_dash })),
                "GetUsageLedger" | "SetUsageSoloWindow" | "AssignUsageSessionAccount" => {
                    Ok(json!({ "ok": true, "data": mock_ledger }))
                }
                "GetUsageSession" => Ok(json!({ "ok": true, "data": mock_detail })),
                "GetSettings" => Ok(json!({
                    "ok": true,
                    "data": {
                        "requested": { "settings": settings, "revision": "rev-v074" },
                        "effective": settings,
                        "error": null,
                        "pending_restart": false
                    }
                })),
                _ => Ok(json!({ "ok": true, "data": {} })),
            }
        },
    );

    // 1. Overview model table renders v1.5 efforts_breakdown pills.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("usage-disclosure-models", cx);
        window.render_frame(cx);
        assert!(window.try_find("usage-model-efforts-0").is_some());

        // 2. Accounts page: no manual calibration button, default solo_window_calibrated,
        // truncation alert when switching to builtin_default, solo window modal add/remove,
        // and scheduled probe interval chip save.
        window.click("nav-usage-accounts", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("btn-usage-calibrate-ultra-family")
                .is_none()
        );
        assert!(
            window
                .try_find("usage-auto-probe-status-ultra-family")
                .is_some()
        );
        // solo_window_calibrated is default-selected without clicking.
        assert!(
            window
                .try_find("usage-calib-contamination-ultra-family-5h")
                .is_some(),
            "solo_window_calibrated should be auto-selected by default"
        );
        // Switch to builtin_default -> explicit truncation alert renders for weekly pool.
        window.click("btn-usage-calib-ultra-family-builtin_default", cx);
        window.render_frame(cx);
        let trunc = window
            .try_find("usage-calib-truncated-ultra-family-weekly")
            .expect("truncated_by_pool_cap must render explicit amber alert");
        assert_eq!(trunc.role(), Some(Role::Alert));

        // Open Solo Window Modal -> click preset -> add -> remove existing.
        window.click("btn-usage-solo-window-ultra-family", cx);
        window.render_frame(cx);
        window.click("btn-usage-solo-preset-today_dawn", cx);
        window.click("btn-usage-solo-window-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-usage-solo-window-del-sw-1797720000000-1", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-usage-solo-window-cancel", cx);
        window.click("usage-disclosure-capsule", cx);
        window.render_frame(cx);
        window.click("usage-probe-interval-chip-15", cx);
        window.render_frame(cx);
        assert_eq!(
            view.read(cx)
                .usage_inputs
                .quota_probe_interval_min
                .read(cx)
                .value()
                .as_ref(),
            "15"
        );
        window.click("btn-usage-save-capsule", cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 3. Sessions view: v1.5 multi-model chips, standalone subagent caret Button,
    // and whole-session attribution adjustment reloading detail + dashboard & clearing curve_cache.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage-sessions", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let (before_sess_loads, before_dash_loads) = {
        let recorded = calls.lock().unwrap();
        (
            recorded
                .iter()
                .filter(|(n, _)| n == "GetUsageSession")
                .count(),
            recorded
                .iter()
                .filter(|(n, _)| n == "GetUsageDashboard")
                .count(),
        )
    };

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("usage-session-models-chips").is_some());
        let caret_btn = window
            .try_find("usage-tree-toggle-sub-sess-01-quiet-console")
            .expect("standalone subagent caret Button must exist");
        assert_eq!(caret_btn.role(), Some(Role::Button));
        assert!(
            !view
                .read(cx)
                .usage
                .expanded_session_trees
                .contains("sess-01-quiet-console")
        );
        window.click("usage-tree-toggle-sub-sess-01-quiet-console", cx);
        window.render_frame(cx);
        assert!(
            view.read(cx)
                .usage
                .expanded_session_trees
                .contains("sess-01-quiet-console"),
            "clicking standalone caret Button must expand subagent tree"
        );
        window.click("usage-tree-toggle-sub-sess-01-quiet-console", cx);
        window.render_frame(cx);
        assert!(
            !view
                .read(cx)
                .usage
                .expanded_session_trees
                .contains("sess-01-quiet-console")
        );

        // Whole-session re-attribution must clear curve_cache and reload detail + dashboard.
        window.click("btn-usage-open-adjust-attribution", cx);
        window.render_frame(cx);
        window.click("btn-usage-adjust-mode-whole", cx);
        window.click("btn-usage-adjust-target-pro-solo", cx);
        window.click("btn-usage-adjust-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let recorded = calls.lock().unwrap();
    assert!(recorded.iter().any(|(name, p)| {
        name == "SetUsageSoloWindow"
            && p.get("op").and_then(Value::as_str) == Some("add")
            && p.get("id").is_none()
            && p.get("account_id").and_then(Value::as_str) == Some("ultra-family")
    }));
    assert!(recorded.iter().any(|(name, p)| {
        name == "SetUsageSoloWindow"
            && p.as_object().is_some_and(|o| o.len() == 2)
            && p.get("op").and_then(Value::as_str) == Some("remove")
            && p.get("id").and_then(Value::as_str) == Some("sw-1797720000000-1")
    }));
    assert!(recorded.iter().any(|(name, p)| {
        name == "UpdateSettings"
            && p.get("key").and_then(Value::as_str) == Some("usage.quota_probe_interval_min")
            && p.get("value").and_then(Value::as_u64) == Some(15)
    }));
    assert!(
        !recorded
            .iter()
            .any(|(name, _)| name == "RecordUsageQuotaSnapshot")
    );
    let after_sess_loads = recorded
        .iter()
        .filter(|(n, _)| n == "GetUsageSession")
        .count();
    let after_dash_loads = recorded
        .iter()
        .filter(|(n, _)| n == "GetUsageDashboard")
        .count();
    assert!(
        after_sess_loads > before_sess_loads,
        "whole-session assign must reload GetUsageSession"
    );
    assert!(
        after_dash_loads > before_dash_loads,
        "whole-session assign must reload GetUsageDashboard"
    );
}

#[test]
fn accounts_auto_probe_refresh_enforces_grace_throttle_cap_and_reset() {
    use crate::usage_state::{
        AUTO_PROBE_GRACE_BUFFER_MS, AUTO_PROBE_MAX_RETRIES_PER_DUE, AUTO_PROBE_REFRESH_THROTTLE_MS,
        UsagePageState,
    };

    let due = 1_797_730_000_000u64;
    let mut state = UsagePageState::new();
    state.loaded = true;
    state.quota_probe_interval_min = 5;
    state.ledger.quota_auto_cli = true;
    state.ledger.auto_probe_status = Some(crate::model::UsageAutoProbeStatus {
        interval_min: 5,
        next_due_ms: Some(due),
        last_success_ms: Some(due - 300_000),
        ..Default::default()
    });

    // Before due + grace buffer: must not refresh yet.
    assert!(!state.should_auto_refresh_accounts_ledger(due + AUTO_PROBE_GRACE_BUFFER_MS - 1));

    // At due + grace buffer: allowed.
    let first_t = due + AUTO_PROBE_GRACE_BUFFER_MS;
    assert!(state.should_auto_refresh_accounts_ledger(first_t));
    state.record_auto_probe_refresh_attempt(first_t);

    // Immediately after (within throttle): blocked.
    assert!(
        !state.should_auto_refresh_accounts_ledger(first_t + AUTO_PROBE_REFRESH_THROTTLE_MS - 1)
    );

    // Retry up to cap with throttle spacing.
    let mut t = first_t;
    for _ in 1..AUTO_PROBE_MAX_RETRIES_PER_DUE {
        t += AUTO_PROBE_REFRESH_THROTTLE_MS;
        assert!(state.should_auto_refresh_accounts_ledger(t));
        state.record_auto_probe_refresh_attempt(t);
    }
    // After hitting retry cap on the same next_due_ms: stops polling.
    assert!(!state.should_auto_refresh_accounts_ledger(t + AUTO_PROBE_REFRESH_THROTTLE_MS * 5));

    // When daemon advances next_due_ms, retry state resets and future due works cleanly.
    let mut next_ledger = state.ledger.clone();
    next_ledger.auto_probe_status.as_mut().unwrap().next_due_ms = Some(due + 300_000);
    next_ledger
        .auto_probe_status
        .as_mut()
        .unwrap()
        .last_success_ms = Some(due + 1_000);
    state.apply_refreshed_ledger(next_ledger);
    assert_eq!(state.auto_probe_due_retry_count, 0);
    assert!(!state.should_auto_refresh_accounts_ledger(due + 300_000));
    assert!(state.should_auto_refresh_accounts_ledger(due + 300_000 + AUTO_PROBE_GRACE_BUFFER_MS));

    // Disabled auto probe never triggers quiet refresh.
    state.quota_probe_interval_min = 0;
    assert!(!state.should_auto_refresh_accounts_ledger(due + 600_000));
}

#[gpui_kit::test]
fn accounts_view_b07_cli_auth_solo_timeline_dual_track_and_anomalies(cx: &mut TestAppContext) {
    let (handle, view, _, _) =
        open_headless_usage_panel_sized(cx, 1280.0, 900.0, |action, _| match action {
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
                    "app_module_enabled": true,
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
            let (mut dash, _) = sample_mock_dashboard();
            if let Some(ledger) = dash.ledger.as_mut() {
                if let Some(acct) = ledger.accounts.iter_mut().find(|a| a.id == "ultra-family") {
                    acct.is_currently_solo = true;
                    acct.active_solo_window_id = Some("sw-active-1".into());
                    acct.manual_weekly_pool_usd = Some(2400.0);
                    acct.effective_manual_weekly_pool_usd = 2400.0;
                    acct.solo_anomalies = vec![crate::model::SoloAnomalyAlert {
                        window_id: "sw-active-1".into(),
                        bucket: "gemini".into(),
                        window: "5h".into(),
                        start_ms: 1_797_700_000_000,
                        end_ms: 1_797_703_600_000,
                        quota_drop_pct: 12.5,
                        local_tokens: 0,
                        local_cost_usd: 0.0,
                        message: "本地零消耗但官方额度下跌".into(),
                    }];
                    acct.family_share_models
                        .push(crate::model::UsageCalibrationEstimate {
                            formula_id: "manual_reference".into(),
                            label: "手动参考周池".into(),
                            window: "weekly".into(),
                            bucket: "gemini".into(),
                            pool_capacity_usd_est: 2400.0,
                            sample_count: 1,
                            pool_used_delta_pct: 10.0,
                            my_est_pct: 4.0,
                            others_est_pct: 6.0,
                            budget_pct: 33.3,
                            level: "ok".into(),
                            precision: "estimated".into(),
                            ..Default::default()
                        });
                }
                ledger.solo_windows.push(crate::model::UsageSoloWindow {
                    id: "sw-active-1".into(),
                    account_id: "ultra-family".into(),
                    start_ms: 1_797_700_000_000,
                    start_mode: "fingerprint_zero".into(),
                    end_ms: None,
                    note: "持续独享中测试".into(),
                    created_at_ms: 1_797_700_000_000,
                });
                panel.usage.ledger = ledger.clone();
            }
            panel.usage.dashboard = dash;
            panel.usage.loaded = true;
            panel.usage.sub_view = crate::model::UsageSubView::Accounts;
            panel.cli_integration = Some(crate::model::CliIntegrationInfo {
                cli_auth_state: "not_signed_in".into(),
                login_command: "\"ag-cli.exe\" --ag-no-server login --no-browser".into(),
                pebrel_command: "\"ag-cli.exe\"".into(),
                ..Default::default()
            });
            panel.state.page = Page::Usage;
            panel.usage.loading = false;
            panel.usage.action_busy = false;
            cx.notify();
        });
        window.render_frame(cx);

        // CLI auth guide, solo direct badge, quick toggle, anomaly alert, and dual-track tabs
        assert!(window.try_find("usage-cli-auth-guide").is_some());
        assert!(window.try_find("btn-usage-cli-copy-login").is_some());
        assert!(
            window
                .try_find("usage-solo-direct-badge-ultra-family")
                .is_some()
        );
        assert!(
            window
                .try_find("btn-usage-solo-toggle-ultra-family")
                .is_some()
        );
        assert!(
            window
                .try_find("usage-solo-anomalies-ultra-family")
                .is_some()
        );
        assert!(
            window
                .try_find("btn-usage-calib-ultra-family-manual_reference")
                .is_some()
        );
        assert!(
            window
                .try_find("btn-usage-calib-ultra-family-solo_window_calibrated")
                .is_some()
        );
        assert!(
            window
                .try_find("btn-usage-calib-ultra-family-solo_account_calibrated")
                .is_none()
        );

        // Solo window modal exposes start/end mode controls and per-row Edit button
        window.click("btn-usage-solo-window-ultra-family", cx);
        window.render_frame(cx);
        assert!(window.try_find("btn-usage-solo-start-exact").is_some());
        assert!(window.try_find("btn-usage-solo-start-fp-zero").is_some());
        assert!(window.try_find("btn-usage-solo-end-unbounded").is_some());
        assert!(window.try_find("btn-usage-solo-end-custom").is_some());
        assert!(
            window
                .try_find("btn-usage-solo-window-edit-sw-active-1")
                .is_some()
        );
        window.click("btn-usage-solo-window-cancel", cx);
        window.render_frame(cx);

        // Account modal exposes manual weekly pool USD input when family pool is enabled
        window.click("btn-usage-edit-ultra-family", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("usage-input-account-weekly-pool-usd")
                .is_some()
        );
    })
    .unwrap();
}

#[test]
fn r03_f02_and_f06_display_share_and_manual_reference_fit_meta() {
    let manual = crate::model::UsageCalibrationEstimate {
        formula_id: "manual_reference".into(),
        calibration_method: "manual_reference".into(),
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
    };
    let meta = format_calibration_fit_meta(&manual);
    assert_eq!(meta, "手动参考池容 $2400");
    assert!(!meta.contains("0组"));

    let solo_acct = UsageAccountSummary {
        id: "ultra-solo".into(),
        is_family_pool: true,
        is_currently_solo: true,
        share_budget_pct: 50.0,
        family_share_5h_bucket: Some("gemini".into()),
        family_share_5h: Some(UsageFamilyShare {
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
        ..Default::default()
    };
    let resolved = resolve_display_family_share(&solo_acct, &manual);
    assert_eq!(resolved.precision, "exact_solo");
    assert!((resolved.my_est_pct - 20.0).abs() < 1e-9);
    assert!((resolved.others_est_pct - 0.0).abs() < 1e-9);
    assert!(!resolved.truncated_by_pool_cap);
    assert_eq!(resolved.formula_id, "manual_reference");

    // Non-primary model falls back to enforcing exact_solo directly from pool_used_delta_pct.
    let mut other_bucket = manual.clone();
    other_bucket.bucket = "3p".into();
    other_bucket.pool_used_delta_pct = 45.0;
    other_bucket.my_est_pct = 12.0;
    other_bucket.others_est_pct = 33.0;
    let resolved_other = resolve_display_family_share(&solo_acct, &other_bucket);
    assert_eq!(resolved_other.precision, "exact_solo");
    assert!((resolved_other.my_est_pct - 45.0).abs() < 1e-9);
    assert!((resolved_other.others_est_pct - 0.0).abs() < 1e-9);
    assert_eq!(resolved_other.level, "warn");
    assert!(!resolved_other.truncated_by_pool_cap);
}

#[test]
fn r04_f01_non_utc8_solo_window_preset_and_edit_roundtrip_symmetry() {
    use crate::usage_settings::{
        compute_solo_window_preset_with_offset, format_datetime_full_with_offset,
    };
    let now_ms =
        ag_settings::parse_flexible_datetime_ms("2026-12-22T02:30:00Z", 0).expect("valid UTC");
    for offset_min in [-300, 0, 330, 480, 540] {
        let formatted = format_datetime_full_with_offset(now_ms, offset_min);
        let parsed = ag_settings::parse_flexible_datetime_ms(&formatted, offset_min)
            .expect("formatted local datetime must parse back cleanly");
        assert_eq!(
            parsed, now_ms,
            "offset={offset_min} roundtrip mismatch: {formatted}"
        );

        let (s2, e2, _) = compute_solo_window_preset_with_offset("last_2h", now_ms, offset_min);
        let ps2 = ag_settings::parse_flexible_datetime_ms(&s2, offset_min).unwrap();
        let pe2 = ag_settings::parse_flexible_datetime_ms(&e2, offset_min).unwrap();
        assert_eq!(pe2 - ps2, 2 * 3_600_000);
        assert_eq!(pe2, now_ms);

        let (sd, ed, _) = compute_solo_window_preset_with_offset("today_dawn", now_ms, offset_min);
        let psd = ag_settings::parse_flexible_datetime_ms(&sd, offset_min).unwrap();
        let ped = ag_settings::parse_flexible_datetime_ms(&ed, offset_min).unwrap();
        assert_eq!(ped - psd, 5 * 3_600_000);
    }
}

#[gpui_kit::test]
fn b09_sessions_range_badge_and_550k_context_ceiling_ui(cx: &mut TestAppContext) {
    let (mut dash, mut detail) = sample_mock_dashboard();
    for pt in &mut detail.step_series {
        pt.context_tokens = Some(pt.context_tokens.unwrap_or(0).min(321_200));
    }
    if let Some(last) = detail.step_series.last_mut() {
        last.context_tokens = Some(321_200);
    }
    dash.sessions.iter_mut().for_each(|s| {
        s.current_context = s.current_context.min(321_200);
    });
    let dash_clone = dash.clone();
    let detail_clone = detail.clone();
    let settings = ag_settings::Settings::default();

    let (handle, view, _, _) =
        open_headless_usage_panel_sized(cx, 1280.0, 960.0, move |action, _| match action {
            "GetUsageDashboard" => Ok(json!({ "ok": true, "data": dash_clone })),
            "GetUsageSession" => Ok(json!({ "ok": true, "data": detail_clone })),
            "GetSettings" => Ok(json!({
                "ok": true,
                "data": {
                    "requested": { "settings": settings, "revision": "rev-b09" },
                    "effective": settings,
                    "error": null,
                    "pending_restart": false
                }
            })),
            _ => Ok(json!({ "ok": true, "data": {} })),
        });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-usage-sessions", cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !view.read(cx).usage.sessions_filters_open,
            "filters start collapsed"
        );
        let badge = window.find("usage-sessions-range-badge");
        assert!(
            badge.label().is_some_and(|l| l.contains("全部")),
            "collapsed Sessions header must show active range badge, got: {:?}",
            badge.label()
        );
        let ceiling = window.find("usage-curve-ctx-ceiling");
        let label = ceiling.label().unwrap_or_default().to_string();
        assert!(
            label.contains("321.2K") && label.contains("550"),
            "context ceiling must use 550K baseline when peak < 550K, got: {label}"
        );
    })
    .unwrap();

    // Expanding peak above 550K scales Y-axis ceiling dynamically.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            if let Some(d) = panel.usage.session_detail.as_mut()
                && let Some(last) = d.step_series.last_mut()
            {
                last.context_tokens = Some(620_000);
            }
            panel.usage.curve_cache = None;
            panel.usage.viewport_curves_cache.borrow_mut().take();
            cx.notify();
        });
        window.render_frame(cx);
        let label = window
            .find("usage-curve-ctx-ceiling")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(
            label.contains("620.0K / 620.0K"),
            "context ceiling must expand above 550K when step exceeds 550K, got: {label}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn r03_f06_hidden_pool_input_ignored_and_solo_note_shows_live_error(cx: &mut TestAppContext) {
    let saved_payloads = Arc::new(Mutex::new(Vec::<Value>::new()));
    let saved_clone = Arc::clone(&saved_payloads);
    let (handle, view, _, _) =
        open_headless_usage_panel_sized(cx, 1280.0, 900.0, move |action, payload| {
            if action == "SaveUsageAccount" {
                saved_clone.lock().unwrap().push(payload.clone());
            }
            Ok(json!({ "ok": true, "data": {} }))
        });

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |panel, cx| {
            let (dash, _) = sample_mock_dashboard();
            panel.usage.ledger = dash.ledger.clone().unwrap_or_default();
            panel.usage.dashboard = dash;
            panel.usage.loaded = true;
            panel.usage.sub_view = crate::model::UsageSubView::Accounts;
            panel.state.page = Page::Usage;
            panel.usage.loading = false;
            panel.usage.action_busy = false;
            cx.notify();
        });
        window.render_frame(cx);

        // 1. Non-family account modal ignores invalid hidden weekly pool USD input.
        window.click("btn-usage-add-account", cx);
        window.render_frame(cx);
        view.update(cx, |panel, cx| {
            panel
                .usage_inputs
                .account_id
                .update(cx, |inp, cx| inp.set_value("solo-clean", window, cx));
            panel
                .usage_inputs
                .account_label
                .update(cx, |inp, cx| inp.set_value("独享测试号", window, cx));
            panel.usage_inputs.account_family_pool = false;
            panel
                .usage_inputs
                .account_share_pct
                .update(cx, |inp, cx| inp.set_value("100.0", window, cx));
            panel
                .usage_inputs
                .account_weekly_pool_usd
                .update(cx, |inp, cx| inp.set_value("abc", window, cx));
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("usage-modal-account-error").is_none());
        window.click("btn-usage-account-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    {
        let payloads = saved_payloads.lock().unwrap();
        assert_eq!(payloads.len(), 1);
        assert_eq!(payloads[0]["account"]["id"], json!("solo-clean"));
        assert!(payloads[0]["account"]["manual_weekly_pool_usd"].is_null());
    }

    // 2. fingerprint_zero + unbounded displays live error for invalid note immediately.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("btn-usage-solo-window-ultra-family", cx);
        window.render_frame(cx);
        window.click("btn-usage-solo-start-fp-zero", cx);
        window.click("btn-usage-solo-end-unbounded", cx);
        view.update(cx, |panel, cx| {
            panel
                .usage_inputs
                .solo_window_note
                .update(cx, |inp, cx| inp.set_value("leak@example.com", window, cx));
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("usage-modal-solo-window-error").is_some());
    })
    .unwrap();
}

/// F03 regression: a single isolated point must survive both the plain and the min/max
/// downsampled paint path, at any source length, without being dropped for lack of a segment.
#[test]
fn r05_f03_isolated_single_point_is_drawn_as_dot() {
    use crate::usage_charts::{DecimatedPolylineOp, decimated_polyline_geometry};

    // Exact (non-downsampled) single point.
    let only = vec![(7usize, 42.0_f64, false)];
    assert_eq!(
        decimated_polyline_geometry(&only, 10),
        vec![DecimatedPolylineOp::Dot(7, 42.0)]
    );
    // A single-vertex run after a real gap stays an isolated dot.
    let after_gap = vec![(0usize, 1.0_f64, false), (5usize, 2.0_f64, true)];
    assert_eq!(
        decimated_polyline_geometry(&after_gap, 10),
        vec![
            DecimatedPolylineOp::Dot(0, 1.0),
            DecimatedPolylineOp::Dot(5, 2.0)
        ]
    );

    // Small series (n <= cols, no downsampling): a real None gap must still break the run so the
    // painter never bridges it, while a single point around it stays a dot.
    use crate::usage_charts::decimate_polyline_minmax_with_gaps;
    let small: Vec<Option<f64>> =
        vec![Some(1.0), Some(2.0), None, Some(3.0), None, None, Some(4.0)];
    let dec = decimate_polyline_minmax_with_gaps(&small, 64);
    assert_eq!(
        dec,
        vec![
            (0, 1.0, false),
            (1, 2.0, false),
            (3, 3.0, true),
            (6, 4.0, true),
        ]
    );
    assert_eq!(
        decimated_polyline_geometry(&dec, small.len()),
        vec![
            DecimatedPolylineOp::Move(0, 1.0),
            DecimatedPolylineOp::Line(1, 2.0),
            DecimatedPolylineOp::Dot(3, 3.0),
            DecimatedPolylineOp::Dot(6, 4.0),
        ]
    );
}

/// F03 regression: multiple single-point runs mixed with multi-point runs each get their own
/// geometry (dots for singletons, move/line runs for the rest) and never bridge a gap.
#[test]
fn r05_f03_mixed_single_and_multi_point_runs_do_not_bridge_gaps() {
    use crate::usage_charts::{DecimatedPolylineOp, decimated_polyline_geometry};

    // Run A: 2 points; Run B: 1 point; Run C: 3 points.
    let pts = vec![
        (0usize, 10.0_f64, false),
        (1usize, 20.0_f64, false),
        (4usize, 30.0_f64, true),
        (8usize, 40.0_f64, true),
        (9usize, 50.0_f64, false),
        (10usize, 60.0_f64, false),
    ];
    assert_eq!(
        decimated_polyline_geometry(&pts, 12),
        vec![
            DecimatedPolylineOp::Move(0, 10.0),
            DecimatedPolylineOp::Line(1, 20.0),
            DecimatedPolylineOp::Dot(4, 30.0),
            DecimatedPolylineOp::Move(8, 40.0),
            DecimatedPolylineOp::Line(9, 50.0),
            DecimatedPolylineOp::Line(10, 60.0),
        ]
    );
}

/// F03 regression: a min/max downsampled contiguous run emits non-contiguous source indices; the
/// geometry must still connect them (no `None` gap in the source means no break), and the
/// downsampled vertex count must remain bounded.
#[test]
fn r05_f03_minmax_sparse_indices_without_gaps_stay_connected() {
    use crate::usage_charts::{
        DecimatedPolylineOp, decimate_polyline_minmax_with_gaps, decimated_polyline_geometry,
    };

    // 901 contiguous samples downsampled to 40 columns -> sparse indices (e.g. 0,22,45,...).
    let values: Vec<Option<f64>> = (0..901)
        .map(|i| Some((i as f64).sin() * 50.0 + 60.0))
        .collect();
    let dec = decimate_polyline_minmax_with_gaps(&values, 40);
    assert!(
        dec.len() <= 80,
        "decimated count {} exceeds 2*cols",
        dec.len()
    );
    assert!(
        dec.iter().all(|&(_, _, gap)| !gap),
        "contiguous run must never be flagged as a gap"
    );
    assert!(
        dec.windows(2).all(|w| w[1].0.saturating_sub(w[0].0) >= 1),
        "indices must be strictly increasing"
    );
    let ops = decimated_polyline_geometry(&dec, values.len());
    assert!(matches!(ops.first(), Some(DecimatedPolylineOp::Move(_, _))));
    assert!(
        ops.iter()
            .all(|op| !matches!(op, DecimatedPolylineOp::Dot(_, _))),
        "a contiguous run is never split into single-vertex dots"
    );
    assert_eq!(
        ops.iter()
            .filter(|op| matches!(op, DecimatedPolylineOp::Line(_, _)))
            .count(),
        dec.len() - 1,
        "every downsampled vertex after the first is connected"
    );
}

/// F03 regression: the minimap's 720-column downsampling of a 721..1400 sample session (the old
/// `total_len <= 1400` heuristic range) must keep connections and isolated dots intact.
#[test]
fn r05_f03_minimap_721_to_1400_triggers_no_bogus_break() {
    use crate::usage_charts::{
        DecimatedPolylineOp, decimate_polyline_minmax_with_gaps, decimated_polyline_geometry,
    };

    for total in [721usize, 900, 1200, 1400] {
        let mut values: Vec<Option<f64>> = (0..total).map(|i| Some((i % 37) as f64)).collect();
        // Isolated single-sample run surrounded by real gaps (indices 199..=201 are missing, so
        // the 999.0 peak at 200 forms its own one-vertex run after downsampling).
        values[100] = None;
        values[101] = None;
        values[199] = None;
        values[200] = Some(999.0);
        values[201] = None;
        let dec = decimate_polyline_minmax_with_gaps(&values, 720);
        assert!(dec.len() <= 1440);
        let ops = decimated_polyline_geometry(&dec, total);
        assert!(
            ops.iter()
                .any(|op| matches!(op, DecimatedPolylineOp::Dot(_, _))),
            "isolated 999.0 sample at index 200 must render as a dot for total={total}"
        );
        assert!(
            ops.iter()
                .any(|op| matches!(op, DecimatedPolylineOp::Line(_, _))),
            "the surrounding contiguous run must still draw connected segments"
        );
    }
}

/// F03 regression: a real `None` gap coexisting with a downsampled contiguous run must break
/// exactly at the gap and continue connecting the sparse (non-gap) indices.
#[test]
fn r05_f03_real_gap_coexists_with_sparse_contiguous_run() {
    use crate::usage_charts::{
        DecimatedPolylineOp, decimate_polyline_minmax_with_gaps, decimated_polyline_geometry,
    };

    // 1000 samples: contiguous 0..=499, a 60-sample None gap, contiguous 560..=999.
    let mut values: Vec<Option<f64>> = (0..1000)
        .map(|i| {
            if !(500..560).contains(&i) {
                Some(i as f64)
            } else {
                None
            }
        })
        .collect();
    values[10] = None;
    let dec = decimate_polyline_minmax_with_gaps(&values, 20);
    let ops = decimated_polyline_geometry(&dec, values.len());
    // Two real breaks exist (the None at index 10 and the 60-sample gap at 500..560), so the
    // geometry must produce 3 sub-paths: [0..=9], [11..=499], [560..=999]. Each side stays
    // connected across the sparse min/max indices.
    let moves = ops
        .iter()
        .filter(|op| matches!(op, DecimatedPolylineOp::Move(_, _)))
        .count();
    let lines = ops
        .iter()
        .filter(|op| matches!(op, DecimatedPolylineOp::Line(_, _)))
        .count();
    assert_eq!(
        moves, 3,
        "both real breaks (index 10 None and the 60-sample gap) must split into 3 sub-paths"
    );
    assert!(lines >= 2, "both sides must draw connected segments");
}

/// F04 regression: the solo-window save/edit confirmation must format timestamps with the same
/// local-timezone offset that the display (`format_solo_window_range`) uses, over negative and
/// non-hour offsets and all bounded/unbounded/`fingerprint_zero` states.
#[test]
fn r05_f04_solo_window_confirm_uses_local_offset_like_display() {
    use crate::usage_settings::{
        format_datetime_compact_with_offset, format_datetime_full_with_offset,
        format_solo_window_confirm_range_with_offset,
    };

    let start_ms = ag_settings::parse_flexible_datetime_ms("2026-12-22T02:30:00Z", 0)
        .expect("valid UTC start");
    let end_ms =
        ag_settings::parse_flexible_datetime_ms("2026-12-22T05:00:00Z", 0).expect("valid UTC end");

    for offset_min in [-300, -210, 0, 330, 480, 540, -660] {
        // Bounded exact window.
        let confirm = format_solo_window_confirm_range_with_offset(
            "exact",
            Some(start_ms),
            Some(end_ms),
            offset_min,
        );
        let display_start = format_datetime_full_with_offset(start_ms, offset_min);
        let display_end = format_datetime_compact_with_offset(end_ms, offset_min);
        assert!(
            confirm.contains(&display_end),
            "confirm `{confirm}` must contain the display end `{display_end}` at offset {offset_min}"
        );
        assert!(
            confirm.contains(&format_datetime_compact_with_offset(start_ms, offset_min)),
            "confirm `{confirm}` must use the same offset for the start at offset {offset_min}"
        );
        assert!(
            !display_start.is_empty(),
            "sanity: display start formatting is non-empty"
        );

        // Unbounded open window.
        let open =
            format_solo_window_confirm_range_with_offset("exact", Some(start_ms), None, offset_min);
        assert!(open.contains("持续独享中"));
        assert!(open.contains(&format_datetime_compact_with_offset(start_ms, offset_min)));

        // fingerprint_zero + unbounded.
        let fp_open = format_solo_window_confirm_range_with_offset(
            "fingerprint_zero",
            None,
            None,
            offset_min,
        );
        assert_eq!(fp_open, "指纹零点 – 持续独享中");

        // fingerprint_zero with a bounded end.
        let fp_end = format_solo_window_confirm_range_with_offset(
            "fingerprint_zero",
            None,
            Some(end_ms),
            offset_min,
        );
        assert!(fp_end.starts_with("指纹零点 – "));
        assert!(fp_end.contains(&format_datetime_compact_with_offset(end_ms, offset_min)));
    }
}

/// F03 follow-up (same-bucket correctness): when one bucket holds several real runs separated by
/// `None`, each run must keep its own min/max in source order instead of the bucket-wide min/max
/// with a hard-coded `gap = false` on its second vertex. Counterexample from review:
/// `[Some(1.0), None, Some(3.0), None, Some(2.0)]` with `max_columns = 1`.
#[test]
fn r05_f03_same_bucket_multiple_runs_keep_own_minmax() {
    use crate::usage_charts::{
        DecimatedPolylineOp, decimate_polyline_minmax_with_gaps, decimated_polyline_geometry,
    };

    let values: Vec<Option<f64>> = vec![Some(1.0), None, Some(3.0), None, Some(2.0)];
    let dec = decimate_polyline_minmax_with_gaps(&values, 1);
    assert_eq!(
        dec,
        vec![(0, 1.0, false), (2, 3.0, true), (4, 2.0, true)],
        "three single-point runs must stay separate, each with its own min/max"
    );
    assert_eq!(
        decimated_polyline_geometry(&dec, values.len()),
        vec![
            DecimatedPolylineOp::Dot(0, 1.0),
            DecimatedPolylineOp::Dot(2, 3.0),
            DecimatedPolylineOp::Dot(4, 2.0),
        ],
        "no line may connect across a real None gap"
    );

    // A two-sample run inside the same single bucket keeps both of its points connected.
    let values2: Vec<Option<f64>> = vec![Some(1.0), None, Some(2.0), Some(5.0)];
    let dec2 = decimate_polyline_minmax_with_gaps(&values2, 1);
    assert_eq!(dec2, vec![(0, 1.0, false), (2, 2.0, true), (3, 5.0, false)]);
    assert_eq!(
        decimated_polyline_geometry(&dec2, values2.len()),
        vec![
            DecimatedPolylineOp::Dot(0, 1.0),
            DecimatedPolylineOp::Move(2, 2.0),
            DecimatedPolylineOp::Line(3, 5.0),
        ]
    );
}

/// F03 follow-up: a multi-point run sharing one bucket with a real gap emits min/max for each
/// side of the gap (both sides at most 2 vertices), and a flat multi-sample run is still drawn
/// as its two boundary vertices rather than collapsed to a single "source single point".
#[test]
fn r05_f03_same_bucket_multi_point_runs_with_gap_keep_bounds() {
    use crate::usage_charts::{
        DecimatedPolylineOp, decimate_polyline_minmax_with_gaps, decimated_polyline_geometry,
    };

    // One bucket (max_columns = 1) holding two multi-point runs: [5,5,6] and [5,5].
    let values: Vec<Option<f64>> =
        vec![Some(5.0), Some(5.0), Some(6.0), None, Some(5.0), Some(5.0)];
    let dec = decimate_polyline_minmax_with_gaps(&values, 1);
    assert_eq!(
        dec,
        vec![
            (0, 5.0, false),
            (2, 6.0, false),
            (4, 5.0, true),
            (5, 5.0, false),
        ],
        "both multi-point runs keep their own min/max on their own side of the gap"
    );
    assert_eq!(
        decimated_polyline_geometry(&dec, values.len()),
        vec![
            DecimatedPolylineOp::Move(0, 5.0),
            DecimatedPolylineOp::Line(2, 6.0),
            DecimatedPolylineOp::Move(4, 5.0),
            DecimatedPolylineOp::Line(5, 5.0),
        ]
    );

    // A flat 4-sample run (all equal) is a multi-sample run, not a source single point: it must
    // still emit two vertices (index 0 and index 3) and be drawn as a Move/Line pair, not a Dot.
    let flat: Vec<Option<f64>> = vec![Some(5.0), Some(5.0), Some(5.0), Some(5.0)];
    let flat_dec = decimate_polyline_minmax_with_gaps(&flat, 1);
    assert_eq!(flat_dec, vec![(0, 5.0, false), (3, 5.0, false)]);
    assert_eq!(
        decimated_polyline_geometry(&flat_dec, flat.len()),
        vec![
            DecimatedPolylineOp::Move(0, 5.0),
            DecimatedPolylineOp::Line(3, 5.0),
        ],
        "flat multi-sample run must not collapse into a single-point Dot"
    );
}
