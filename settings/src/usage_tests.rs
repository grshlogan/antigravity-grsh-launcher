use super::*;
use crate::{
    Settings, UsageAccount, UsagePriceOverride,
    control::{ACTIONS, dispatch, execute_action},
    usage_ledger::{
        AccountStatsCache, SnapshotBaseline, TestAppStateDirGuard, UnclaimedFingerprint,
        UsageAccountSummary, UsageAutoProbeStatus, UsageCalibrationEstimate, UsageLedgerFile,
        UsageQuotaSnapshot, UsageSoloWindow, acquire_usage_ledger_lock,
        append_cli_quota_snapshot_with_folding, build_usage_ledger, classify_quota_bucket,
        compute_canonical_fingerprint, compute_family_share, compute_family_share_for_window,
        detect_fingerprint_in_dir, is_refill_jump, load_auto_probe_status, load_ledger_file,
        normalize_reset_time_iso, save_ledger_file,
    },
};
use std::{fs, os::windows::process::CommandExt, path::PathBuf, process::Command, sync::OnceLock};

struct StubBinary {
    _dir: tempfile::TempDir,
    exe: PathBuf,
}

/// Compiles a tiny zero-dependency Rust executable once for isolated Node CLI, Mihomo core,
/// and `agy.exe` subprocess testing without touching any host files or network.
fn stub_binary() -> &'static Path {
    static BIN: OnceLock<StubBinary> = OnceLock::new();
    &BIN.get_or_init(|| {
        let dir = tempfile::Builder::new()
            .prefix("ag-usage-stub-")
            .tempdir()
            .unwrap();
        let src = dir.path().join("stub.rs");
        let exe = dir.path().join("stub.exe");
        let code = r##"
use std::{
    env, fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn arg_val(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn main() {
    let args: Vec<String> = env::args().collect();

    // Mode 1: mock Mihomo core listener (`--mock-core <port> <ready> <stop>`)
    if args.get(1).map(String::as_str) == Some("--mock-core") {
        let port: u16 = args[2].parse().unwrap();
        let ready = Path::new(&args[3]);
        let stop = Path::new(&args[4]);
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        listener.set_nonblocking(true).unwrap();
        fs::write(ready, b"ready").unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !stop.exists() && Instant::now() < deadline {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut buf = [0u8; 16];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(&[5u8, 0u8]);
            } else {
                thread::sleep(Duration::from_millis(5));
            }
        }
        return;
    }

    // Mode 2: mock `agy [--no-server] usage --json`
    let (agy_no_server, agy_usage_idx) = if args.get(1).map(String::as_str) == Some("--no-server") {
        (true, 2usize)
    } else {
        (false, 1usize)
    };
    if args.get(agy_usage_idx).map(String::as_str) == Some("usage")
        && args.get(agy_usage_idx + 1).map(String::as_str) == Some("--json")
    {
        if Path::new(".test-agy-capture-enabled").exists() {
            let cap = format!(
                "{{\"no_server\":{},\"disable_auto_update\":{:?},\"ci\":{:?},\"force_file\":{:?},\"userprofile\":{:?},\"home\":{:?},\"appdata\":{:?},\"localappdata\":{:?},\"host_dir\":{:?},\"cargo_home\":{:?},\"rustup_home\":{:?}}}",
                agy_no_server,
                env::var("AGY_CLI_DISABLE_AUTO_UPDATE").unwrap_or_default(),
                env::var("CI").unwrap_or_default(),
                env::var("AGY_CLI_FORCE_FILE_TOKEN_STORAGE").unwrap_or_default(),
                env::var("USERPROFILE").unwrap_or_default(),
                env::var("HOME").unwrap_or_default(),
                env::var("APPDATA").unwrap_or_default(),
                env::var("LOCALAPPDATA").unwrap_or_default(),
                env::var("AGY_DESKTOP_HOST_DIR").unwrap_or_default(),
                env::var("CARGO_HOME").unwrap_or_default(),
                env::var("RUSTUP_HOME").unwrap_or_default(),
            );
            let _ = fs::write(".test-agy-capture.json", cap);
        }
        let mode = fs::read_to_string(".test-agy-mode")
            .unwrap_or_default()
            .trim()
            .to_owned();
        let payload = r#"{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":0.825,"reset_time":"2026-12-20T18:00:00Z"},{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.91,"reset_time":"1970-01-01T00:00:00Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-5h","window":"5h","remaining_fraction":0.64,"reset_time":"2026-12-20T17:30:00Z"},{"id":"3p-weekly","window":"weekly","remaining_fraction":0.75,"reset_time":"2026-12-26T00:00:00Z"}]}]}}}"#;
        match mode.as_str() {
            "direct-bypass" => {
                println!("{payload}");
                std::process::exit(0);
            }
            "silent-fail" => {
                eprintln!("offline without touching proxy");
                std::process::exit(1);
            }
            "not-signed-in" => {
                eprintln!("You are not logged into Antigravity. Please run 'agy.exe login'.");
                std::process::exit(1);
            }
            "compliant-proxy" => {
                let proxy = env::var("ALL_PROXY")
                    .or_else(|_| env::var("HTTPS_PROXY"))
                    .unwrap_or_default();
                let Some(addr) = proxy.strip_prefix("socks5://") else {
                    std::process::exit(2);
                };
                let Ok(mut stream) = TcpStream::connect(addr) else {
                    std::process::exit(3);
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                if stream.write_all(&[5u8, 1u8, 0u8]).is_err() {
                    std::process::exit(4);
                }
                let mut reply = [0u8; 2];
                if stream.read_exact(&mut reply).is_err() || reply != [5u8, 0u8] {
                    std::process::exit(5);
                }
                println!("{payload}");
                std::process::exit(0);
            }
            _ => std::process::exit(9),
        }
    }

    // Mode 3: mock `runtime/bin/node.exe --no-warnings script/usage/cli.mjs <subcommand> ...`
    if args.get(1).map(String::as_str) == Some("--no-warnings") {
        let sub = args.get(3).map(String::as_str).unwrap_or("");
        let cfg_path = arg_val(&args, "--config-json").unwrap_or_default();
        let cfg_text = fs::read_to_string(&cfg_path).unwrap_or_default();
        if cfg_text.contains("SecretHotspotPass!") {
            println!(r#"{{"ok":false,"error":{{"code":"SECRET_LEAK","message":"passphrase leaked"}}}}"#);
            std::process::exit(1);
        }
        if !cfg_text.contains("\"quota_auto_cli\"") {
            println!(r#"{{"ok":false,"error":{{"code":"MISSING_QUOTA_AUTO_CLI","message":"missing quota_auto_cli"}}}}"#);
            std::process::exit(1);
        }
        if fs::read_to_string(".test-node-fail").is_ok() {
            println!(r#"{{"ok":false,"error":{{"code":"MOCK_CLI_ERR","message":"simulated failure"}}}}"#);
            std::process::exit(1);
        }
        match sub {
            "dashboard" => {
                println!(
                    r#"{{"ok":true,"data":{{"schema_version":1,"generated_at_ms":1700000000000,"index_stale":false,"speed_mode":"e2e","sessions":[{{"session_id":"s-1","account_id":"pro-solo","total_tokens":50000,"cost_usd_est":1.25}},{{"session_id":"s-2","account_id":"unattributed","total_tokens":20000,"cost_usd_est":0.40}}]}}}}"#
                );
            }
            "session" => {
                let sid = arg_val(&args, "--session-id").unwrap_or_default();
                println!(r#"{{"ok":true,"data":{{"session_id":"{sid}","turns":[]}}}}"#);
            }
            "overlay" => {
                if let Ok(fresh_sidecar) = fs::read_to_string(".test-overlay-refresh") {
                    if let Some(state_dir) = arg_val(&args, "--state-dir") {
                        let _ = fs::create_dir_all(&state_dir);
                        let _ = fs::write(
                            Path::new(&state_dir).join("account-stats.json"),
                            fresh_sidecar.as_bytes(),
                        );
                    }
                    println!(
                        r#"{{"ok":true,"data":{{"schema_version":1,"enabled":true,"capsule":{{"ctx_pct":42.5}}}}}}"#
                    );
                } else if let Ok(popover_payload) =
                    fs::read_to_string(".test-overlay-popover-ledger")
                {
                    println!("{}", popover_payload.trim());
                } else {
                    println!(
                        r#"{{"ok":true,"data":{{"schema_version":1,"enabled":true,"capsule":{{"ctx_pct":42.5}}}}}}"#
                    );
                }
            }
            "rebuild" => {
                if fs::read_to_string(".test-rebuild-minimal").is_ok() {
                    println!(r#"{{"ok":true,"data":{{"indexed_sessions":3,"preserved_archived":1,"duration_ms":9}}}}"#);
                } else {
                    println!(
                        r#"{{"ok":true,"data":{{"indexed_sessions":2,"preserved_archived":4,"duration_ms":12,"unattributed_sessions":1,"unattributed_tokens":20000,"account_totals":{{"pro-solo":{{"attributed_tokens_total":50000,"attributed_cost_usd_est":1.25}}}}}}}}"#
                    );
                }
            }
            "export" => {
                let fmt = arg_val(&args, "--format").unwrap_or_default();
                let out = arg_val(&args, "--out").unwrap_or_default();
                fs::write(&out, format!("exported:{fmt}")).unwrap();
                let escaped = out.replace('\\', "\\\\");
                println!(r#"{{"ok":true,"data":{{"path":"{escaped}","rows":2,"format":"{fmt}"}}}}"#);
            }
            "assign-steps" => {
                let sid = arg_val(&args, "--session-id").unwrap_or_default();
                let acc = arg_val(&args, "--account-id").unwrap_or_else(|| "unattributed".into());
                let start = arg_val(&args, "--start-step").unwrap_or_else(|| "0".into());
                let end = arg_val(&args, "--end-step").unwrap_or_else(|| "10".into());
                let q_path = arg_val(&args, "--query-json").unwrap_or_default();
                let q_text = fs::read_to_string(&q_path).unwrap_or_default();
                let updated_ids = if arg_val(&args, "--start-step").is_none()
                    && !q_text.contains("\"cascade_subagents\":false")
                {
                    format!(r#"["{sid}","{sid}-child"]"#)
                } else {
                    format!(r#"["{sid}"]"#)
                };
                println!(
                    r#"{{"ok":true,"data":{{"updated_steps":3,"start_step_idx":{start},"end_step_idx":{end},"updated_session_ids":{updated_ids},"account_totals":{{"{acc}":{{"attributed_tokens_total":65000,"attributed_cost_usd_est":1.65}}}},"unattributed_sessions":0,"unattributed_tokens":0}}}}"#
                );
            }
            "batch-assign" => {
                let q_path = arg_val(&args, "--query-json").unwrap_or_default();
                let q_text = fs::read_to_string(&q_path).unwrap_or_default();
                let acc = if q_text.contains("\"pro-solo\"") {
                    "pro-solo"
                } else {
                    "unattributed"
                };
                println!(
                    r#"{{"ok":true,"data":{{"updated_sessions":2,"updated_steps":7,"account_totals":{{"{acc}":{{"attributed_tokens_total":90000,"attributed_cost_usd_est":2.10}}}},"unattributed_sessions":0,"unattributed_tokens":0}}}}"#
                );
            }
            "claim-fingerprint" => {
                let acc = arg_val(&args, "--account-id").unwrap_or_else(|| "unattributed".into());
                println!(
                    r#"{{"ok":true,"data":{{"claimed_steps":4,"account_totals":{{"{acc}":{{"attributed_tokens_total":42000,"attributed_cost_usd_est":0.95}}}},"unattributed_sessions":0,"unattributed_tokens":0,"unclaimed_fingerprints":[]}}}}"#
                );
            }
            "save-annotation" => {
                let sid = arg_val(&args, "--session-id").unwrap_or_default();
                let q_path = arg_val(&args, "--query-json").unwrap_or_default();
                let q_text = fs::read_to_string(&q_path).unwrap_or_default();
                if q_text.contains(":null") {
                    println!(
                        r#"{{"ok":false,"error":{{"code":"NULL_FIELD_SERIALIZED","message":"omitted optional field serialized as null"}}}}"#
                    );
                    std::process::exit(1);
                }
                let pinned = q_text.contains("\"pinned\":true");
                let excluded = q_text.contains("\"exclude_from_totals\":true");
                let cascaded = q_text.contains("\"cascade_subagents\":true");
                println!(
                    r#"{{"ok":true,"data":{{"session_id":"{sid}","cascaded":{cascaded},"annotation":{{"tags":["v11"],"note":"ok","pinned":{pinned},"exclude_from_totals":{excluded},"updated_at_ms":1760000000000}}}}}}"#
                );
            }
            "restore-attribution" => {
                let sid = arg_val(&args, "--session-id").unwrap_or_default();
                let cascade = arg_val(&args, "--cascade-subagents").unwrap_or_else(|| "true".into());
                let updated_ids = if cascade != "false" {
                    format!(r#"["{sid}","{sid}-child"]"#)
                } else {
                    format!(r#"["{sid}"]"#)
                };
                println!(
                    r#"{{"ok":true,"data":{{"updated_steps":2,"updated_session_ids":{updated_ids},"account_totals":{{"pro-solo":{{"attributed_tokens_total":30000,"attributed_cost_usd_est":0.75}}}},"unattributed_sessions":1,"unattributed_tokens":10000}}}}"#
                );
            }
            "reset-ledger" => {
                println!(
                    r#"{{"ok":true,"data":{{"reset_at_ms":1760000000000,"cleared_sessions":2,"cleared_steps":5,"indexed_sessions":1,"account_totals":{{}},"unattributed_sessions":1,"unattributed_tokens":10000}}}}"#
                );
            }
            _ => {
                println!(r#"{{"ok":false,"error":{{"code":"UNKNOWN_SUB","message":"unknown"}}}}"#);
                std::process::exit(1);
            }
        }
        return;
    }

    std::process::exit(1);
}
"##;
        fs::write(&src, code).unwrap();
        let output = Command::new("rustc")
            .args(["--edition=2024", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .creation_flags(0x0800_0000)
            .output()
            .expect("compile usage stub binary");
        assert!(
            output.status.success(),
            "stub compile failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        StubBinary { _dir: dir, exe }
    })
    .exe
}

struct MockCoreGuard {
    child: win32::ChildProcess,
    stop_file: PathBuf,
}
impl Drop for MockCoreGuard {
    fn drop(&mut self) {
        let _ = fs::write(&self.stop_file, b"stop");
        let _ = self.child.terminate(Duration::from_secs(3));
    }
}

fn find_test_node_exe(workspace_root: &Path) -> PathBuf {
    if let Some(explicit) = std::env::var_os("AG_TEST_NODE_EXE").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return p;
        }
    }
    for rel in ["runtime/bin/node.exe", "bin/node.exe"] {
        let p = workspace_root.join(rel);
        if p.is_file() {
            return p;
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join("node.exe");
            if p.is_file() {
                return p;
            }
        }
    }
    panic!(
        "missing node.exe for real-Node E2E test (set AG_TEST_NODE_EXE or add node.exe to PATH)"
    );
}

fn setup_root() -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    crate::initialize(dir.path()).unwrap();
    let c = Context::new(dir.path()).unwrap();
    (dir, c)
}

fn ag_settings_test_read_stats(root: &Path, account_id: &str) -> SnapshotBaseline {
    let state_dir = root.join("data/usage");
    load_account_stats_sidecar(root, &state_dir)
        .ok()
        .flatten()
        .and_then(|s| s.account_totals.get(account_id).cloned())
        .map(|a| SnapshotBaseline::from_account_stats(&a))
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn seed_cli_snapshot(
    root: &Path,
    account_id: &str,
    bucket: &str,
    window: &str,
    remaining_pct: f64,
    reset_time_iso: Option<&str>,
    recorded_at_ms: u64,
    baseline: SnapshotBaseline,
) -> String {
    let ledger_path = root.join("data/usage/usage-ledger.json");
    let mut ledger = load_ledger_file(root, &ledger_path).unwrap();
    let id = format!(
        "q-seed-{recorded_at_ms}-{}-{}",
        ledger.quota_snapshots.len() + 1,
        bucket
    );
    ledger.snapshot_baselines.insert(id.clone(), baseline);
    ledger.quota_snapshots.push(UsageQuotaSnapshot {
        id: id.clone(),
        account_id: account_id.to_owned(),
        bucket: bucket.to_owned(),
        window: window.to_owned(),
        remaining_pct,
        reset_time_iso: reset_time_iso.map(str::to_owned),
        recorded_at_ms,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    save_ledger_file(root, &ledger_path, &mut ledger).unwrap();
    id
}

#[test]
fn actions_count_is_65_and_readonly_actions_skip_control_lock() {
    assert_eq!(ACTIONS.len(), 67);
    assert_eq!(ACTIONS[33], "SetHotspotMode");
    assert_eq!(ACTIONS[34], "ResetHotspot");
    assert_eq!(ACTIONS[35], "GetUsageDashboard");
    assert!(!ACTIONS.contains(&"RecordUsageQuotaSnapshot"));
    assert_eq!(ACTIONS[46], "ProbeUsageQuotaCli");
    assert_eq!(ACTIONS[47], "BindUsageCurrentAccount");
    assert_eq!(ACTIONS[48], "AssignUsageStepsAccount");
    assert_eq!(ACTIONS[49], "BatchAssignUsageAccount");
    assert_eq!(ACTIONS[50], "SaveUsageSessionAnnotation");
    assert_eq!(ACTIONS[51], "RestoreUsageSessionAttribution");
    assert_eq!(ACTIONS[52], "ResetUsageLedger");
    assert_eq!(ACTIONS[53], "SetUsageQuotaSoloClaimed");
    assert_eq!(ACTIONS[54], "SetUsageSoloWindow");
    assert_eq!(ACTIONS[55], "RunAutoUsageQuotaProbe");
    assert_eq!(ACTIONS[56], "GetUpdateState");
    assert_eq!(ACTIONS[57], "CheckAppUpdate");
    assert_eq!(ACTIONS[58], "DismissUpdateVersion");
    assert_eq!(ACTIONS[59], "GetRuntimeComponents");
    assert_eq!(ACTIONS[60], "InstallRuntimeComponent");
    assert_eq!(ACTIONS[61], "ImportRuntimeComponent");
    assert_eq!(ACTIONS[62], "VerifyRuntimeComponents");
    assert_eq!(ACTIONS[63], "GetCliIntegration");
    assert_eq!(ACTIONS[64], "DeleteUsageQuotaSnapshot");
    assert_eq!(ACTIONS[65], "SaveUiPreferences");
    assert_eq!(ACTIONS[66], "InitializeWorkspace");

    let (dir, _) = setup_root();
    // Removed manual entry must return ACTION_UNKNOWN even when unlocked.
    let removed = execute_action(
        dir.path(),
        "RecordUsageQuotaSnapshot",
        json!({
            "account_id": "pro-1",
            "bucket": "gemini",
            "window": "5h",
            "remaining_pct": 80.0
        }),
    );
    assert!(!removed.ok);
    assert_eq!(removed.error.unwrap().code, "ACTION_UNKNOWN");

    let _lock = crate::control_lock(dir.path(), 500).unwrap();
    // GetUsageLedger is readonly and must succeed even while control.lock is held.
    let resp = execute_action(dir.path(), "GetUsageLedger", json!({}));
    assert!(resp.ok, "{:?}", resp.error);
    assert_eq!(resp.data.unwrap()["usd_cny_rate"], 7.2);

    // B03 readonly actions must also skip control.lock.
    for (action, body) in [
        ("GetUpdateState", json!({})),
        ("GetRuntimeComponents", json!({})),
        ("VerifyRuntimeComponents", json!({})),
    ] {
        let r = execute_action(dir.path(), action, body);
        assert!(r.ok, "{action}: {:?}", r.error);
    }
    // B03 mutating actions must fail with CONTROL_BUSY while control.lock is held.
    for (action, body) in [
        ("DismissUpdateVersion", json!({"version": "v0.8.0"})),
        ("InstallRuntimeComponent", json!({"id": "node"})),
        (
            "ImportRuntimeComponent",
            json!({"id": "node", "source_path": "C:/nonexistent/node.exe"}),
        ),
    ] {
        let r = execute_action(dir.path(), action, body);
        assert!(!r.ok, "{action} should fail with CONTROL_BUSY");
        assert_eq!(r.error.unwrap().code, "CONTROL_BUSY", "{action}");
    }

    // Mutating usage actions (including v1.1, v1.4, and v1.6 actions) must serialize on control.lock and fail with CONTROL_BUSY.
    for (action, body) in [
        ("SetUsageActiveAccount", json!({"account_id": ""})),
        ("BindUsageCurrentAccount", json!({"account_id": "pro-1"})),
        (
            "AssignUsageStepsAccount",
            json!({"session_id": "s-1", "start_step_idx": 0, "end_step_idx": 1, "account_id": ""}),
        ),
        (
            "BatchAssignUsageAccount",
            json!({"account_id": "", "workspace": "demo"}),
        ),
        (
            "SaveUsageSessionAnnotation",
            json!({"session_id": "s-1", "pinned": true}),
        ),
        (
            "RestoreUsageSessionAttribution",
            json!({"session_id": "s-1"}),
        ),
        ("ResetUsageLedger", json!({"confirm": "RESET_USAGE_LEDGER"})),
        ("DeleteUsageQuotaSnapshot", json!({"id": "snap-1"})),
        (
            "SetUsageQuotaSoloClaimed",
            json!({"snapshot_id": "q-1", "solo_claimed": true}),
        ),
        ("SetUsageSoloWindow", json!({"op": "remove", "id": "sw-1"})),
        ("RunAutoUsageQuotaProbe", json!({})),
    ] {
        let busy = execute_action(dir.path(), action, body);
        assert!(!busy.ok, "{action} must block on control.lock");
        assert_eq!(busy.error.unwrap().code, "CONTROL_BUSY", "for {action}");
    }
}

#[test]
fn usage_config_validation_and_credential_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Reject credential fields in UsageAccount via deny_unknown_fields (TOML and JSON)
    for forbidden in ["email", "token", "password", "credential"] {
        let toml_text = format!(
            "[usage]\n[[usage.accounts]]\nid = 'acc1'\nlabel = 'Solo'\ntier = 'pro'\n{forbidden} = 'secret'\n"
        );
        assert_eq!(
            crate::parse(&toml_text).unwrap_err().code,
            "CONFIG_PARSE",
            "TOML must reject {forbidden}"
        );
    }

    // Valid external read-only host dirs are allowed, while data_dir must be owned
    let mut s = Settings::default();
    s.usage.conversations_dir = r"C:\Users\Demo\.gemini\antigravity\conversations".into();
    s.usage.brain_dir = r"C:\Users\Demo\.gemini\antigravity\brain".into();
    s.validate(root).unwrap();

    s.usage.data_dir = "../outside-usage".into();
    assert_eq!(s.validate(root).unwrap_err().code, "PATH_OWNERSHIP");
    s.usage.data_dir = "sources/usage".into();
    assert_eq!(s.validate(root).unwrap_err().code, "PATH_OWNERSHIP");

    // Overlay slots whitelist & duplicate check
    s = Settings::default();
    s.usage.overlay_slots = vec!["ctx_pct".into(), "ctx_pct".into()];
    assert_eq!(s.validate(root).unwrap_err().field, "usage.overlay_slots");
    s.usage.overlay_slots = vec!["unknown_slot".into()];
    assert_eq!(s.validate(root).unwrap_err().field, "usage.overlay_slots");

    // Speed mode & ranges
    s = Settings::default();
    s.usage.overlay_speed_mode = "burst".into();
    assert_eq!(
        s.validate(root).unwrap_err().field,
        "usage.overlay_speed_mode"
    );

    s = Settings::default();
    s.usage.refresh_interval_ms = 500;
    assert_eq!(
        s.validate(root).unwrap_err().field,
        "usage.refresh_interval_ms"
    );

    s = Settings::default();
    s.usage.compact_warn_pct = 0;
    assert_eq!(
        s.validate(root).unwrap_err().field,
        "usage.compact_warn_pct"
    );

    s = Settings::default();
    s.usage.ttl_warn_sec = 10;
    assert_eq!(s.validate(root).unwrap_err().field, "usage.ttl_warn_sec");

    for bad_rate in [0.0, -1.0, 50.1, f64::NAN, f64::INFINITY] {
        s = Settings::default();
        s.usage.usd_cny_rate = bad_rate;
        assert_eq!(s.validate(root).unwrap_err().field, "usage.usd_cny_rate");
    }

    // Account validation: reserved "unattributed", duplicate case-insensitive, invalid tier/budget
    s = Settings::default();
    s.usage.accounts.push(UsageAccount {
        id: "unattributed".into(),
        label: "Bad".into(),
        tier: "pro".into(),
        is_family_pool: false,
        share_budget_pct: 100.0,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: None,
    });
    assert_eq!(s.validate(root).unwrap_err().field, "usage.accounts");

    s = Settings::default();
    s.usage.accounts = vec![
        UsageAccount {
            id: "pro-a".into(),
            label: "Pro A".into(),
            tier: "pro".into(),
            is_family_pool: false,
            share_budget_pct: 100.0,
            auto_match_fingerprint: String::new(),
            manual_weekly_pool_usd: None,
        },
        UsageAccount {
            id: "PRO-A".into(),
            label: "Dup".into(),
            tier: "pro".into(),
            is_family_pool: false,
            share_budget_pct: 100.0,
            auto_match_fingerprint: String::new(),
            manual_weekly_pool_usd: None,
        },
    ];
    assert_eq!(s.validate(root).unwrap_err().field, "usage.accounts");

    s = Settings::default();
    s.usage.active_account_id = "missing".into();
    assert_eq!(
        s.validate(root).unwrap_err().field,
        "usage.active_account_id"
    );

    s = Settings::default();
    s.usage.pricing_overrides.push(UsagePriceOverride {
        model_pattern: "claude-*".into(),
        input_per_m: -1.0,
        cache_write_per_m: 0.0,
        cache_read_per_m: 0.0,
        output_per_m: 0.0,
    });
    assert_eq!(
        s.validate(root).unwrap_err().field,
        "usage.pricing_overrides"
    );

    // JSON payload denies unknown credential fields on SaveUsageAccount
    let (_d2, mut c) = setup_root();
    let err = dispatch(
        &mut c,
        "SaveUsageAccount",
        json!({
            "account": {
                "id": "pro-1",
                "label": "Pro",
                "tier": "pro",
                "is_family_pool": false,
                "share_budget_pct": 100.0,
                "email": "user@example.com"
            }
        }),
    )
    .unwrap_err();
    assert_eq!(err.code, "INPUT_JSON");
}

#[test]
fn usage_account_and_pricing_edits_preserve_comments_gui_and_sync_redacted_langpack_runtime() {
    let (dir, _) = setup_root();
    let root = dir.path();

    // Isolate app_state_dir so host %APPDATA%\Antigravity never interferes with manual_active attribution.
    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);
    let config_path = root.join("config.toml");
    let original = fs::read_to_string(&config_path).unwrap();
    fs::write(
        &config_path,
        format!("# top comment kept\n{original}\n# gui comment\n[gui]\ntheme = 'dark'\n"),
    )
    .unwrap();

    // Put a hotspot passphrase in config.toml and create an existing langpack-runtime.json
    let r = execute_action(
        root,
        "UpdateSettings",
        json!({"key": "hotspot.passphrase", "value": "SecretHotspotPass!"}),
    );
    assert!(r.ok, "{:?}", r.error);
    let runtime_json = root.join("data/state/langpack-runtime.json");
    fs::create_dir_all(runtime_json.parent().unwrap()).unwrap();
    fs::write(&runtime_json, r#"{"settings":{}}"#).unwrap();

    // Save two accounts + set active + save pricing
    let r1 = execute_action(
        root,
        "SaveUsageAccount",
        json!({
            "account": {
                "id": "ultra-fam",
                "label": "Ultra 三人家庭组",
                "tier": "ultra",
                "is_family_pool": true,
                "share_budget_pct": 33.3
            }
        }),
    );
    assert!(r1.ok, "{:?}", r1.error);
    assert_eq!(r1.data.unwrap()["accounts"].as_array().unwrap().len(), 1);

    let r2 = execute_action(
        root,
        "SetUsageActiveAccount",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(r2.ok, "{:?}", r2.error);
    assert_eq!(r2.data.unwrap()["active_account_id"], "ultra-fam");

    let r3 = execute_action(
        root,
        "SaveUsagePricing",
        json!({
            "usd_cny_rate": 7.35,
            "overrides": [{
                "model_pattern": "gemini-2.5-pro",
                "input_per_m": 1.25,
                "cache_write_per_m": 0.31,
                "cache_read_per_m": 0.125,
                "output_per_m": 10.0
            }]
        }),
    );
    assert!(r3.ok, "{:?}", r3.error);
    let ledger = r3.data.unwrap();
    assert_eq!(ledger["usd_cny_rate"], 7.35);
    assert_eq!(
        ledger["pricing_overrides"][0]["model_pattern"],
        "gemini-2.5-pro"
    );

    // Toggle overlay via UpdateSettings -> syncs langpack-runtime.json without leaking passphrase!
    let r4 = execute_action(
        root,
        "UpdateSettings",
        json!({"key": "usage.overlay_enabled", "value": false}),
    );
    assert!(r4.ok, "{:?}", r4.error);

    let saved_toml = fs::read_to_string(&config_path).unwrap();
    assert!(saved_toml.contains("# top comment kept"));
    assert!(saved_toml.contains("# gui comment"));
    assert!(saved_toml.contains("theme = 'dark'"));

    let runtime_text = fs::read_to_string(&runtime_json).unwrap();
    assert!(!runtime_text.contains("SecretHotspotPass!"));
    let runtime_val: Value = serde_json::from_str(&runtime_text).unwrap();
    assert_eq!(runtime_val["settings"]["usage"]["overlay_enabled"], false);
    assert_eq!(
        runtime_val["settings"]["usage"]["active_account_id"],
        "ultra-fam"
    );
    assert_eq!(
        runtime_val["settings"]["hotspot"]["passphrase_configured"],
        true
    );
    assert!(
        runtime_val["settings"]["hotspot"]
            .get("passphrase")
            .is_none()
    );
}

#[test]
fn family_share_33_3_ok_warn_over_idle_and_refill_math() {
    let family = UsageAccount {
        id: "ultra-fam".into(),
        label: "Ultra 家庭组".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 33.3,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: Some(400.0),
    };
    let solo = UsageAccount {
        id: "pro-solo".into(),
        label: "Pro 独享".into(),
        tier: "pro".into(),
        is_family_pool: false,
        share_budget_pct: 100.0,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: None,
    };

    let mut file = UsageLedgerFile::default();
    let t0 = 1_760_000_000_000_u64;
    let reset = Some("2026-12-20T20:00:00Z".to_string());

    // Single snapshot -> None
    file.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q1".into(),
        account_id: "ultra-fam".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 100.0,
        reset_time_iso: reset.clone(),
        recorded_at_ms: t0,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    file.snapshot_baselines.insert(
        "q1".into(),
        SnapshotBaseline {
            tokens: 0,
            cost_usd: 0.0,
            ..Default::default()
        },
    );
    assert!(compute_family_share(&family, &file).is_none());
    assert!(compute_family_share(&solo, &file).is_none());

    // Case 1: OK (pool dropped 20%, local spent $15 out of $100 Ultra 5h capacity => my 15%, others 5%)
    file.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q2".into(),
        account_id: "ultra-fam".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 80.0,
        reset_time_iso: reset.clone(),
        recorded_at_ms: t0 + 1_800_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    file.snapshot_baselines.insert(
        "q2".into(),
        SnapshotBaseline {
            tokens: 5_000_000,
            cost_usd: 15.0,
            ..Default::default()
        },
    );
    file.account_stats_cache.insert(
        "ultra-fam".into(),
        AccountStatsCache {
            attributed_tokens_total: 5_000_000,
            attributed_cost_usd_est: 15.0,
            ..Default::default()
        },
    );
    let share_ok = compute_family_share(&family, &file).unwrap();
    assert_eq!(share_ok.window, "5h");
    assert_eq!(share_ok.pool_used_delta_pct, 20.0);
    assert_eq!(share_ok.my_est_pct, 15.0);
    assert_eq!(share_ok.others_est_pct, 5.0);
    assert_eq!(share_ok.budget_pct, 33.3);
    assert_eq!(share_ok.level, "ok");
    assert_eq!(share_ok.precision, "estimated");

    // Case 2: WARN (pool dropped 35%, local spent $30 => 26.64 <= 30.0 < 33.3)
    file.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q3".into(),
        account_id: "ultra-fam".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 65.0,
        reset_time_iso: reset.clone(),
        recorded_at_ms: t0 + 3_600_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    file.snapshot_baselines.insert(
        "q3".into(),
        SnapshotBaseline {
            tokens: 10_000_000,
            cost_usd: 30.0,
            ..Default::default()
        },
    );
    file.account_stats_cache
        .get_mut("ultra-fam")
        .unwrap()
        .attributed_cost_usd_est = 30.0;
    let share_warn = compute_family_share(&family, &file).unwrap();
    assert_eq!(share_warn.pool_used_delta_pct, 35.0);
    assert_eq!(share_warn.my_est_pct, 30.0);
    assert_eq!(share_warn.others_est_pct, 5.0);
    assert_eq!(share_warn.level, "warn");

    // Case 3: OVER (pool dropped 45%, local spent $38 => 38.0 >= 33.3)
    file.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q4".into(),
        account_id: "ultra-fam".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 55.0,
        reset_time_iso: reset,
        recorded_at_ms: t0 + 5_400_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    file.snapshot_baselines.insert(
        "q4".into(),
        SnapshotBaseline {
            tokens: 12_000_000,
            cost_usd: 38.0,
            ..Default::default()
        },
    );
    file.account_stats_cache
        .get_mut("ultra-fam")
        .unwrap()
        .attributed_cost_usd_est = 38.0;
    let share_over = compute_family_share(&family, &file).unwrap();
    assert_eq!(share_over.pool_used_delta_pct, 45.0);
    assert_eq!(share_over.my_est_pct, 38.0);
    assert_eq!(share_over.others_est_pct, 7.0);
    assert_eq!(share_over.level, "over");

    // Case 4: New cycle refill + idle machine (others used 25%, local spent $0 in new cycle)
    let next_reset = Some("2026-12-21T01:00:00Z".to_string());
    file.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q5".into(),
        account_id: "ultra-fam".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 100.0,
        reset_time_iso: next_reset.clone(),
        recorded_at_ms: t0 + 18_000_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    file.snapshot_baselines.insert(
        "q5".into(),
        SnapshotBaseline {
            tokens: 12_000_000,
            cost_usd: 38.0,
            ..Default::default()
        },
    );
    file.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q6".into(),
        account_id: "ultra-fam".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 75.0,
        reset_time_iso: next_reset,
        recorded_at_ms: t0 + 19_800_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    file.snapshot_baselines.insert(
        "q6".into(),
        SnapshotBaseline {
            tokens: 12_000_000,
            cost_usd: 38.0,
            ..Default::default()
        },
    );
    let share_idle = compute_family_share(&family, &file).unwrap();
    assert_eq!(share_idle.pool_used_delta_pct, 25.0);
    assert_eq!(share_idle.my_est_pct, 0.0);
    assert_eq!(share_idle.others_est_pct, 25.0);
    assert_eq!(share_idle.level, "ok");
}

#[test]
fn historical_unattributed_manual_assignment_and_delete_account_cleanup() {
    let (dir, _) = setup_root();
    let root = dir.path();

    // Isolate app_state_dir so host %APPDATA%\Antigravity never interferes with manual_active attribution.
    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);

    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "pro-solo",
                    "label": "Pro 独享",
                    "tier": "pro",
                    "is_family_pool": false,
                    "share_budget_pct": 100.0
                }
            })
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "SetUsageActiveAccount",
            json!({"account_id": "pro-solo"})
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "AssignUsageSessionAccount",
            json!({"session_id": "hist-001", "account_id": "pro-solo"})
        )
        .ok
    );
    let ledger_path = root.join("data/usage/usage-ledger.json");
    let mut seed = load_ledger_file(root, &ledger_path).unwrap();
    seed.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q-seed-1".into(),
        account_id: "pro-solo".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 88.5,
        reset_time_iso: normalize_reset_time_iso(Some("1970-01-01T00:00:00Z")).unwrap(),
        recorded_at_ms: 1_760_000_000_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    save_ledger_file(root, &ledger_path, &mut seed).unwrap();

    let before = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(before.session_accounts.get("hist-001").unwrap(), "pro-solo");
    assert_eq!(before.quota_snapshots.len(), 1);
    // Epoch sentinel reset_time must be filtered to None
    assert!(before.quota_snapshots[0].reset_time_iso.is_none());

    // Delete active account -> clears active_account_id and resets session assignment to "unattributed"
    let del = execute_action(
        root,
        "DeleteUsageAccount",
        json!({"account_id": "pro-solo"}),
    );
    assert!(del.ok, "{:?}", del.error);
    let data = del.data.unwrap();
    assert_eq!(data["active_account_id"], "");
    assert!(data["accounts"].as_array().unwrap().is_empty());
    assert!(data["quota_snapshots"].as_array().unwrap().is_empty());

    let after = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(
        after.session_accounts.get("hist-001").unwrap(),
        "unattributed"
    );
}

#[test]
fn node_cli_bridge_and_export_owned_path_enforcement() {
    let (dir, _) = setup_root();
    let root = dir.path();

    // Isolate app_state_dir so host %APPDATA%\Antigravity never interferes with manual_active attribution.
    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);

    // Install compiled stub as runtime/bin/node.exe and dummy script/usage/cli.mjs
    let node_path = root.join("runtime/bin/node.exe");
    fs::create_dir_all(node_path.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &node_path).unwrap();
    let cli_path = root.join("script/usage/cli.mjs");
    fs::create_dir_all(cli_path.parent().unwrap()).unwrap();
    fs::write(&cli_path, "// stub").unwrap();

    // Set a hotspot passphrase to verify it NEVER leaks into --config-json passed to Node!
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "hotspot.passphrase", "value": "SecretHotspotPass!"})
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "pro-solo",
                    "label": "Pro 独享",
                    "tier": "pro",
                    "is_family_pool": false,
                    "share_budget_pct": 100.0
                }
            })
        )
        .ok
    );

    // ExportUsage rejects outside project paths, protected directories, and mismatched extensions BEFORE running Node
    for (bad_out, expected_code) in [
        ("../outside.json", "PATH_OWNERSHIP"),
        ("sources/export.json", "PATH_OWNERSHIP"),
        ("app/config.json", "PATH_OWNERSHIP"),
        (".local/export.json", "PATH_OWNERSHIP"),
        ("data/usage/usage-ledger.json", "PATH_OWNERSHIP"),
        ("data/usage/exports/wrong.toml", "USAGE_EXPORT_PATH"),
    ] {
        let err = execute_action(
            root,
            "ExportUsage",
            json!({"format": "json", "output_path": bad_out}),
        );
        assert!(!err.ok, "expected rejection for {bad_out}");
        assert_eq!(err.error.unwrap().code, expected_code, "for {bad_out}");
    }

    // ExportUsage to project-owned path succeeds
    let exported = execute_action(
        root,
        "ExportUsage",
        json!({"format": "csv", "output_path": "data/usage/exports/out.csv"}),
    );
    assert!(exported.ok, "{:?}", exported.error);
    assert_eq!(exported.data.unwrap()["format"], "csv");
    assert_eq!(
        fs::read_to_string(root.join("data/usage/exports/out.csv")).unwrap(),
        "exported:csv"
    );

    // Dashboard merges authoritative Rust UsageLedger with session rollups
    let dash = execute_action(root, "GetUsageDashboard", json!({"range": "all"}));
    assert!(dash.ok, "{:?}", dash.error);
    let d = dash.data.unwrap();
    assert_eq!(d["ledger"]["unattributed_sessions"], 1);
    assert_eq!(d["ledger"]["unattributed_tokens"], 20000);
    assert_eq!(d["ledger"]["accounts"][0]["attributed_tokens_total"], 50000);

    // Session & overlay & rebuild
    let sess = execute_action(root, "GetUsageSession", json!({"session_id": "s-1"}));
    assert!(sess.ok, "{:?}", sess.error);
    assert_eq!(sess.data.unwrap()["session_id"], "s-1");

    let ov = execute_action(root, "GetUsageOverlay", json!({}));
    assert!(ov.ok, "{:?}", ov.error);
    assert_eq!(ov.data.unwrap()["capsule"]["ctx_pct"], 42.5);

    let reb = execute_action(root, "RebuildUsageIndex", json!({}));
    assert!(reb.ok, "{:?}", reb.error);
    let reb_data = reb.data.unwrap();
    let reb_obj = reb_data.as_object().unwrap();
    assert_eq!(
        reb_obj.len(),
        3,
        "RebuildUsageIndex must return strictly 3 keys"
    );
    assert_eq!(reb_obj["indexed_sessions"], 2);
    assert_eq!(reb_obj["preserved_archived"], 4);
    assert_eq!(reb_obj["duration_ms"], 12);

    // Rebuild persisted account_totals into usage-ledger.json
    let persisted = execute_action(root, "GetUsageLedger", json!({}))
        .data
        .unwrap();
    assert_eq!(persisted["accounts"][0]["attributed_tokens_total"], 50000);
    assert_eq!(persisted["unattributed_sessions"], 1);

    // Error envelope from CLI maps cleanly
    fs::write(root.join(".test-node-fail"), b"1").unwrap();
    let failed = execute_action(root, "GetUsageOverlay", json!({}));
    assert!(!failed.ok);
    assert_eq!(failed.error.unwrap().code, "MOCK_CLI_ERR");
    let _ = fs::remove_file(root.join(".test-node-fail"));
}

#[test]
fn probe_usage_quota_cli_enforces_disabled_core_and_mandatory_canary_proxy_verification() {
    let _loopback = crate::control::io::loopback_test_lock();
    let (dir, _) = setup_root();
    let root = dir.path();

    // Isolate app_state_dir so host %APPDATA%\Antigravity never interferes with manual_active attribution.
    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);

    // Pick free ephemeral ports so we never conflict with any real process
    let free_ports: Vec<u16> = (0..3)
        .map(|_| {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        })
        .collect();
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "proxy.firefox_port", "value": free_ports[0]})
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "proxy.app_port", "value": free_ports[1]})
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "proxy.controller_port", "value": free_ports[2]})
        )
        .ok
    );

    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "ultra-fam",
                    "label": "Ultra 家庭组",
                    "tier": "ultra",
                    "is_family_pool": true,
                    "share_budget_pct": 33.3
                }
            })
        )
        .ok
    );

    // Branch 1: quota_auto_cli == false -> QUOTA_CLI_DISABLED
    let r_disabled = execute_action(
        root,
        "ProbeUsageQuotaCli",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(!r_disabled.ok);
    assert_eq!(r_disabled.error.unwrap().code, "QUOTA_CLI_DISABLED");

    // Enable quota_auto_cli
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.quota_auto_cli", "value": true})
        )
        .ok
    );

    // Branch 2: main core offline -> QUOTA_CLI_CORE_REQUIRED
    let r_no_core = execute_action(
        root,
        "ProbeUsageQuotaCli",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(!r_no_core.ok);
    assert_eq!(r_no_core.error.unwrap().code, "QUOTA_CLI_CORE_REQUIRED");

    // Start real verified mock main core owning loopback app_port
    let mihomo_exe = root.join("runtime/bin/mihomo.exe");
    fs::create_dir_all(mihomo_exe.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &mihomo_exe).unwrap();
    let ready_file = root.join(".mock-core-ready");
    let stop_file = root.join(".mock-core-stop");
    let child = win32::spawn_retained(
        &mihomo_exe,
        &[
            "--mock-core".into(),
            free_ports[1].to_string(),
            ready_file.to_string_lossy().into_owned(),
            stop_file.to_string_lossy().into_owned(),
        ],
        root,
        true,
    )
    .unwrap();
    let _guard = MockCoreGuard { child, stop_file };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready_file.exists() {
        assert!(Instant::now() < deadline, "mock core failed to listen");
        thread::sleep(Duration::from_millis(10));
    }
    let ctx = Context::new(root).unwrap();
    ctx.write_identity(Kind::Core, &_guard.child.process, json!({}))
        .unwrap();

    // Install fake runtime/cli/agy.exe
    let agy_exe = root.join("runtime/cli/agy.exe");
    fs::create_dir_all(agy_exe.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &agy_exe).unwrap();

    // Branch 3: direct-bypass CLI ignores canary & returns exit 0 -> caught -> QUOTA_CLI_PROXY_UNVERIFIED
    fs::write(root.join(".test-agy-mode"), b"direct-bypass").unwrap();
    let r_bypass = execute_action(
        root,
        "ProbeUsageQuotaCli",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(!r_bypass.ok);
    assert_eq!(r_bypass.error.unwrap().code, "QUOTA_CLI_PROXY_UNVERIFIED");

    // Branch 4: silent-fail CLI exits non-zero without touching canary -> caught -> QUOTA_CLI_PROXY_UNVERIFIED
    fs::write(root.join(".test-agy-mode"), b"silent-fail").unwrap();
    let r_silent = execute_action(
        root,
        "ProbeUsageQuotaCli",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(!r_silent.ok);
    assert_eq!(r_silent.error.unwrap().code, "QUOTA_CLI_PROXY_UNVERIFIED");

    // Branch 5: compliant-proxy CLI fails closed on canary blackhole, then succeeds through
    // verified main core app_port -> records 4 CLI snapshots with epoch sentinel filtered!
    fs::write(root.join(".test-agy-mode"), b"compliant-proxy").unwrap();
    let r_ok = execute_action(
        root,
        "ProbeUsageQuotaCli",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(r_ok.ok, "{:?}", r_ok.error);
    let ledger = r_ok.data.unwrap();
    let snapshots = ledger["quota_snapshots"].as_array().unwrap();
    assert_eq!(snapshots.len(), 4);
    assert!(snapshots.iter().all(|s| s["source"] == "cli"));
    let gem_5h = snapshots
        .iter()
        .find(|s| s["bucket"] == "gemini" && s["window"] == "5h")
        .unwrap();
    assert_eq!(gem_5h["remaining_pct"], 82.5);
    assert_eq!(gem_5h["reset_time_iso"], "2026-12-20T18:00:00Z");

    let gem_weekly = snapshots
        .iter()
        .find(|s| s["bucket"] == "gemini" && s["window"] == "weekly")
        .unwrap();
    assert_eq!(gem_weekly["remaining_pct"], 91.0);
    // Epoch sentinel 1970-01-01T00:00:00Z filtered to null!
    assert!(gem_weekly["reset_time_iso"].is_null());

    let p3_5h = snapshots
        .iter()
        .find(|s| s["bucket"] == "3p" && s["window"] == "5h")
        .unwrap();
    assert_eq!(p3_5h["remaining_pct"], 64.0);

    let p3_weekly = snapshots
        .iter()
        .find(|s| s["bucket"] == "3p" && s["window"] == "weekly")
        .unwrap();
    assert_eq!(p3_weekly["remaining_pct"], 75.0);

    // Ensure persisted snapshots survive reload
    let ledger_path = root.join("data/usage/usage-ledger.json");
    let saved = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(saved.quota_snapshots.len(), 4);
    // Also verify save_ledger_file handles trimming cleanly without panicking
    let mut trimmed = saved;
    save_ledger_file(root, &ledger_path, &mut trimmed).unwrap();
}

#[test]
fn legacy_v060_config_without_usage_section_loads_defaults_and_preserves_comments_on_first_write() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let legacy_toml = "# legacy v0.6.0 config\nschema_version = 1\n\n[monitor]\nstatus_interval_ms = 5000\n\n[gui]\ntheme = 'light' # preserve\n";
    fs::write(root.join("config.toml"), legacy_toml).unwrap();

    let loaded = crate::load(root).unwrap();
    assert!(loaded.settings.usage.enabled);
    assert!(loaded.settings.usage.overlay_enabled);
    assert!(!loaded.settings.usage.quota_auto_cli);
    assert_eq!(loaded.settings.usage.usd_cny_rate, 7.20);

    let saved = execute_action(
        root,
        "SaveUsageAccount",
        json!({
            "account": {
                "id": "pro-1",
                "label": "Pro 独享",
                "tier": "pro",
                "is_family_pool": false,
                "share_budget_pct": 100.0
            }
        }),
    );
    assert!(saved.ok, "{:?}", saved.error);
    let updated = fs::read_to_string(root.join("config.toml")).unwrap();
    assert!(updated.contains("# legacy v0.6.0 config"));
    assert!(updated.contains("theme = 'light' # preserve"));
}

#[test]
fn export_usage_blocks_proxy_runtime_and_root_config_files_while_allowing_safe_export_paths() {
    let (dir, _) = setup_root();
    let root = dir.path();

    // Isolate app_state_dir so host %APPDATA%\Antigravity never interferes with manual_active attribution.
    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);

    let node_path = root.join("runtime/bin/node.exe");
    fs::create_dir_all(node_path.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &node_path).unwrap();
    let cli_path = root.join("script/usage/cli.mjs");
    fs::create_dir_all(cli_path.parent().unwrap()).unwrap();
    fs::write(&cli_path, "// stub").unwrap();

    let original_config = fs::read_to_string(root.join("config.toml")).unwrap();

    for (bad_out, fmt, expected_code) in [
        ("data/state/mihomo.identity.json", "json", "PATH_OWNERSHIP"),
        ("data/state/hotspot/sidecar.json", "json", "PATH_OWNERSHIP"),
        ("data/usage/overlay-snapshot.json", "json", "PATH_OWNERSHIP"),
        ("data/usage/usage-ledger.json", "json", "PATH_OWNERSHIP"),
        ("data/usage/account-stats.json", "json", "PATH_OWNERSHIP"),
        ("data/state/langpack-runtime.json", "json", "PATH_OWNERSHIP"),
        ("config.toml", "json", "PATH_OWNERSHIP"),
        ("config.example.toml", "csv", "PATH_OWNERSHIP"),
        ("配置示例.toml", "csv", "PATH_OWNERSHIP"),
        ("runtime/report.json", "json", "PATH_OWNERSHIP"),
        ("data/report.json", "json", "PATH_OWNERSHIP"),
        ("tools/report.json", "json", "PATH_OWNERSHIP"),
        ("templates/report.json", "json", "PATH_OWNERSHIP"),
        ("cli/report.json", "json", "PATH_OWNERSHIP"),
        ("docs/report.json", "json", "PATH_OWNERSHIP"),
        ("文档/report.json", "json", "PATH_OWNERSHIP"),
    ] {
        let resp = execute_action(
            root,
            "ExportUsage",
            json!({"format": fmt, "output_path": bad_out}),
        );
        assert!(!resp.ok, "expected rejection for {bad_out}");
        assert_eq!(resp.error.unwrap().code, expected_code, "for {bad_out}");
    }

    assert_eq!(
        fs::read_to_string(root.join("config.toml")).unwrap(),
        original_config
    );

    let ok_usage_export = execute_action(
        root,
        "ExportUsage",
        json!({"format": "json", "output_path": "data/usage/exports/custom.json"}),
    );
    assert!(ok_usage_export.ok, "{:?}", ok_usage_export.error);
    assert_eq!(
        fs::read_to_string(root.join("data/usage/exports/custom.json")).unwrap(),
        "exported:json"
    );

    let ok_top_export = execute_action(
        root,
        "ExportUsage",
        json!({"format": "csv", "output_path": "exports/report.csv"}),
    );
    assert!(ok_top_export.ok, "{:?}", ok_top_export.error);
    assert_eq!(
        fs::read_to_string(root.join("exports/report.csv")).unwrap(),
        "exported:csv"
    );
}

#[test]
fn family_share_prefers_larger_drop_on_equal_timestamps_and_filters_offset_epoch_sentinel() {
    // Negative UTC ms epoch sentinel (e.g. UTC+8 midnight 1970-01-01 = -28_800_000 ms) must normalize to None.
    assert_eq!(
        normalize_reset_time_iso(Some("1970-01-01T00:00:00+08:00")).unwrap(),
        None
    );
    assert_eq!(
        normalize_reset_time_iso(Some("1970-01-02T00:00:00Z")).unwrap(),
        None
    );
    assert_eq!(
        normalize_reset_time_iso(Some("2026-12-20T18:00:00+08:00")).unwrap(),
        Some("2026-12-20T18:00:00+08:00".into())
    );

    let cli_payload = br#"{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":0.8,"reset_time":"1970-01-01T00:00:00+08:00"}]}]}}}"#;
    let parsed = parse_agy_usage_json(cli_payload).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].reset_time_iso, None);

    // Equal timestamps (as produced by ProbeUsageQuotaCli): active gemini (40% drop) must beat idle 3p (0% drop).
    let family = UsageAccount {
        id: "ultra-fam".into(),
        label: "Ultra 家庭组".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 33.3,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: Some(400.0),
    };
    let mut file = UsageLedgerFile::default();
    let t0 = 1_760_000_000_000_u64;
    let t1 = t0 + 1_800_000;
    let reset = Some("2026-12-20T22:00:00Z".to_string());

    for (id, bucket, rem, ts, cost) in [
        ("g0", "gemini", 100.0, t0, 0.0),
        ("p0", "3p", 100.0, t0, 0.0),
        ("g1", "gemini", 60.0, t1, 25.0),
        ("p1", "3p", 100.0, t1, 25.0),
    ] {
        file.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: "ultra-fam".into(),
            bucket: bucket.into(),
            window: "5h".into(),
            remaining_pct: rem,
            reset_time_iso: reset.clone(),
            recorded_at_ms: ts,
            source: "cli".into(),
            last_seen_at_ms: None,
        });
        file.snapshot_baselines.insert(
            id.into(),
            SnapshotBaseline {
                tokens: if cost > 0.0 { 8_000_000 } else { 0 },
                cost_usd: cost,
                ..Default::default()
            },
        );
    }
    file.account_stats_cache.insert(
        "ultra-fam".into(),
        AccountStatsCache {
            attributed_tokens_total: 8_000_000,
            attributed_cost_usd_est: 25.0,
            ..Default::default()
        },
    );

    let share = compute_family_share(&family, &file).unwrap();
    assert_eq!(share.pool_used_delta_pct, 40.0);
    assert_eq!(share.my_est_pct, 25.0);
    assert_eq!(share.others_est_pct, 15.0);

    // Also verify normalize_reset_time_iso normalizes offset epoch sentinel to None.
    assert!(
        normalize_reset_time_iso(Some("1970-01-01T00:00:00+08:00"))
            .unwrap()
            .is_none()
    );
    // And verify legacy source=="manual" snapshots deserialize cleanly without error.
    let legacy_snap: UsageQuotaSnapshot = serde_json::from_value(json!({
        "id": "q-legacy-manual",
        "account_id": "ultra-fam",
        "bucket": "gemini",
        "window": "5h",
        "remaining_pct": 95.0,
        "reset_time_iso": null,
        "recorded_at_ms": 1_760_000_000_000_u64,
        "source": "manual"
    }))
    .unwrap();
    assert_eq!(legacy_snap.source, "manual");
    assert!(legacy_snap.last_seen_at_ms.is_none());
}

#[test]
fn rebuild_usage_index_returns_strict_contract_and_persists_account_stats_sidecar() {
    let (dir, _) = setup_root();
    let root = dir.path();

    // Isolate app_state_dir so host %APPDATA%\Antigravity never interferes with manual_active attribution.
    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);

    let node_path = root.join("runtime/bin/node.exe");
    fs::create_dir_all(node_path.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &node_path).unwrap();
    let cli_path = root.join("script/usage/cli.mjs");
    fs::create_dir_all(cli_path.parent().unwrap()).unwrap();
    fs::write(&cli_path, "// stub").unwrap();
    fs::write(root.join(".test-rebuild-minimal"), b"1").unwrap();

    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "pro-solo",
                    "label": "Pro 独享",
                    "tier": "pro",
                    "is_family_pool": false,
                    "share_budget_pct": 100.0
                }
            })
        )
        .ok
    );

    let state_dir = root.join("data/usage");
    fs::create_dir_all(&state_dir).unwrap();
    let sidecar_path = state_dir.join("account-stats.json");
    fs::write(
        &sidecar_path,
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "updated_at_ms": 1_760_000_000_000_u64,
            "account_totals": {
                "pro-solo": {
                    "attributed_tokens_total": 77_700,
                    "attributed_cost_usd_est": 2.34
                }
            },
            "unattributed_sessions": 3,
            "unattributed_tokens": 9_900
        }))
        .unwrap(),
    )
    .unwrap();

    // Dashboard with default/7d range and only filtered sessions (no ledger/account_totals) must NOT wipe sidecar stats!
    let dash_7d = execute_action(root, "GetUsageDashboard", json!({"range": "7d"}));
    assert!(dash_7d.ok, "{:?}", dash_7d.error);
    let d7 = dash_7d.data.unwrap();
    assert_eq!(
        d7["ledger"]["accounts"][0]["attributed_tokens_total"],
        77_700
    );
    assert_eq!(d7["ledger"]["unattributed_tokens"], 9_900);

    let dash_default = execute_action(root, "GetUsageDashboard", json!({}));
    assert!(dash_default.ok, "{:?}", dash_default.error);
    assert_eq!(
        dash_default.data.unwrap()["ledger"]["accounts"][0]["attributed_tokens_total"],
        77_700
    );

    // RebuildUsageIndex returns strictly 3 keys and persists account-stats.json into usage-ledger.json!
    let reb = execute_action(root, "RebuildUsageIndex", json!({}));
    assert!(reb.ok, "{:?}", reb.error);
    let reb_data = reb.data.unwrap();
    let reb_obj = reb_data.as_object().unwrap();
    assert_eq!(reb_obj.len(), 3);
    assert_eq!(reb_obj["indexed_sessions"], 3);
    assert_eq!(reb_obj["preserved_archived"], 1);
    assert_eq!(reb_obj["duration_ms"], 9);

    let ledger_path = state_dir.join("usage-ledger.json");
    let saved_ledger = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(
        saved_ledger
            .account_stats_cache
            .get("pro-solo")
            .unwrap()
            .attributed_tokens_total,
        77_700
    );
    assert_eq!(saved_ledger.unattributed_sessions, 3);
    assert_eq!(saved_ledger.unattributed_tokens, 9_900);

    // DeleteUsageAccount folds removed tokens into unattributed_tokens in both usage-ledger.json and account-stats.json!
    let del = execute_action(
        root,
        "DeleteUsageAccount",
        json!({"account_id": "pro-solo"}),
    );
    assert!(del.ok, "{:?}", del.error);
    let del_data = del.data.unwrap();
    assert_eq!(del_data["unattributed_tokens"], 87_600);
    let sidecar_after: Value =
        serde_json::from_str(&fs::read_to_string(&sidecar_path).unwrap()).unwrap();
    assert!(
        sidecar_after["account_totals"]
            .as_object()
            .unwrap()
            .get("pro-solo")
            .is_none()
    );
    assert_eq!(sidecar_after["unattributed_tokens"], 87_600);
}

#[test]
fn end_to_end_rust_real_node_cli_usage_pipeline() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("settings crate parent is workspace root");
    let real_node = find_test_node_exe(workspace_root);
    let real_usage_dir = workspace_root.join("script/usage");
    assert!(
        real_node.is_file(),
        "missing workspace runtime/bin/node.exe at {}",
        real_node.display()
    );
    assert!(
        real_usage_dir.join("cli.mjs").is_file(),
        "missing workspace script/usage/cli.mjs"
    );

    let (dir, _) = setup_root();
    let root = dir.path();

    // Isolate app_state_dir so host %APPDATA%\Antigravity never interferes with manual_active attribution.
    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);

    // Install real runtime/bin/node.exe via hardlink (or copy across drives) without symlinks/reparse points.
    let dst_node = root.join("runtime/bin/node.exe");
    fs::create_dir_all(dst_node.parent().unwrap()).unwrap();
    fs::hard_link(&real_node, &dst_node)
        .or_else(|_| fs::copy(&real_node, &dst_node).map(|_| ()))
        .expect("install real node.exe into isolated temp root");

    // Copy all script/usage/*.mjs files into the isolated temp root.
    let dst_usage_dir = root.join("script/usage");
    fs::create_dir_all(&dst_usage_dir).unwrap();
    for entry in fs::read_dir(&real_usage_dir).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        if src.is_file()
            && src
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mjs"))
        {
            fs::copy(&src, dst_usage_dir.join(entry.file_name())).unwrap();
        }
    }

    // Isolate host conversations/ and brain/ directories inside temp root (never touch real ~/.gemini).
    let conv_dir = root.join("test_host/conversations");
    let brain_dir = root.join("test_host/brain");
    fs::create_dir_all(&conv_dir).unwrap();
    fs::create_dir_all(&brain_dir).unwrap();

    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({
                "key": "usage.conversations_dir",
                "value": conv_dir.to_string_lossy()
            })
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({
                "key": "usage.brain_dir",
                "value": brain_dir.to_string_lossy()
            })
        )
        .ok
    );

    // Helper script invoked via real runtime/bin/node.exe to synthesize valid Antigravity SQLite + transcript fixtures.
    let helper_script = root.join("test_host/make_fixture.mjs");
    fs::write(
        &helper_script,
        r##"
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';

function encodeVarint(value) {
  let n = BigInt(value);
  if (n < 0n) n = BigInt.asUintN(64, n);
  const bytes = [];
  while (n >= 0x80n) {
    bytes.push(Number((n & 0x7fn) | 0x80n));
    n >>= 7n;
  }
  bytes.push(Number(n));
  return Buffer.from(bytes);
}
function encodeVarintField(fieldNum, value) {
  return Buffer.concat([encodeVarint((BigInt(fieldNum) << 3n) | 0n), encodeVarint(value)]);
}
function encodeBytesField(fieldNum, buf) {
  const payload = Buffer.isBuffer(buf) ? buf : Buffer.from(String(buf), 'utf8');
  return Buffer.concat([encodeVarint((BigInt(fieldNum) << 3n) | 2n), encodeVarint(payload.length), payload]);
}
function encodeDuration(ms) {
  const secs = Math.floor(ms / 1000);
  const nanos = Math.round((ms % 1000) * 1_000_000);
  const parts = [];
  if (secs > 0) parts.push(encodeVarintField(1, secs));
  if (nanos > 0) parts.push(encodeVarintField(2, nanos));
  return Buffer.concat(parts);
}
function encodeTimestamp(tsMs) {
  const secs = Math.floor(tsMs / 1000);
  const nanos = Math.round((tsMs % 1000) * 1_000_000);
  const parts = [encodeVarintField(1, secs)];
  if (nanos > 0) parts.push(encodeVarintField(2, nanos));
  return Buffer.concat(parts);
}

const spec = JSON.parse(process.argv[2]);
fs.mkdirSync(path.dirname(spec.dbPath), { recursive: true });
const db = new DatabaseSync(spec.dbPath);
try {
  db.exec(`
    CREATE TABLE steps (
      idx INTEGER PRIMARY KEY,
      step_type INTEGER NOT NULL,
      status INTEGER NOT NULL,
      metadata BLOB,
      step_payload BLOB
    );
    CREATE TABLE gen_metadata (
      idx INTEGER PRIMARY KEY,
      data BLOB
    );
  `);
  const usageBuf = Buffer.concat([
    encodeVarintField(1, 1),
    encodeVarintField(2, spec.freshInput),
    encodeVarintField(3, spec.visibleOutput + spec.thinking),
    encodeVarintField(4, spec.cacheWrite),
    encodeVarintField(5, spec.cacheRead),
    encodeVarintField(9, spec.thinking),
    encodeVarintField(10, spec.visibleOutput),
  ]);
  const genInner = Buffer.concat([
    encodeBytesField(4, usageBuf),
    encodeBytesField(11, encodeDuration(600)),
    encodeBytesField(12, encodeDuration(3400)),
    encodeBytesField(19, spec.model),
    encodeBytesField(21, spec.model),
  ]);
  const genBlob = encodeBytesField(1, genInner);
  const metaBlob = Buffer.concat([
    encodeBytesField(1, encodeTimestamp(spec.stepTsMs)),
    encodeBytesField(20, encodeVarintField(3, 0)),
  ]);
  const payloadBlob = encodeBytesField(20, encodeBytesField(1, 'ok'));
  db.prepare('INSERT INTO gen_metadata (idx, data) VALUES (?, ?)').run(0, genBlob);
  db.prepare('INSERT INTO steps (idx, step_type, status, metadata, step_payload) VALUES (?, ?, ?, ?, ?)')
    .run(2, 15, 3, metaBlob, payloadBlob);
} finally {
  db.close();
}

if (typeof spec.mtimeMs === 'number') {
  const dt = new Date(spec.mtimeMs);
  fs.utimesSync(spec.dbPath, dt, dt);
}

const transcriptPath = path.join(spec.brainDir, spec.sessionId, '.system_generated', 'logs', 'transcript.jsonl');
fs.mkdirSync(path.dirname(transcriptPath), { recursive: true });
const entries = [
  {
    step_index: 1,
    source: 'USER_EXPLICIT',
    type: 'USER_INPUT',
    created_at: new Date(spec.stepTsMs - 5000).toISOString(),
    content: 'Analyze telemetry sk-live-secret987654 demo@example.com PRIVATE_BODY_SHOULD_NOT_LEAK',
  },
  {
    step_index: 2,
    type: 'PLANNER_RESPONSE',
    status: 'DONE',
    created_at: new Date(spec.stepTsMs).toISOString(),
    model: spec.model,
    input_tokens: spec.freshInput,
    cache_write_tokens: spec.cacheWrite,
    cache_read_tokens: spec.cacheRead,
    output_tokens: spec.visibleOutput,
    thinking_tokens: spec.thinking,
  },
];
fs.writeFileSync(transcriptPath, entries.map(e => JSON.stringify(e)).join('\n') + '\n', 'utf8');
"##,
    )
    .unwrap();

    let create_session = |sid: &str,
                          step_ts_ms: u64,
                          mtime_ms: Option<u64>,
                          fresh: u64,
                          cw: u64,
                          cr: u64,
                          vis: u64,
                          think: u64| {
        let db_path = conv_dir.join(format!("{sid}.db"));
        let spec = json!({
            "dbPath": db_path.to_string_lossy(),
            "brainDir": brain_dir.to_string_lossy(),
            "sessionId": sid,
            "stepTsMs": step_ts_ms,
            "mtimeMs": mtime_ms,
            "model": "claude-sonnet-4-5",
            "freshInput": fresh,
            "cacheWrite": cw,
            "cacheRead": cr,
            "visibleOutput": vis,
            "thinking": think,
        });
        let out = Command::new(&dst_node)
            .args([
                "--no-warnings",
                &helper_script.to_string_lossy(),
                &spec.to_string(),
            ])
            .creation_flags(0x0800_0000)
            .output()
            .expect("spawn real node.exe to create synthetic sqlite fixture");
        assert!(
            out.status.success(),
            "fixture script failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    // 1. Seed initial pre-existing session (older mtime => starts unattributed on first index build).
    let sid1 = "11111111-1111-4111-8111-111111111111";
    let t_start = io::now_ms();
    create_session(
        sid1,
        t_start - 180_000,
        Some(t_start - 120_000),
        100_000,
        20_000,
        200_000,
        40_000,
        10_000,
    );
    let sid1_tokens = 100_000 + 20_000 + 200_000 + 40_000 + 10_000;

    // 2. Save family pool account (33.3% budget) & set active account.
    let r_save = execute_action(
        root,
        "SaveUsageAccount",
        json!({
            "account": {
                "id": "ultra-fam",
                "label": "Ultra 三人家庭组",
                "tier": "ultra",
                "is_family_pool": true,
                "share_budget_pct": 33.3
            }
        }),
    );
    assert!(r_save.ok, "{:?}", r_save.error);

    let r_active = execute_action(
        root,
        "SetUsageActiveAccount",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(r_active.ok, "{:?}", r_active.error);
    assert_eq!(r_active.data.unwrap()["active_account_id"], "ultra-fam");

    // 3. Initial GetUsageDashboard (range: 7d) -> pre-existing session stays honestly unattributed.
    let r_dash0 = execute_action(root, "GetUsageDashboard", json!({"range": "7d"}));
    assert!(r_dash0.ok, "{:?}", r_dash0.error);
    let dash0 = r_dash0.data.unwrap();
    assert_eq!(dash0["kpis"]["sessions_count"], 1);
    assert_eq!(dash0["kpis"]["total_tokens"], sid1_tokens);
    assert_eq!(dash0["ledger"]["unattributed_sessions"], 1);
    assert_eq!(dash0["ledger"]["unattributed_tokens"], sid1_tokens);
    assert_eq!(dash0["ledger"]["accounts"][0]["attributed_tokens_total"], 0);

    // 4. Manually assign historical session 1 to ultra-fam.
    let r_assign = execute_action(
        root,
        "AssignUsageSessionAccount",
        json!({"session_id": sid1, "account_id": "ultra-fam"}),
    );
    assert!(r_assign.ok, "{:?}", r_assign.error);

    // 5. GetUsageDashboard (range: 7d) -> attributed_tokens_total MUST be > 0 (not wiped by 7d filter!).
    let r_dash1 = execute_action(root, "GetUsageDashboard", json!({"range": "7d"}));
    assert!(r_dash1.ok, "{:?}", r_dash1.error);
    let dash1 = r_dash1.data.unwrap();
    assert_eq!(
        dash1["ledger"]["accounts"][0]["attributed_tokens_total"],
        sid1_tokens
    );
    assert_eq!(dash1["ledger"]["unattributed_sessions"], 0);

    // 6. GetUsageLedger -> attributed_tokens_total MUST be > 0 (merged from live account-stats.json sidecar)!
    let sidecar_path = root.join("data/usage/account-stats.json");
    assert!(
        sidecar_path.is_file(),
        "real index.mjs should write account-stats.json sidecar"
    );
    let r_ledger1 = execute_action(root, "GetUsageLedger", json!({}));
    assert!(r_ledger1.ok, "{:?}", r_ledger1.error);
    let ledger1 = r_ledger1.data.unwrap();
    assert_eq!(
        ledger1["accounts"][0]["attributed_tokens_total"],
        sid1_tokens
    );

    // 7. Seed quota snapshot 1 (90%) -> captures real SnapshotBaseline for ultra-fam.
    let ledger_path = root.join("data/usage/usage-ledger.json");
    let mut lf1 = load_ledger_file(root, &ledger_path).unwrap();
    let stats1 = ag_settings_test_read_stats(root, "ultra-fam");
    lf1.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q-e2e-1".into(),
        account_id: "ultra-fam".into(),
        bucket: "3p".into(),
        window: "5h".into(),
        remaining_pct: 90.0,
        reset_time_iso: Some("2026-12-20T22:00:00Z".into()),
        recorded_at_ms: io::now_ms(),
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    lf1.snapshot_baselines.insert("q-e2e-1".into(), stats1);
    save_ledger_file(root, &ledger_path, &mut lf1).unwrap();

    // 8. Add 2nd incremental session AFTER first_ledger_enable_ms -> auto-attributed to active ultra-fam!
    thread::sleep(Duration::from_millis(50));
    let sid2 = "22222222-2222-4222-8222-222222222222";
    let t_second = io::now_ms();
    create_session(
        sid2, t_second, None, 500_000, 100_000, 1_000_000, 200_000, 100_000,
    );
    let sid2_tokens = 500_000 + 100_000 + 1_000_000 + 200_000 + 100_000;
    let total_tokens = sid1_tokens + sid2_tokens;

    let r_dash2 = execute_action(root, "GetUsageDashboard", json!({"range": "7d"}));
    assert!(r_dash2.ok, "{:?}", r_dash2.error);
    let dash2 = r_dash2.data.unwrap();
    assert_eq!(dash2["kpis"]["sessions_count"], 2);
    assert_eq!(
        dash2["ledger"]["accounts"][0]["attributed_tokens_total"],
        total_tokens
    );

    // 9. Seed quota snapshot 2 (70%) -> family_share.my_est_pct MUST be > 0.0!
    let mut lf2 = load_ledger_file(root, &ledger_path).unwrap();
    let stats2 = ag_settings_test_read_stats(root, "ultra-fam");
    lf2.quota_snapshots.push(UsageQuotaSnapshot {
        id: "q-e2e-2".into(),
        account_id: "ultra-fam".into(),
        bucket: "3p".into(),
        window: "5h".into(),
        remaining_pct: 70.0,
        reset_time_iso: Some("2026-12-20T22:00:00Z".into()),
        recorded_at_ms: io::now_ms(),
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    lf2.snapshot_baselines.insert("q-e2e-2".into(), stats2);
    save_ledger_file(root, &ledger_path, &mut lf2).unwrap();
    let r_q2 = execute_action(root, "GetUsageLedger", json!({}));
    assert!(r_q2.ok, "{:?}", r_q2.error);
    let q2_data = r_q2.data.unwrap();
    let family_share = &q2_data["accounts"][0]["family_share"];
    assert!(
        family_share.is_object(),
        "expected computed family_share: {q2_data}"
    );
    assert_eq!(family_share["window"], "5h");
    assert_eq!(family_share["pool_used_delta_pct"], 20.0);
    assert!(
        family_share["my_est_pct"].as_f64().unwrap() > 0.0,
        "expected positive my_est_pct: {family_share}"
    );

    // 10. GetUsageSession -> sanitized turns & context breakdown without raw secrets/emails.
    let r_sess = execute_action(root, "GetUsageSession", json!({"session_id": sid1}));
    assert!(r_sess.ok, "{:?}", r_sess.error);
    let sess_data = r_sess.data.unwrap();
    assert_eq!(sess_data["session_id"], sid1);
    assert_eq!(sess_data["total_tokens"], sid1_tokens);
    let sess_str = sess_data.to_string();
    assert!(!sess_str.contains("sk-live-secret987654"));
    assert!(!sess_str.contains("demo@example.com"));
    assert!(!sess_str.contains("PRIVATE_BODY_SHOULD_NOT_LEAK"));

    // 11. GetUsageOverlay -> writes < 8 KB overlay-snapshot.json.
    let r_ov = execute_action(root, "GetUsageOverlay", json!({}));
    assert!(r_ov.ok, "{:?}", r_ov.error);
    let ov_data = r_ov.data.unwrap();
    assert_eq!(ov_data["schema_version"], 1);
    assert_eq!(ov_data["capsule"]["account_id"], "ultra-fam");
    let ov_path = root.join("data/usage/overlay-snapshot.json");
    assert!(ov_path.is_file());
    assert!(fs::metadata(&ov_path).unwrap().len() <= 8192);

    // 12. ExportUsage (json & csv) -> sanitized metrics only.
    let r_exp_json = execute_action(
        root,
        "ExportUsage",
        json!({
            "format": "json",
            "range": "all",
            "output_path": "data/usage/exports/e2e.json"
        }),
    );
    assert!(r_exp_json.ok, "{:?}", r_exp_json.error);
    assert_eq!(r_exp_json.data.unwrap()["rows"], 2);
    let exp_json_text = fs::read_to_string(root.join("data/usage/exports/e2e.json")).unwrap();
    assert!(!exp_json_text.contains("sk-live-secret987654"));
    assert!(!exp_json_text.contains("demo@example.com"));
    assert!(!exp_json_text.contains("PRIVATE_BODY_SHOULD_NOT_LEAK"));

    let r_exp_csv = execute_action(
        root,
        "ExportUsage",
        json!({
            "format": "csv",
            "range": "all",
            "output_path": "exports/e2e.csv"
        }),
    );
    assert!(r_exp_csv.ok, "{:?}", r_exp_csv.error);
    assert_eq!(r_exp_csv.data.unwrap()["rows"], 2);
    let exp_csv_text = fs::read_to_string(root.join("exports/e2e.csv")).unwrap();
    assert!(exp_csv_text.starts_with("session_id,"));
    assert!(!exp_csv_text.contains("sk-live-secret987654"));
    assert!(!exp_csv_text.contains("demo@example.com"));

    // 13. RebuildUsageIndex -> strictly 3 keys matching Contract v1.1 §3 and persists sidecar stats into usage-ledger.json.
    let r_reb = execute_action(root, "RebuildUsageIndex", json!({}));
    assert!(r_reb.ok, "{:?}", r_reb.error);
    let reb_data = r_reb.data.unwrap();
    let reb_obj = reb_data.as_object().unwrap();
    assert_eq!(reb_obj.len(), 3);
    assert_eq!(reb_obj["indexed_sessions"], 2);
    assert_eq!(reb_obj["preserved_archived"], 0);
    assert!(reb_obj["duration_ms"].is_u64());
    let persisted_after_rebuild =
        load_ledger_file(root, &root.join("data/usage/usage-ledger.json")).unwrap();
    assert_eq!(
        persisted_after_rebuild
            .account_stats_cache
            .get("ultra-fam")
            .unwrap()
            .attributed_tokens_total,
        total_tokens
    );

    // 14. DeleteUsageAccount -> cleans active account, snapshots, and folds tokens into unattributed_tokens.
    let r_del = execute_action(
        root,
        "DeleteUsageAccount",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(r_del.ok, "{:?}", r_del.error);
    let del_data = r_del.data.unwrap();
    assert_eq!(del_data["active_account_id"], "");
    assert!(del_data["accounts"].as_array().unwrap().is_empty());
    assert!(del_data["quota_snapshots"].as_array().unwrap().is_empty());
    assert!(
        del_data["unattributed_tokens"].as_u64().unwrap() >= total_tokens,
        "expected deleted account tokens folded into unattributed_tokens: {del_data}"
    );
}

fn install_usage_stub(root: &Path) {
    let node_path = root.join("runtime/bin/node.exe");
    fs::create_dir_all(node_path.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &node_path).unwrap();
    let cli_path = root.join("script/usage/cli.mjs");
    fs::create_dir_all(cli_path.parent().unwrap()).unwrap();
    fs::write(&cli_path, "// stub").unwrap();
}

#[test]
fn v11_auto_match_fingerprint_validation_toml_roundtrip_and_credential_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Reject uppercase, wrong length, and non-hex auto_match_fingerprint
    for bad_fp in [
        "1039FE33936166CE",
        "1039fe33936166c",
        "1039fe33936166ce0",
        "1039fe33936166cg",
        "not-a-hex-digest",
    ] {
        assert!(!crate::valid_usage_fingerprint(bad_fp));
        let mut s = Settings::default();
        s.usage.accounts.push(UsageAccount {
            id: "acc-1".into(),
            label: "Account 1".into(),
            tier: "pro".into(),
            is_family_pool: false,
            share_budget_pct: 100.0,
            auto_match_fingerprint: bad_fp.into(),
            manual_weekly_pool_usd: None,
        });
        let err = s.validate(root).unwrap_err();
        assert_eq!(err.code, "CONFIG_INVALID");
        assert_eq!(err.field, "usage.accounts");
    }

    // Reject duplicate auto_match_fingerprint across accounts
    let mut s = Settings::default();
    s.usage.accounts = vec![
        UsageAccount {
            id: "acc-1".into(),
            label: "One".into(),
            tier: "pro".into(),
            is_family_pool: false,
            share_budget_pct: 100.0,
            auto_match_fingerprint: "1039fe33936166ce".into(),
            manual_weekly_pool_usd: None,
        },
        UsageAccount {
            id: "acc-2".into(),
            label: "Two".into(),
            tier: "ultra".into(),
            is_family_pool: true,
            share_budget_pct: 33.3,
            auto_match_fingerprint: "1039fe33936166ce".into(),
            manual_weekly_pool_usd: None,
        },
    ];
    let err = s.validate(root).unwrap_err();
    assert_eq!(err.code, "CONFIG_INVALID");
    assert_eq!(err.field, "usage.accounts");

    // Still strictly reject email/token/password/credential alongside auto_match_fingerprint
    for forbidden in ["email", "token", "password", "credential"] {
        let toml_text = format!(
            "[usage]\n[[usage.accounts]]\nid = 'acc1'\nlabel = 'Solo'\ntier = 'pro'\nauto_match_fingerprint = '1039fe33936166ce'\n{forbidden} = 'secret'\n"
        );
        assert_eq!(
            crate::parse(&toml_text).unwrap_err().code,
            "CONFIG_PARSE",
            "TOML must still reject {forbidden}"
        );
    }

    // TOML comment preservation on save + clear of auto_match_fingerprint
    let (d2, _) = setup_root();
    let r2 = d2.path();
    let empty_app_state = r2.join("empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _guard = TestAppStateDirGuard::new(empty_app_state);
    let cfg_path = r2.join("config.toml");
    let orig = fs::read_to_string(&cfg_path).unwrap();
    fs::write(
        &cfg_path,
        format!("# v1.1 comment keep\n{orig}\n# gui tail keep\n[gui]\nscale = 1\n"),
    )
    .unwrap();

    let saved = execute_action(
        r2,
        "SaveUsageAccount",
        json!({
            "account": {
                "id": "pro-fp",
                "label": "Pro 指纹号",
                "tier": "pro",
                "is_family_pool": false,
                "share_budget_pct": 100.0,
                "auto_match_fingerprint": "1039fe33936166ce"
            }
        }),
    );
    assert!(saved.ok, "{:?}", saved.error);
    assert_eq!(
        saved.data.unwrap()["accounts"][0]["auto_match_fingerprint"],
        "1039fe33936166ce"
    );
    let after_set = fs::read_to_string(&cfg_path).unwrap();
    assert!(after_set.contains("# v1.1 comment keep"));
    assert!(after_set.contains("# gui tail keep"));
    assert!(after_set.contains("auto_match_fingerprint"));

    // Clear fingerprint back to "" -> removes key from TOML while keeping comments
    let cleared = execute_action(
        r2,
        "SaveUsageAccount",
        json!({
            "account": {
                "id": "pro-fp",
                "label": "Pro 指纹号",
                "tier": "pro",
                "is_family_pool": false,
                "share_budget_pct": 100.0,
                "auto_match_fingerprint": ""
            }
        }),
    );
    assert!(cleared.ok, "{:?}", cleared.error);
    assert_eq!(
        cleared.data.unwrap()["accounts"][0]["auto_match_fingerprint"],
        ""
    );
    let after_clear = fs::read_to_string(&cfg_path).unwrap();
    assert!(after_clear.contains("# v1.1 comment keep"));
    assert!(after_clear.contains("# gui tail keep"));
    assert!(!after_clear.contains("auto_match_fingerprint"));
}

#[test]
fn v11_canonical_sha256_fingerprint_vectors_and_zero_plaintext_leak() {
    // Locked cross-language canonical SHA-256 test vectors (Contract §8.2)
    assert_eq!(
        compute_canonical_fingerprint(Some("Alice@Example.COM "), Some(" scope-123\n")),
        Some("1039fe33936166ce".into())
    );
    assert_eq!(
        compute_canonical_fingerprint(Some("Bob@Example.com"), Some("")),
        Some("2e0cda44b976bb4f".into())
    );
    assert_eq!(
        compute_canonical_fingerprint(Some(""), Some("scope-only")),
        Some("5432f17b3a90421d".into())
    );
    assert_eq!(compute_canonical_fingerprint(Some(""), Some("")), None);
    assert_eq!(compute_canonical_fingerprint(Some("   "), None), None);
    assert_eq!(compute_canonical_fingerprint(None, None), None);

    // Read real temp app_storage.json + credential-user-scope with UTF-8 BOM
    let dir = tempfile::tempdir().unwrap();
    let app_state = dir.path().join("Antigravity");
    fs::create_dir_all(&app_state).unwrap();
    fs::write(
        app_state.join("app_storage.json"),
        "\u{feff}{\"agy.onboarding.lastLoginUsername\":\"Alice@Example.COM \"}",
    )
    .unwrap();
    fs::write(
        app_state.join("credential-user-scope"),
        "\u{feff} scope-123\n",
    )
    .unwrap();

    let detected = detect_fingerprint_in_dir(&app_state);
    assert_eq!(detected, Some("1039fe33936166ce".into()));

    // Verify UsageLedger serialization exposes only 16-hex digest and zero plaintext
    let (root_dir, _) = setup_root();
    let _guard = TestAppStateDirGuard::new(app_state);
    let resp = execute_action(root_dir.path(), "GetUsageLedger", json!({}));
    assert!(resp.ok, "{:?}", resp.error);
    let ledger = resp.data.unwrap();
    assert_eq!(ledger["detected_fingerprint"], "1039fe33936166ce");
    assert!(ledger["detected_account_id"].is_null());
    let serialized = ledger.to_string();
    assert!(!serialized.contains("Alice@Example.COM"));
    assert!(!serialized.contains("alice@example.com"));
    assert!(!serialized.contains("scope-123"));
}

#[test]
fn v11_bind_usage_current_account_unavailable_bind_conflict_and_force_rebind() {
    let (dir, _) = setup_root();
    let root = dir.path();
    install_usage_stub(root);

    for (id, label) in [("acc-1", "主力号"), ("acc-2", "备用号")] {
        assert!(
            execute_action(
                root,
                "SaveUsageAccount",
                json!({
                    "account": {
                        "id": id,
                        "label": label,
                        "tier": "pro",
                        "is_family_pool": false,
                        "share_budget_pct": 100.0
                    }
                })
            )
            .ok
        );
    }

    // 1. Empty app state dir -> ACCOUNT_FINGERPRINT_UNAVAILABLE
    let app_state = root.join("mock_app_state");
    fs::create_dir_all(&app_state).unwrap();
    let _guard = TestAppStateDirGuard::new(app_state.clone());
    let unavail = execute_action(
        root,
        "BindUsageCurrentAccount",
        json!({"account_id": "acc-1"}),
    );
    assert!(!unavail.ok);
    assert_eq!(
        unavail.error.unwrap().code,
        "ACCOUNT_FINGERPRINT_UNAVAILABLE"
    );

    // 2. Populate login state & unclaimed draft fingerprint in usage-ledger.json
    fs::write(
        app_state.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Alice@Example.COM "}"#,
    )
    .unwrap();
    fs::write(app_state.join("credential-user-scope"), " scope-123\n").unwrap();
    let fp = "1039fe33936166ce";

    let ledger_path = root.join("data/usage/usage-ledger.json");
    let mut seed_ledger = UsageLedgerFile::default();
    seed_ledger
        .unclaimed_fingerprints
        .push(UnclaimedFingerprint {
            fp_hash: fp.into(),
            short_code: "1039fe33".into(),
            draft_id: "draft:1039fe33".into(),
            steps_count: 4,
            total_tokens: 42_000,
            first_seen_ms: 1_760_000_000_000,
            last_seen_ms: 1_760_000_060_000,
        });
    save_ledger_file(root, &ledger_path, &mut seed_ledger).unwrap();

    // 3. Clean bind to acc-1 -> binds fp, claims draft steps via stub CLI, updates detected_account_id
    let bound = execute_action(
        root,
        "BindUsageCurrentAccount",
        json!({"account_id": "acc-1"}),
    );
    assert!(bound.ok, "{:?}", bound.error);
    let data = bound.data.unwrap();
    assert_eq!(data["detected_fingerprint"], fp);
    assert_eq!(data["detected_account_id"], "acc-1");
    assert_eq!(data["accounts"][0]["auto_match_fingerprint"], fp);
    assert_eq!(data["accounts"][0]["attributed_tokens_total"], 42_000);
    assert!(
        data["unclaimed_fingerprints"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 4. SaveUsageAccount conflict on acc-2 -> ACCOUNT_FINGERPRINT_CONFLICT
    let save_conflict = execute_action(
        root,
        "SaveUsageAccount",
        json!({
            "account": {
                "id": "acc-2",
                "label": "备用号",
                "tier": "pro",
                "is_family_pool": false,
                "share_budget_pct": 100.0,
                "auto_match_fingerprint": fp
            }
        }),
    );
    assert!(!save_conflict.ok);
    assert_eq!(
        save_conflict.error.unwrap().code,
        "ACCOUNT_FINGERPRINT_CONFLICT"
    );

    // 5. BindUsageCurrentAccount on acc-2 without force -> ACCOUNT_FINGERPRINT_CONFLICT
    let bind_conflict = execute_action(
        root,
        "BindUsageCurrentAccount",
        json!({"account_id": "acc-2"}),
    );
    assert!(!bind_conflict.ok);
    assert_eq!(
        bind_conflict.error.unwrap().code,
        "ACCOUNT_FINGERPRINT_CONFLICT"
    );

    // 6. BindUsageCurrentAccount on acc-2 with force: true -> moves fp from acc-1 to acc-2
    let rebound = execute_action(
        root,
        "BindUsageCurrentAccount",
        json!({"account_id": "acc-2", "force": true}),
    );
    assert!(rebound.ok, "{:?}", rebound.error);
    let d2 = rebound.data.unwrap();
    assert_eq!(d2["detected_account_id"], "acc-2");
    assert_eq!(d2["accounts"][0]["auto_match_fingerprint"], "");
    assert_eq!(d2["accounts"][1]["auto_match_fingerprint"], fp);
}

#[test]
fn v11_assign_usage_steps_account_validation_and_cli_execution() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let empty_app_state = root.join("empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _guard = TestAppStateDirGuard::new(empty_app_state);
    install_usage_stub(root);

    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "pro-solo",
                    "label": "Pro 独享",
                    "tier": "pro",
                    "is_family_pool": false,
                    "share_budget_pct": 100.0
                }
            })
        )
        .ok
    );

    // Invalid ranges rejected before spawning CLI
    let bad_order = execute_action(
        root,
        "AssignUsageStepsAccount",
        json!({
            "session_id": "s-split",
            "start_step_idx": 10,
            "end_step_idx": 5,
            "account_id": "pro-solo"
        }),
    );
    assert!(!bad_order.ok);
    assert_eq!(bad_order.error.unwrap().code, "CONFIG_INVALID");

    let neg_start = execute_action(
        root,
        "AssignUsageStepsAccount",
        json!({
            "session_id": "s-split",
            "start_step_idx": -1,
            "end_step_idx": 5,
            "account_id": "pro-solo"
        }),
    );
    assert!(!neg_start.ok);
    assert_eq!(neg_start.error.unwrap().code, "CONFIG_INVALID");

    let missing_acc = execute_action(
        root,
        "AssignUsageStepsAccount",
        json!({
            "session_id": "s-split",
            "start_step_idx": 0,
            "end_step_idx": 5,
            "account_id": "does-not-exist"
        }),
    );
    assert!(!missing_acc.ok);
    assert_eq!(missing_acc.error.unwrap().code, "USAGE_ACCOUNT_NOT_FOUND");

    // Pre-seed whole-session override, then run step-level split -> clears whole-session override
    let ledger_path = root.join("data/usage/usage-ledger.json");
    let mut seed = UsageLedgerFile::default();
    seed.session_accounts
        .insert("s-split".into(), "unattributed".into());
    save_ledger_file(root, &ledger_path, &mut seed).unwrap();

    let ok = execute_action(
        root,
        "AssignUsageStepsAccount",
        json!({
            "session_id": "s-split",
            "start_step_idx": 2,
            "end_step_idx": 6,
            "account_id": "pro-solo"
        }),
    );
    assert!(ok.ok, "{:?}", ok.error);
    assert_eq!(
        ok.data.unwrap()["accounts"][0]["attributed_tokens_total"],
        65_000
    );

    let after = load_ledger_file(root, &ledger_path).unwrap();
    assert!(!after.session_accounts.contains_key("s-split"));
}

#[test]
fn v11_batch_assign_usage_account_validation_and_cli_execution() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let empty_app_state = root.join("empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _guard = TestAppStateDirGuard::new(empty_app_state);
    install_usage_stub(root);

    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "pro-solo",
                    "label": "Pro 独享",
                    "tier": "pro",
                    "is_family_pool": false,
                    "share_budget_pct": 100.0
                }
            })
        )
        .ok
    );

    // Reject empty filters
    let no_filter = execute_action(
        root,
        "BatchAssignUsageAccount",
        json!({"account_id": "pro-solo"}),
    );
    assert!(!no_filter.ok);
    assert_eq!(no_filter.error.unwrap().code, "CONFIG_INVALID");

    // Reject inverted time range
    let bad_time = execute_action(
        root,
        "BatchAssignUsageAccount",
        json!({
            "account_id": "pro-solo",
            "from_ms": 2000,
            "to_ms": 1000
        }),
    );
    assert!(!bad_time.ok);
    assert_eq!(bad_time.error.unwrap().code, "CONFIG_INVALID");

    // Valid batch assign with project_id filter
    let ok = execute_action(
        root,
        "BatchAssignUsageAccount",
        json!({
            "account_id": "pro-solo",
            "project_id": "proj-alpha",
            "only_unattributed": true
        }),
    );
    assert!(ok.ok, "{:?}", ok.error);
    let data = ok.data.unwrap();
    assert_eq!(data["updated_sessions"], 2);
    assert_eq!(data["updated_steps"], 7);
    assert_eq!(
        data["ledger"]["accounts"][0]["attributed_tokens_total"],
        90_000
    );
}

#[test]
fn v11_save_usage_session_annotation_and_dashboard_lifecycle_validation() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let empty_app_state = root.join("empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _guard = TestAppStateDirGuard::new(empty_app_state);
    install_usage_stub(root);

    // Reject > 16 tags
    let too_many_tags: Vec<String> = (0..17).map(|i| format!("t{i}")).collect();
    let err_count = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({"session_id": "s-1", "tags": too_many_tags}),
    );
    assert!(!err_count.ok);
    assert_eq!(err_count.error.unwrap().code, "CONFIG_INVALID");

    // Reject > 32 char tag
    let err_tag_len = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({"session_id": "s-1", "tags": ["a".repeat(33)]}),
    );
    assert!(!err_tag_len.ok);
    assert_eq!(err_tag_len.error.unwrap().code, "CONFIG_INVALID");

    // Reject empty/whitespace tag
    let err_empty_tag = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({"session_id": "s-1", "tags": ["   "]}),
    );
    assert!(!err_empty_tag.ok);
    assert_eq!(err_empty_tag.error.unwrap().code, "CONFIG_INVALID");

    // Reject > 500 char note
    let err_note_len = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({"session_id": "s-1", "note": "x".repeat(501)}),
    );
    assert!(!err_note_len.ok);
    assert_eq!(err_note_len.error.unwrap().code, "CONFIG_INVALID");

    // Valid annotation patch succeeds (allowing multiline note with \n)
    let ok = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({
            "session_id": "s-1",
            "tags": [" v11 ", "important"],
            "note": "line1\nline2",
            "pinned": true,
            "exclude_from_totals": true
        }),
    );
    assert!(ok.ok, "{:?}", ok.error);
    let data = ok.data.unwrap();
    assert_eq!(data["session_id"], "s-1");
    assert_eq!(data["annotation"]["pinned"], true);
    assert_eq!(data["annotation"]["exclude_from_totals"], true);

    // Dashboard lifecycle_state filter validation
    let bad_state = execute_action(
        root,
        "GetUsageDashboard",
        json!({"lifecycle_state": "nonexistent"}),
    );
    assert!(!bad_state.ok);
    assert_eq!(bad_state.error.unwrap().code, "CONFIG_INVALID");

    for valid_state in [
        "all",
        "active",
        "idle",
        "killed",
        "archived_by_host",
        "deleted_by_host",
    ] {
        let resp = execute_action(
            root,
            "GetUsageDashboard",
            json!({
                "lifecycle_state": valid_state,
                "tag": "v11",
                "include_excluded": true
            }),
        );
        assert!(resp.ok, "lifecycle_state={valid_state}: {:?}", resp.error);
    }

    // Partial patch (only pinned: false) must NOT serialize omitted fields as JSON null (P0 fix)
    let partial = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({"session_id": "s-1", "pinned": false}),
    );
    assert!(partial.ok, "{:?}", partial.error);

    // Explicit cascade_subagents: true accepted; unknown fields still denied via INPUT_JSON
    let cascaded = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({"session_id": "s-1", "exclude_from_totals": true, "cascade_subagents": true}),
    );
    assert!(cascaded.ok, "{:?}", cascaded.error);
    let bad_extra = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({"session_id": "s-1", "pinned": true, "unknown_key": 1}),
    );
    assert!(!bad_extra.ok);
    assert_eq!(bad_extra.error.unwrap().code, "INPUT_JSON");
}

#[test]
fn v11_cascade_subagents_payload_and_deferred_claim_warning_contract() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let app_state = root.join("mock_app_state");
    fs::create_dir_all(&app_state).unwrap();
    fs::write(
        app_state.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Alice@Example.COM "}"#,
    )
    .unwrap();
    fs::write(app_state.join("credential-user-scope"), " scope-123\n").unwrap();
    let _guard = TestAppStateDirGuard::new(app_state);
    install_usage_stub(root);

    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "pro-solo",
                    "label": "Pro 独享",
                    "tier": "pro",
                    "is_family_pool": false,
                    "share_budget_pct": 100.0
                }
            })
        )
        .ok
    );

    // AssignUsageSessionAccount with omitted cascade_subagents defaults to true and records cascaded child IDs
    let assign_default = execute_action(
        root,
        "AssignUsageSessionAccount",
        json!({"session_id": "s-parent", "account_id": "pro-solo"}),
    );
    assert!(assign_default.ok, "{:?}", assign_default.error);
    let ledger_path = root.join("data/usage/usage-ledger.json");
    let after_default = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(
        after_default
            .session_accounts
            .get("s-parent")
            .map(String::as_str),
        Some("pro-solo")
    );
    assert_eq!(
        after_default
            .session_accounts
            .get("s-parent-child")
            .map(String::as_str),
        Some("pro-solo")
    );

    // Explicit cascade_subagents: false updates only parent in usage-ledger.json
    let assign_no_cascade = execute_action(
        root,
        "AssignUsageSessionAccount",
        json!({"session_id": "s-parent", "account_id": "unattributed", "cascade_subagents": false}),
    );
    assert!(assign_no_cascade.ok, "{:?}", assign_no_cascade.error);
    let after_no_cascade = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(
        after_no_cascade
            .session_accounts
            .get("s-parent")
            .map(String::as_str),
        Some("unattributed")
    );
    assert_eq!(
        after_no_cascade
            .session_accounts
            .get("s-parent-child")
            .map(String::as_str),
        Some("pro-solo")
    );

    // Unknown field on AssignUsageSessionAccount still rejected with INPUT_JSON
    let bad_assign = execute_action(
        root,
        "AssignUsageSessionAccount",
        json!({"session_id": "s-parent", "account_id": "pro-solo", "extra": true}),
    );
    assert!(!bad_assign.ok);
    assert_eq!(bad_assign.error.unwrap().code, "INPUT_JSON");

    // When claim-fingerprint fails, BindUsageCurrentAccount still commits config.toml AND surfaces USAGE_CLAIM_DEFERRED warning (P1 fix)
    fs::write(root.join(".test-node-fail"), b"1").unwrap();
    let bind_warn = execute_action(
        root,
        "BindUsageCurrentAccount",
        json!({"account_id": "pro-solo"}),
    );
    assert!(bind_warn.ok, "{:?}", bind_warn.error);
    let warnings = bind_warn.status.unwrap()["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        warnings.iter().any(|w| w["code"] == "USAGE_CLAIM_DEFERRED"),
        "expected USAGE_CLAIM_DEFERRED warning in status.warnings: {warnings:?}"
    );
    let _ = fs::remove_file(root.join(".test-node-fail"));
}

#[test]
fn v11_real_node_cli_full_e2e_soft_archive_fingerprint_segments_annotations_and_export() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("settings crate parent is workspace root");
    let real_node = find_test_node_exe(workspace_root);
    let real_usage_dir = workspace_root.join("script/usage");
    assert!(
        real_node.is_file(),
        "missing workspace runtime/bin/node.exe at {}",
        real_node.display()
    );
    assert!(
        real_usage_dir.join("cli.mjs").is_file(),
        "missing workspace script/usage/cli.mjs"
    );

    let (dir, _) = setup_root();
    let root = dir.path();

    // Install real runtime/bin/node.exe and copy all script/usage/*.mjs into isolated temp root
    let dst_node = root.join("runtime/bin/node.exe");
    fs::create_dir_all(dst_node.parent().unwrap()).unwrap();
    fs::hard_link(&real_node, &dst_node)
        .or_else(|_| fs::copy(&real_node, &dst_node).map(|_| ()))
        .expect("install real node.exe");
    let dst_usage_dir = root.join("script/usage");
    fs::create_dir_all(&dst_usage_dir).unwrap();
    for entry in fs::read_dir(&real_usage_dir).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        if src.is_file()
            && src
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mjs"))
        {
            fs::copy(&src, dst_usage_dir.join(entry.file_name())).unwrap();
        }
    }

    let conv_dir = root.join("test_host/conversations");
    let brain_dir = root.join("test_host/brain");
    let summaries_db = root.join("test_host/conversation_summaries.db");
    fs::create_dir_all(&conv_dir).unwrap();
    fs::create_dir_all(&brain_dir).unwrap();

    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.conversations_dir", "value": conv_dir.to_string_lossy()})
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.brain_dir", "value": brain_dir.to_string_lossy()})
        )
        .ok
    );

    // Helper script to synthesize multi-step conversation DBs, transcripts, and conversation_summaries.db
    let helper_script = root.join("test_host/make_v11_fixture.mjs");
    fs::write(
        &helper_script,
        r##"
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';

function encodeVarint(value) {
  let n = BigInt(value);
  if (n < 0n) n = BigInt.asUintN(64, n);
  const bytes = [];
  while (n >= 0x80n) {
    bytes.push(Number((n & 0x7fn) | 0x80n));
    n >>= 7n;
  }
  bytes.push(Number(n));
  return Buffer.from(bytes);
}
function encodeVarintField(fieldNum, value) {
  return Buffer.concat([encodeVarint((BigInt(fieldNum) << 3n) | 0n), encodeVarint(value)]);
}
function encodeBytesField(fieldNum, buf) {
  const payload = Buffer.isBuffer(buf) ? buf : Buffer.from(String(buf), 'utf8');
  return Buffer.concat([encodeVarint((BigInt(fieldNum) << 3n) | 2n), encodeVarint(payload.length), payload]);
}
function encodeDuration(ms) {
  const secs = Math.floor(ms / 1000);
  const nanos = Math.round((ms % 1000) * 1_000_000);
  const parts = [];
  if (secs > 0) parts.push(encodeVarintField(1, secs));
  if (nanos > 0) parts.push(encodeVarintField(2, nanos));
  return Buffer.concat(parts);
}
function encodeTimestamp(tsMs) {
  const secs = Math.floor(tsMs / 1000);
  const nanos = Math.round((tsMs % 1000) * 1_000_000);
  const parts = [encodeVarintField(1, secs)];
  if (nanos > 0) parts.push(encodeVarintField(2, nanos));
  return Buffer.concat(parts);
}

const spec = JSON.parse(process.argv[2]);
if (spec.kind === 'summaries') {
  fs.mkdirSync(path.dirname(spec.dbPath), { recursive: true });
  const db = new DatabaseSync(spec.dbPath);
  try {
    db.exec(`
      CREATE TABLE IF NOT EXISTS conversation_summaries (
        conversation_id TEXT PRIMARY KEY,
        title TEXT,
        workspace_uris TEXT,
        agent_name TEXT,
        parent_conversation_id TEXT,
        nesting_depth INTEGER,
        step_count INTEGER,
        last_modified_time INTEGER,
        project_id TEXT
      );
    `);
    const stmt = db.prepare(`
      INSERT OR REPLACE INTO conversation_summaries
      (conversation_id, title, workspace_uris, agent_name, parent_conversation_id, nesting_depth, step_count, last_modified_time, project_id)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
    `);
    for (const r of spec.rows) {
      stmt.run(
        r.conversation_id,
        r.title || '',
        r.workspace_uris || '',
        r.agent_name || '',
        r.parent_conversation_id ?? null,
        r.nesting_depth ?? 0,
        r.step_count ?? 1,
        r.last_modified_time ?? Date.now(),
        r.project_id || ''
      );
    }
  } finally {
    db.close();
  }
  process.exit(0);
}

fs.mkdirSync(path.dirname(spec.dbPath), { recursive: true });
const db = new DatabaseSync(spec.dbPath);
try {
  db.exec(`
    CREATE TABLE IF NOT EXISTS steps (
      idx INTEGER PRIMARY KEY,
      step_type INTEGER NOT NULL,
      status INTEGER NOT NULL,
      metadata BLOB,
      step_payload BLOB
    );
    CREATE TABLE IF NOT EXISTS gen_metadata (
      idx INTEGER PRIMARY KEY,
      data BLOB
    );
  `);
  const insGen = db.prepare('INSERT OR REPLACE INTO gen_metadata (idx, data) VALUES (?, ?)');
  const insStep = db.prepare('INSERT OR REPLACE INTO steps (idx, step_type, status, metadata, step_payload) VALUES (?, ?, ?, ?, ?)');
  for (const s of spec.steps) {
    const usageBuf = Buffer.concat([
      encodeVarintField(1, 1),
      encodeVarintField(2, s.freshInput),
      encodeVarintField(3, s.visibleOutput + s.thinking),
      encodeVarintField(4, s.cacheWrite),
      encodeVarintField(5, s.cacheRead),
      encodeVarintField(9, s.thinking),
      encodeVarintField(10, s.visibleOutput),
    ]);
    const genInner = Buffer.concat([
      encodeBytesField(4, usageBuf),
      encodeBytesField(11, encodeDuration(500)),
      encodeBytesField(12, encodeDuration(2500)),
      encodeBytesField(19, s.model),
      encodeBytesField(21, s.model),
    ]);
    const genBlob = encodeBytesField(1, genInner);
    const metaBlob = Buffer.concat([
      encodeBytesField(1, encodeTimestamp(s.tsMs)),
      encodeBytesField(20, encodeVarintField(3, s.genIdx)),
    ]);
    const payloadBlob = encodeBytesField(20, encodeBytesField(1, 'ok'));
    insGen.run(s.genIdx, genBlob);
    insStep.run(s.stepIdx, 15, 3, metaBlob, payloadBlob);
  }
} finally {
  db.close();
}
if (typeof spec.mtimeMs === 'number') {
  const dt = new Date(spec.mtimeMs);
  fs.utimesSync(spec.dbPath, dt, dt);
}
const transcriptPath = path.join(spec.brainDir, spec.sessionId, '.system_generated', 'logs', 'transcript.jsonl');
fs.mkdirSync(path.dirname(transcriptPath), { recursive: true });
const lines = [];
for (const s of spec.steps) {
  lines.push(JSON.stringify({
    step_index: s.stepIdx - 1,
    source: 'USER_EXPLICIT',
    type: 'USER_INPUT',
    created_at: new Date(s.tsMs - 2000).toISOString(),
    content: 'User prompt for step ' + s.stepIdx,
  }));
  lines.push(JSON.stringify({
    step_index: s.stepIdx,
    type: 'PLANNER_RESPONSE',
    status: 'DONE',
    created_at: new Date(s.tsMs).toISOString(),
    model: s.model,
    input_tokens: s.freshInput,
    cache_write_tokens: s.cacheWrite,
    cache_read_tokens: s.cacheRead,
    output_tokens: s.visibleOutput,
    thinking_tokens: s.thinking,
  }));
}
fs.writeFileSync(transcriptPath, lines.join('\n') + '\n', 'utf8');
"##,
    )
    .unwrap();

    let run_fixture = |spec: Value| {
        let out = Command::new(&dst_node)
            .args([
                "--no-warnings",
                &helper_script.to_string_lossy(),
                &spec.to_string(),
            ])
            .creation_flags(0x0800_0000)
            .output()
            .expect("run v11 fixture node script");
        assert!(
            out.status.success(),
            "v11 fixture script failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let s_hist = "aaaa1111-1111-4111-8111-111111111111";
    let s_multi = "bbbb2222-2222-4222-8222-222222222222";
    let s_child = "cccc3333-3333-4333-8333-333333333333";
    let t0 = io::now_ms();

    let app_state_empty = root.join("app_state_empty");
    let app_state_alice = root.join("app_state_alice");
    let app_state_bob = root.join("app_state_bob");
    fs::create_dir_all(&app_state_empty).unwrap();
    fs::create_dir_all(&app_state_alice).unwrap();
    fs::create_dir_all(&app_state_bob).unwrap();
    fs::write(
        app_state_alice.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Alice@Example.COM "}"#,
    )
    .unwrap();
    fs::write(
        app_state_alice.join("credential-user-scope"),
        " scope-123\n",
    )
    .unwrap();
    fs::write(
        app_state_bob.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Bob@Example.com"}"#,
    )
    .unwrap();

    // 1. Cold initial scan of historical session s_hist -> unattributed, short_code, project_id/project_label
    let s_hist_tokens = 10_000 + 2_000 + 20_000 + 3_000 + 1_000;
    run_fixture(json!({
        "kind": "summaries",
        "dbPath": summaries_db.to_string_lossy(),
        "rows": [{
            "conversation_id": s_hist,
            "title": "Historical Task",
            "workspace_uris": "[\"file:///e:/DEV/demo-proj\"]",
            "project_id": "proj-demo",
            "last_modified_time": t0 - 120_000
        }]
    }));
    run_fixture(json!({
        "kind": "session",
        "dbPath": conv_dir.join(format!("{s_hist}.db")).to_string_lossy(),
        "brainDir": brain_dir.to_string_lossy(),
        "sessionId": s_hist,
        "mtimeMs": t0 - 120_000,
        "steps": [{
            "stepIdx": 2,
            "genIdx": 0,
            "tsMs": t0 - 120_000,
            "model": "claude-sonnet-4-5",
            "freshInput": 10_000,
            "cacheWrite": 2_000,
            "cacheRead": 20_000,
            "visibleOutput": 3_000,
            "thinking": 1_000
        }]
    }));

    {
        let _guard = TestAppStateDirGuard::new(app_state_empty.clone());
        let d0 = execute_action(root, "GetUsageDashboard", json!({"range": "all"}))
            .data
            .unwrap();
        let sess0 = &d0["sessions"][0];
        assert_eq!(sess0["session_id"], s_hist);
        assert_eq!(sess0["account_id"], "unattributed");
        assert_eq!(sess0["short_code"], "aaaa1111");
        assert_eq!(sess0["project_id"], "proj-demo");
        assert_eq!(sess0["project_label"], "demo-proj");
        assert_eq!(sess0["total_tokens"], s_hist_tokens);
    }

    // 2. Switch to Alice app state -> Rust GetUsageLedger and Node GetUsageDashboard agree on exact fpA
    let fp_a = "1039fe33936166ce";
    let fp_b = "2e0cda44b976bb4f";
    let step2_tokens: u64 = 20_000 + 4_000 + 30_000 + 5_000 + 1_000;
    let step4_tokens: u64 = 15_000 + 3_000 + 25_000 + 4_000 + 2_000;
    let child_tokens: u64 = 8_000 + 1_000 + 10_000 + 2_000 + 500;
    let t1: u64;
    {
        let _guard_alice = TestAppStateDirGuard::new(app_state_alice.clone());
        let r_ledger = execute_action(root, "GetUsageLedger", json!({}));
        assert!(r_ledger.ok, "{:?}", r_ledger.error);
        assert_eq!(r_ledger.data.unwrap()["detected_fingerprint"], fp_a);

        let r_dash = execute_action(root, "GetUsageDashboard", json!({"range": "all"}));
        assert!(r_dash.ok, "{:?}", r_dash.error);
        assert_eq!(r_dash.data.unwrap()["ledger"]["detected_fingerprint"], fp_a);

        // Save acc-a and bind fpA via BindUsageCurrentAccount
        assert!(
            execute_action(
                root,
                "SaveUsageAccount",
                json!({
                    "account": {
                        "id": "acc-a",
                        "label": "Alice 号",
                        "tier": "pro",
                        "is_family_pool": false,
                        "share_budget_pct": 100.0
                    }
                })
            )
            .ok
        );
        let r_bind_a = execute_action(
            root,
            "BindUsageCurrentAccount",
            json!({"account_id": "acc-a"}),
        );
        assert!(r_bind_a.ok, "{:?}", r_bind_a.error);
        assert_eq!(r_bind_a.data.unwrap()["detected_account_id"], "acc-a");

        // 3a. Create multi-step parent s_multi (Step 2) + child subagent s_child (Step 2) under fpA -> auto-attributed acc-a
        thread::sleep(Duration::from_millis(30));
        t1 = io::now_ms();
        run_fixture(json!({
            "kind": "summaries",
            "dbPath": summaries_db.to_string_lossy(),
            "rows": [
                {
                    "conversation_id": s_hist,
                    "title": "Historical Task",
                    "workspace_uris": "[\"file:///e:/DEV/demo-proj\"]",
                    "project_id": "proj-demo",
                    "last_modified_time": t0 - 120_000
                },
                {
                    "conversation_id": s_multi,
                    "title": "Parent Task",
                    "workspace_uris": "[\"file:///c:/tmp/workspace/antigravity\"]",
                    "project_id": "proj-ag",
                    "last_modified_time": t1
                },
                {
                    "conversation_id": s_child,
                    "title": "Child Subagent",
                    "workspace_uris": "[\"file:///c:/tmp/workspace/antigravity\"]",
                    "project_id": "proj-ag",
                    "parent_conversation_id": s_multi,
                    "nesting_depth": 1,
                    "last_modified_time": t1 + 100
                }
            ]
        }));
        run_fixture(json!({
            "kind": "session",
            "dbPath": conv_dir.join(format!("{s_multi}.db")).to_string_lossy(),
            "brainDir": brain_dir.to_string_lossy(),
            "sessionId": s_multi,
            "steps": [{
                "stepIdx": 2,
                "genIdx": 0,
                "tsMs": t1,
                "model": "claude-sonnet-4-5",
                "freshInput": 20_000,
                "cacheWrite": 4_000,
                "cacheRead": 30_000,
                "visibleOutput": 5_000,
                "thinking": 1_000
            }]
        }));
        run_fixture(json!({
            "kind": "session",
            "dbPath": conv_dir.join(format!("{s_child}.db")).to_string_lossy(),
            "brainDir": brain_dir.to_string_lossy(),
            "sessionId": s_child,
            "steps": [{
                "stepIdx": 2,
                "genIdx": 0,
                "tsMs": t1 + 100,
                "model": "claude-sonnet-4-5",
                "freshInput": 8_000,
                "cacheWrite": 1_000,
                "cacheRead": 10_000,
                "visibleOutput": 2_000,
                "thinking": 500
            }]
        }));
        let d_a = execute_action(
            root,
            "GetUsageDashboard",
            json!({"range": "all", "force_refresh": true}),
        )
        .data
        .unwrap();
        let multi_row = d_a["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["session_id"] == s_multi)
            .unwrap();
        assert_eq!(multi_row["account_id"], "acc-a");
    }

    // 3b. Switch to unbound Bob (fpB) and append Step 4 to s_multi -> draft:2e0cda44 in unclaimed_fingerprints
    {
        let _guard_bob = TestAppStateDirGuard::new(app_state_bob.clone());
        thread::sleep(Duration::from_millis(30));
        let t2 = io::now_ms();
        run_fixture(json!({
            "kind": "session",
            "dbPath": conv_dir.join(format!("{s_multi}.db")).to_string_lossy(),
            "brainDir": brain_dir.to_string_lossy(),
            "sessionId": s_multi,
            "steps": [
                {
                    "stepIdx": 2,
                    "genIdx": 0,
                    "tsMs": t1,
                    "model": "claude-sonnet-4-5",
                    "freshInput": 20_000,
                    "cacheWrite": 4_000,
                    "cacheRead": 30_000,
                    "visibleOutput": 5_000,
                    "thinking": 1_000
                },
                {
                    "stepIdx": 4,
                    "genIdx": 1,
                    "tsMs": t2,
                    "model": "claude-sonnet-4-5",
                    "freshInput": 15_000,
                    "cacheWrite": 3_000,
                    "cacheRead": 25_000,
                    "visibleOutput": 4_000,
                    "thinking": 2_000
                }
            ]
        }));
        let d_draft = execute_action(
            root,
            "GetUsageDashboard",
            json!({"range": "all", "force_refresh": true}),
        );
        assert!(d_draft.ok, "{:?}", d_draft.error);
        let l_unclaimed = execute_action(root, "GetUsageLedger", json!({}))
            .data
            .unwrap();
        let unclaimed = l_unclaimed["unclaimed_fingerprints"].as_array().unwrap();
        assert!(
            unclaimed
                .iter()
                .any(|u| u["fp_hash"] == fp_b && u["draft_id"] == "draft:2e0cda44"),
            "expected draft:2e0cda44 in unclaimed_fingerprints: {unclaimed:?}"
        );

        // Save acc-b and BindUsageCurrentAccount -> claims draft:2e0cda44
        assert!(
            execute_action(
                root,
                "SaveUsageAccount",
                json!({
                    "account": {
                        "id": "acc-b",
                        "label": "Bob 号",
                        "tier": "ultra",
                        "is_family_pool": false,
                        "share_budget_pct": 100.0
                    }
                })
            )
            .ok
        );
        let r_bind_b = execute_action(
            root,
            "BindUsageCurrentAccount",
            json!({"account_id": "acc-b"}),
        );
        assert!(r_bind_b.ok, "{:?}", r_bind_b.error);
        let bind_b_data = r_bind_b.data.unwrap();
        assert_eq!(bind_b_data["detected_account_id"], "acc-b");
        assert!(
            bind_b_data["unclaimed_fingerprints"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    // Now use empty app state guard for deterministic remaining steps
    let _guard_rest = TestAppStateDirGuard::new(app_state_empty);

    // Check GetUsageSession(s_multi): 2 account_segments (acc-a then acc-b), step_series len 2, lifecycle_events, parent+child rollup
    let parent_own_tokens = step2_tokens + step4_tokens;
    let sess_multi = execute_action(root, "GetUsageSession", json!({"session_id": s_multi}))
        .data
        .unwrap();
    let segments = sess_multi["account_segments"].as_array().unwrap();
    assert_eq!(
        segments.len(),
        2,
        "expected 2 account_segments on s_multi: {segments:?}"
    );
    assert_eq!(segments[0]["account_id"], "acc-a");
    assert_eq!(segments[1]["account_id"], "acc-b");
    assert_eq!(sess_multi["step_series"].as_array().unwrap().len(), 2);
    assert!(
        !sess_multi["lifecycle_events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(sess_multi["total_tokens"], parent_own_tokens);
    assert_eq!(
        sess_multi["rollup_total_tokens"],
        parent_own_tokens + child_tokens
    );

    let dash_rollup = execute_action(root, "GetUsageDashboard", json!({"range": "all"}))
        .data
        .unwrap();
    // KPI total_tokens MUST NOT double-count child subagent
    assert_eq!(
        dash_rollup["kpis"]["total_tokens"],
        s_hist_tokens + parent_own_tokens + child_tokens
    );
    let dash_parent = dash_rollup["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == s_multi)
        .unwrap();
    let dash_child = dash_rollup["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == s_child)
        .unwrap();
    assert_eq!(
        dash_parent["rollup_total_tokens"],
        parent_own_tokens + child_tokens
    );
    let parent_cost = dash_parent["cost_usd_est"].as_f64().unwrap();
    let child_cost = dash_child["cost_usd_est"].as_f64().unwrap();
    let rollup_cost = dash_parent["rollup_cost_usd_est"].as_f64().unwrap();
    assert!(
        (rollup_cost - (parent_cost + child_cost)).abs() < 1e-4,
        "rollup_cost_usd_est ({rollup_cost}) should equal parent ({parent_cost}) + child ({child_cost})"
    );

    // AssignUsageStepsAccount(s_multi, 4, 4, "acc-a") -> re-tags step 4 to acc-a
    let r_retag = execute_action(
        root,
        "AssignUsageStepsAccount",
        json!({
            "session_id": s_multi,
            "start_step_idx": 4,
            "end_step_idx": 4,
            "account_id": "acc-a"
        }),
    );
    assert!(r_retag.ok, "{:?}", r_retag.error);
    let sess_after_retag = execute_action(root, "GetUsageSession", json!({"session_id": s_multi}))
        .data
        .unwrap();
    assert_eq!(
        sess_after_retag["account_segments"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        sess_after_retag["account_segments"][0]["account_id"],
        "acc-a"
    );

    // AssignUsageSessionAccount cascade_subagents: default true cascades to child; explicit false affects parent only
    let r_casc_on = execute_action(
        root,
        "AssignUsageSessionAccount",
        json!({"session_id": s_multi, "account_id": "acc-b"}),
    );
    assert!(r_casc_on.ok, "{:?}", r_casc_on.error);
    let child_after_casc = execute_action(root, "GetUsageSession", json!({"session_id": s_child}))
        .data
        .unwrap();
    assert_eq!(child_after_casc["account_id"], "acc-b");

    let r_casc_off = execute_action(
        root,
        "AssignUsageSessionAccount",
        json!({"session_id": s_multi, "account_id": "acc-a", "cascade_subagents": false}),
    );
    assert!(r_casc_off.ok, "{:?}", r_casc_off.error);
    let parent_after_off = execute_action(root, "GetUsageSession", json!({"session_id": s_multi}))
        .data
        .unwrap();
    let child_after_off = execute_action(root, "GetUsageSession", json!({"session_id": s_child}))
        .data
        .unwrap();
    assert_eq!(parent_after_off["account_id"], "acc-a");
    assert_eq!(child_after_off["account_id"], "acc-b");

    // BatchAssignUsageAccount(workspace: "demo-proj", only_unattributed: true) -> assigns s_hist without touching s_multi
    let r_batch = execute_action(
        root,
        "BatchAssignUsageAccount",
        json!({
            "account_id": "acc-b",
            "workspace": "demo-proj",
            "only_unattributed": true
        }),
    );
    assert!(r_batch.ok, "{:?}", r_batch.error);
    assert_eq!(r_batch.data.unwrap()["updated_sessions"], 1);
    let hist_after_batch = execute_action(root, "GetUsageSession", json!({"session_id": s_hist}))
        .data
        .unwrap();
    let multi_after_batch = execute_action(root, "GetUsageSession", json!({"session_id": s_multi}))
        .data
        .unwrap();
    assert_eq!(hist_after_batch["account_id"], "acc-b");
    assert_eq!(multi_after_batch["account_id"], "acc-a");

    // 4. SaveUsageSessionAnnotation partial patch (P0 fix): 2nd call only sets pinned: false, must preserve tags/note/exclude_from_totals
    let r_ann1 = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({
            "session_id": s_hist,
            "tags": ["release"],
            "note": "PRIVATE_NOTE_XYZ",
            "pinned": true,
            "exclude_from_totals": true
        }),
    );
    assert!(r_ann1.ok, "{:?}", r_ann1.error);
    let r_ann2 = execute_action(
        root,
        "SaveUsageSessionAnnotation",
        json!({
            "session_id": s_hist,
            "pinned": false
        }),
    );
    assert!(r_ann2.ok, "{:?}", r_ann2.error);
    let ann2 = &r_ann2.data.unwrap()["annotation"];
    assert_eq!(ann2["tags"], json!(["release"]));
    assert_eq!(ann2["note"], "PRIVATE_NOTE_XYZ");
    assert_eq!(ann2["pinned"], false);
    assert_eq!(ann2["exclude_from_totals"], true);

    // Dashboard excludes s_hist from KPIs & default sessions list; include_excluded: true lists it
    let d_excl = execute_action(root, "GetUsageDashboard", json!({"range": "all"}))
        .data
        .unwrap();
    assert_eq!(
        d_excl["kpis"]["total_tokens"],
        parent_own_tokens + child_tokens
    );
    assert!(
        !d_excl["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["session_id"] == s_hist)
    );
    let d_incl = execute_action(
        root,
        "GetUsageDashboard",
        json!({"range": "all", "include_excluded": true}),
    )
    .data
    .unwrap();
    assert!(
        d_incl["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["session_id"] == s_hist)
    );

    // SaveUsageSessionAnnotation cascade_subagents: true cascades ONLY exclude_from_totals without overwriting child's note/tags/pinned
    assert!(
        execute_action(
            root,
            "SaveUsageSessionAnnotation",
            json!({
                "session_id": s_child,
                "tags": ["child-tag"],
                "note": "CHILD_NOTE",
                "pinned": true
            })
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "SaveUsageSessionAnnotation",
            json!({
                "session_id": s_multi,
                "tags": ["parent-tag"],
                "note": "PARENT_NOTE",
                "exclude_from_totals": true,
                "cascade_subagents": true
            })
        )
        .ok
    );
    let child_after_ann_casc =
        execute_action(root, "GetUsageSession", json!({"session_id": s_child}))
            .data
            .unwrap();
    assert_eq!(
        child_after_ann_casc["annotation"]["exclude_from_totals"],
        true
    );
    assert_eq!(child_after_ann_casc["annotation"]["note"], "CHILD_NOTE");
    assert_eq!(
        child_after_ann_casc["annotation"]["tags"],
        json!(["child-tag"])
    );
    assert_eq!(child_after_ann_casc["annotation"]["pinned"], true);

    // Re-include s_multi + s_child in totals for export and delete-account checks
    assert!(
        execute_action(
            root,
            "SaveUsageSessionAnnotation",
            json!({
                "session_id": s_multi,
                "exclude_from_totals": false,
                "cascade_subagents": true
            })
        )
        .ok
    );

    // ExportUsage (JSON & CSV): includes account_segments/lifecycle_state/tags and ZERO private notes or emails
    let r_exp_json = execute_action(
        root,
        "ExportUsage",
        json!({
            "format": "json",
            "range": "all",
            "output_path": "data/usage/exports/v11.json"
        }),
    );
    assert!(r_exp_json.ok, "{:?}", r_exp_json.error);
    let exp_json = fs::read_to_string(root.join("data/usage/exports/v11.json")).unwrap();
    assert!(exp_json.contains("\"account_segments\""));
    assert!(exp_json.contains("\"lifecycle_state\""));
    assert!(exp_json.contains("\"tags\""));
    for secret in [
        "PRIVATE_NOTE_XYZ",
        "PARENT_NOTE",
        "CHILD_NOTE",
        "Alice@Example.COM",
        "alice@example.com",
        "Bob@Example.com",
        "bob@example.com",
    ] {
        assert!(!exp_json.contains(secret), "JSON export leaked {secret}");
    }

    let r_exp_csv = execute_action(
        root,
        "ExportUsage",
        json!({
            "format": "csv",
            "range": "all",
            "output_path": "exports/v11.csv"
        }),
    );
    assert!(r_exp_csv.ok, "{:?}", r_exp_csv.error);
    let exp_csv = fs::read_to_string(root.join("exports/v11.csv")).unwrap();
    assert!(exp_csv.contains("lifecycle_state"));
    assert!(exp_csv.contains("tags"));
    for secret in [
        "PRIVATE_NOTE_XYZ",
        "PARENT_NOTE",
        "CHILD_NOTE",
        "Alice@Example.COM",
        "Bob@Example.com",
    ] {
        assert!(!exp_csv.contains(secret), "CSV export leaked {secret}");
    }

    // 5. Soft archive on host deletion + RebuildUsageIndex preserves archived session, annotations, and events
    fs::remove_file(conv_dir.join(format!("{s_hist}.db"))).unwrap();
    let d_deleted = execute_action(
        root,
        "GetUsageDashboard",
        json!({"range": "all", "include_excluded": true, "force_refresh": true}),
    )
    .data
    .unwrap();
    let hist_del_row = d_deleted["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == s_hist)
        .expect("deleted host session must remain soft-archived");
    assert_eq!(hist_del_row["source_present"], false);
    assert_eq!(hist_del_row["lifecycle_state"], "deleted_by_host");
    assert_eq!(hist_del_row["total_tokens"], s_hist_tokens);

    let r_reb = execute_action(root, "RebuildUsageIndex", json!({}));
    assert!(r_reb.ok, "{:?}", r_reb.error);
    let reb_data = r_reb.data.unwrap();
    assert_eq!(reb_data["preserved_archived"], 1);
    let hist_after_reb = execute_action(root, "GetUsageSession", json!({"session_id": s_hist}))
        .data
        .unwrap();
    assert_eq!(hist_after_reb["source_present"], false);
    assert_eq!(hist_after_reb["lifecycle_state"], "deleted_by_host");
    assert_eq!(hist_after_reb["total_tokens"], s_hist_tokens);
    assert_eq!(hist_after_reb["annotation"]["tags"], json!(["release"]));
    assert_eq!(hist_after_reb["annotation"]["note"], "PRIVATE_NOTE_XYZ");
    assert!(
        hist_after_reb["lifecycle_events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event_type"] == "deleted_by_host")
    );

    // 6. DeleteUsageAccount("acc-a") immediately orphans SQLite ledger_steps; re-creating acc-a must NOT resurrect tokens (P1 fix)
    let r_del_a = execute_action(root, "DeleteUsageAccount", json!({"account_id": "acc-a"}));
    assert!(r_del_a.ok, "{:?}", r_del_a.error);
    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "acc-a",
                    "label": "Alice 重新创建",
                    "tier": "pro",
                    "is_family_pool": false,
                    "share_budget_pct": 100.0
                }
            })
        )
        .ok
    );
    let d_recreated = execute_action(
        root,
        "GetUsageDashboard",
        json!({"range": "all", "force_refresh": true}),
    )
    .data
    .unwrap();
    let acc_a_after = d_recreated["ledger"]["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "acc-a")
        .unwrap();
    assert_eq!(
        acc_a_after["attributed_tokens_total"], 0,
        "re-creating deleted account id must NOT resurrect orphaned tokens"
    );
}

#[test]
fn v12_dual_quota_pools_coexist_and_legacy_compat_prefers_gemini_on_equal_timestamp() {
    let mut usage = crate::Usage::default();
    usage.accounts.push(UsageAccount {
        id: "ultra-fam".into(),
        label: "Ultra 家庭组".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 33.3,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: None,
    });

    let mut file = UsageLedgerFile::default();
    let t1 = 1_760_000_000_000_u64;
    let t2 = t1 + 60_000;

    // Equal timestamps where 3p is appended AFTER gemini -> gemini must still win latest_quota_5h/weekly!
    for (id, bucket, window, rem, ts) in [
        ("g-5h", "gemini", "5h", 82.5, t1),
        ("g-wk", "gemini", "weekly", 91.0, t1),
        ("p-5h", "3p", "5h", 64.0, t1),
        ("p-wk", "3p", "weekly", 75.0, t1),
    ] {
        file.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: "ultra-fam".into(),
            bucket: bucket.into(),
            window: window.into(),
            remaining_pct: rem,
            reset_time_iso: Some("2026-12-20T22:00:00Z".into()),
            recorded_at_ms: ts,
            source: "cli".into(),
            last_seen_at_ms: None,
        });
    }

    let ledger = build_usage_ledger(&usage, &file);
    let acc = &ledger.accounts[0];
    assert_eq!(acc.latest_quota_gemini_5h.as_ref().unwrap().id, "g-5h");
    assert_eq!(
        acc.latest_quota_gemini_5h.as_ref().unwrap().remaining_pct,
        82.5
    );
    assert_eq!(acc.latest_quota_gemini_weekly.as_ref().unwrap().id, "g-wk");
    assert_eq!(
        acc.latest_quota_gemini_weekly
            .as_ref()
            .unwrap()
            .remaining_pct,
        91.0
    );
    assert_eq!(acc.latest_quota_3p_5h.as_ref().unwrap().id, "p-5h");
    assert_eq!(acc.latest_quota_3p_5h.as_ref().unwrap().remaining_pct, 64.0);
    assert_eq!(acc.latest_quota_3p_weekly.as_ref().unwrap().id, "p-wk");
    assert_eq!(
        acc.latest_quota_3p_weekly.as_ref().unwrap().remaining_pct,
        75.0
    );

    // Compat fields must prefer "gemini" on equal timestamps even though "3p" was appended later.
    assert_eq!(acc.latest_quota_5h.as_ref().unwrap().bucket, "gemini");
    assert_eq!(acc.latest_quota_5h.as_ref().unwrap().id, "g-5h");
    assert_eq!(acc.latest_quota_weekly.as_ref().unwrap().bucket, "gemini");
    assert_eq!(acc.latest_quota_weekly.as_ref().unwrap().id, "g-wk");

    // Newer 3p snapshot (strictly greater recorded_at_ms) must win latest_quota_5h without overwriting gemini_5h!
    file.quota_snapshots.push(UsageQuotaSnapshot {
        id: "p-5h-new".into(),
        account_id: "ultra-fam".into(),
        bucket: "3p".into(),
        window: "5h".into(),
        remaining_pct: 55.0,
        reset_time_iso: Some("2026-12-20T22:00:00Z".into()),
        recorded_at_ms: t2,
        source: "manual".into(),
        last_seen_at_ms: None,
    });
    let ledger2 = build_usage_ledger(&usage, &file);
    let acc2 = &ledger2.accounts[0];
    assert_eq!(acc2.latest_quota_gemini_5h.as_ref().unwrap().id, "g-5h");
    assert_eq!(acc2.latest_quota_3p_5h.as_ref().unwrap().id, "p-5h-new");
    assert_eq!(acc2.latest_quota_5h.as_ref().unwrap().bucket, "3p");
    assert_eq!(acc2.latest_quota_5h.as_ref().unwrap().id, "p-5h-new");
    assert_eq!(acc2.latest_quota_weekly.as_ref().unwrap().bucket, "gemini");

    // Legacy v1.1 UsageAccountSummary JSON without the 8 new fields must deserialize cleanly with #[serde(default)].
    let legacy_json = json!({
        "id": "ultra-fam",
        "label": "Ultra",
        "tier": "ultra",
        "is_family_pool": true,
        "share_budget_pct": 33.3,
        "attributed_tokens_total": 1000,
        "attributed_cost_usd_est": 0.5,
        "latest_quota_5h": null,
        "latest_quota_weekly": null,
        "family_share": null
    });
    let decoded: UsageAccountSummary = serde_json::from_value(legacy_json).unwrap();
    assert!(decoded.latest_quota_gemini_5h.is_none());
    assert!(decoded.latest_quota_gemini_weekly.is_none());
    assert!(decoded.latest_quota_3p_5h.is_none());
    assert!(decoded.latest_quota_3p_weekly.is_none());
    assert!(decoded.family_share_5h.is_none());
    assert!(decoded.family_share_weekly.is_none());
    assert!(decoded.family_share_5h_bucket.is_none());
    assert!(decoded.family_share_weekly_bucket.is_none());
}

#[test]
fn v12_dual_window_family_share_and_strict_endpoint_alignment() {
    let family = UsageAccount {
        id: "ultra-fam".into(),
        label: "Ultra 家庭组".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 33.3,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: Some(400.0),
    };
    let mut usage = crate::Usage::default();
    usage.accounts.push(family.clone());

    let mut file = UsageLedgerFile::default();
    let t0 = 1_760_000_000_000_u64;
    let t1 = t0 + 3_600_000;
    let r5h = Some("2026-12-20T22:00:00Z".to_string());
    let rwk = Some("2026-12-26T00:00:00Z".to_string());

    // Case A: Only weekly has 2 snapshots (5h has 1) -> compat family_share falls back to weekly.
    for (id, bucket, window, rem, reset, ts, tokens, cost) in [
        ("g5-0", "gemini", "5h", 100.0, r5h.clone(), t0, 0_u64, 0.0),
        ("gw-0", "gemini", "weekly", 100.0, rwk.clone(), t0, 0, 0.0),
        ("pw-0", "3p", "weekly", 100.0, rwk.clone(), t0, 0, 0.0),
        (
            "gw-1",
            "gemini",
            "weekly",
            95.0,
            rwk.clone(),
            t1,
            10_000_000,
            40.0,
        ),
        (
            "pw-1",
            "3p",
            "weekly",
            80.0,
            rwk.clone(),
            t1,
            10_000_000,
            40.0,
        ),
    ] {
        file.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: "ultra-fam".into(),
            bucket: bucket.into(),
            window: window.into(),
            remaining_pct: rem,
            reset_time_iso: reset,
            recorded_at_ms: ts,
            source: "cli".into(),
            last_seen_at_ms: None,
        });
        file.snapshot_baselines.insert(
            id.into(),
            SnapshotBaseline {
                tokens,
                cost_usd: cost,
                gemini_tokens: (bucket == "gemini").then_some(tokens),
                gemini_cost_usd: (bucket == "gemini").then_some(cost),
                third_party_tokens: (bucket == "3p").then_some(tokens),
                third_party_cost_usd: (bucket == "3p").then_some(cost),
            },
        );
    }

    let ledger_wk_only = build_usage_ledger(&usage, &file);
    let acc_wk = &ledger_wk_only.accounts[0];
    assert!(acc_wk.family_share_5h.is_none());
    assert!(acc_wk.family_share_5h_bucket.is_none());
    // Weekly: 3p dropped 20% vs gemini 5% on equal ts -> 3p wins weekly!
    // Ultra weekly capacity = $400; local delta = $40 -> my = 10%, others = 10%.
    assert_eq!(acc_wk.family_share_weekly_bucket.as_deref(), Some("3p"));
    let wk_share = acc_wk.family_share_weekly.as_ref().unwrap();
    assert_eq!(wk_share.window, "weekly");
    assert_eq!(wk_share.pool_used_delta_pct, 20.0);
    assert_eq!(wk_share.my_est_pct, 10.0);
    assert_eq!(wk_share.others_est_pct, 10.0);
    assert_eq!(acc_wk.family_share.as_ref(), Some(wk_share));

    // Case B: Add second 5h gemini snapshot (100% -> 70%, cost 0 -> $12; Ultra 5h capacity = $100 => my 12%, others 18%).
    file.quota_snapshots.push(UsageQuotaSnapshot {
        id: "g5-1".into(),
        account_id: "ultra-fam".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 70.0,
        reset_time_iso: r5h,
        recorded_at_ms: t1,
        source: "cli".into(),
        last_seen_at_ms: None,
    });
    file.snapshot_baselines.insert(
        "g5-1".into(),
        SnapshotBaseline {
            tokens: 4_000_000,
            cost_usd: 12.0,
            ..Default::default()
        },
    );

    // CRITICAL v1.2 endpoint alignment test:
    // Dramatically inflate account_stats_cache (simulating heavy post-probe conversations).
    // Because both g5-0/g5-1 and pw-0/pw-1 have snapshot_baselines, my_est_pct & others_est_pct MUST NOT drift!
    file.account_stats_cache.insert(
        "ultra-fam".into(),
        AccountStatsCache {
            attributed_tokens_total: 999_000_000,
            attributed_cost_usd_est: 9999.0,
            ..Default::default()
        },
    );

    let ledger_both = build_usage_ledger(&usage, &file);
    let acc_both = &ledger_both.accounts[0];
    assert_eq!(acc_both.family_share_5h_bucket.as_deref(), Some("gemini"));
    assert_eq!(acc_both.family_share_weekly_bucket.as_deref(), Some("3p"));

    let s5h = acc_both.family_share_5h.as_ref().unwrap();
    assert_eq!(s5h.window, "5h");
    assert_eq!(s5h.pool_used_delta_pct, 30.0);
    assert_eq!(s5h.my_est_pct, 12.0);
    assert_eq!(s5h.others_est_pct, 18.0);
    assert_eq!(s5h.level, "ok");
    // Compat family_share prefers 5h over weekly when both exist.
    assert_eq!(acc_both.family_share.as_ref(), Some(s5h));

    let swk = acc_both.family_share_weekly.as_ref().unwrap();
    assert_eq!(swk.pool_used_delta_pct, 20.0);
    assert_eq!(swk.my_est_pct, 10.0);
    assert_eq!(swk.others_est_pct, 10.0);

    // Case C: When latest.id is ABSENT from snapshot_baselines, fall back to live_stats (account_stats_cache).
    file.snapshot_baselines.remove("g5-1");
    file.account_stats_cache.insert(
        "ultra-fam".into(),
        AccountStatsCache {
            attributed_tokens_total: 8_000_000,
            attributed_cost_usd_est: 22.0,
            ..Default::default()
        },
    );
    let (fallback_share, fallback_bucket) =
        compute_family_share_for_window(&family, &file, "5h").unwrap();
    assert_eq!(fallback_bucket, "gemini");
    assert_eq!(fallback_share.pool_used_delta_pct, 30.0);
    assert_eq!(fallback_share.my_est_pct, 22.0);
    assert_eq!(fallback_share.others_est_pct, 8.0);
}

#[test]
fn v12_snapshot_actions_refresh_stale_stats_via_lightweight_overlay_cli_before_capturing_baseline()
{
    let _loopback = crate::control::io::loopback_test_lock();
    let (dir, _) = setup_root();
    let root = dir.path();

    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);
    install_usage_stub(root);

    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "ultra-fam",
                    "label": "Ultra 家庭组",
                    "tier": "ultra",
                    "is_family_pool": true,
                    "share_budget_pct": 33.3
                }
            })
        )
        .ok
    );

    let state_dir = root.join("data/usage");
    fs::create_dir_all(&state_dir).unwrap();
    let sidecar_path = state_dir.join("account-stats.json");
    let ledger_path = state_dir.join("usage-ledger.json");

    // 1. Seed a STALE account-stats.json ($3.0 / 1M tokens), while mock CLI `overlay` will flush FRESH ($15.0 / 5M tokens).
    fs::write(
        &sidecar_path,
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "updated_at_ms": 1_760_000_000_000_u64,
            "account_totals": {
                "ultra-fam": {
                    "attributed_tokens_total": 1_000_000_u64,
                    "attributed_cost_usd_est": 3.0
                }
            },
            "unattributed_sessions": 0,
            "unattributed_tokens": 0
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root.join(".test-overlay-refresh"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "updated_at_ms": 1_760_000_060_000_u64,
            "account_totals": {
                "ultra-fam": {
                    "attributed_tokens_total": 5_000_000_u64,
                    "attributed_cost_usd_est": 15.0
                }
            },
            "unattributed_sessions": 0,
            "unattributed_tokens": 0
        }))
        .unwrap(),
    )
    .unwrap();

    // 1. Verify ProbeUsageQuotaCli refreshes stale account-stats.json via overlay before capturing all 4 baselines,
    //    AND returns all 4 dual-pool latest_quota_* fields with gemini winning legacy latest_quota_5h/weekly!
    let _ = fs::remove_file(root.join(".test-overlay-refresh"));
    let _ = fs::remove_file(root.join(".test-overlay-popover-ledger"));
    let _ = fs::remove_file(&sidecar_path);
    let free_ports: Vec<u16> = (0..3)
        .map(|_| {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        })
        .collect();
    for (k, p) in [
        ("proxy.firefox_port", free_ports[0]),
        ("proxy.app_port", free_ports[1]),
        ("proxy.controller_port", free_ports[2]),
    ] {
        assert!(execute_action(root, "UpdateSettings", json!({"key": k, "value": p})).ok);
    }
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.quota_auto_cli", "value": true})
        )
        .ok
    );

    let mihomo_exe = root.join("runtime/bin/mihomo.exe");
    fs::copy(stub_binary(), &mihomo_exe).unwrap();
    let ready_file = root.join(".mock-core-ready");
    let stop_file = root.join(".mock-core-stop");
    let child = win32::spawn_retained(
        &mihomo_exe,
        &[
            "--mock-core".into(),
            free_ports[1].to_string(),
            ready_file.to_string_lossy().into_owned(),
            stop_file.to_string_lossy().into_owned(),
        ],
        root,
        true,
    )
    .unwrap();
    let _guard = MockCoreGuard { child, stop_file };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready_file.exists() {
        assert!(Instant::now() < deadline, "mock core failed to listen");
        thread::sleep(Duration::from_millis(10));
    }
    let ctx = Context::new(root).unwrap();
    ctx.write_identity(Kind::Core, &_guard.child.process, json!({}))
        .unwrap();

    let agy_exe = root.join("runtime/cli/agy.exe");
    fs::create_dir_all(agy_exe.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &agy_exe).unwrap();
    fs::write(root.join(".test-agy-mode"), b"compliant-proxy").unwrap();

    // Seed stale sidecar ($24.5) and fresh overlay refresh ($32.0 / 11M tokens)
    fs::write(
        &sidecar_path,
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "updated_at_ms": 1_760_000_070_000_u64,
            "account_totals": {
                "ultra-fam": {
                    "attributed_tokens_total": 8_800_000_u64,
                    "attributed_cost_usd_est": 24.5
                }
            },
            "unattributed_sessions": 0,
            "unattributed_tokens": 0
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root.join(".test-overlay-refresh"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "updated_at_ms": 1_760_000_120_000_u64,
            "account_totals": {
                "ultra-fam": {
                    "attributed_tokens_total": 11_000_000_u64,
                    "attributed_cost_usd_est": 32.0
                }
            },
            "unattributed_sessions": 0,
            "unattributed_tokens": 0
        }))
        .unwrap(),
    )
    .unwrap();

    let r_probe = execute_action(
        root,
        "ProbeUsageQuotaCli",
        json!({"account_id": "ultra-fam"}),
    );
    assert!(r_probe.ok, "{:?}", r_probe.error);
    let probe_data = r_probe.data.unwrap();
    let acc = &probe_data["accounts"][0];
    assert_eq!(acc["latest_quota_gemini_5h"]["remaining_pct"], 82.5);
    assert_eq!(acc["latest_quota_gemini_weekly"]["remaining_pct"], 91.0);
    assert_eq!(acc["latest_quota_3p_5h"]["remaining_pct"], 64.0);
    assert_eq!(acc["latest_quota_3p_weekly"]["remaining_pct"], 75.0);
    assert_eq!(acc["latest_quota_5h"]["bucket"], "gemini");
    assert_eq!(acc["latest_quota_weekly"]["bucket"], "gemini");

    let saved3 = load_ledger_file(root, &ledger_path).unwrap();
    let cli_snaps: Vec<&UsageQuotaSnapshot> = saved3
        .quota_snapshots
        .iter()
        .filter(|s| s.source == "cli")
        .collect();
    assert_eq!(cli_snaps.len(), 4);
    for snap in cli_snaps {
        let bl = saved3.snapshot_baselines.get(&snap.id).unwrap();
        assert_eq!(bl.tokens, 11_000_000);
        assert_eq!(bl.cost_usd, 32.0);
    }
}

#[test]
fn v13_ttl_override_sec_validation_save_settings_and_example_config() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let mut s = Settings::default();
    assert_eq!(s.usage.ttl_override_sec, 0);
    assert!(s.validate(root).is_ok());

    for valid in [0_u64, 60, 600, 3600] {
        s.usage.ttl_override_sec = valid;
        assert!(
            s.validate(root).is_ok(),
            "expected valid ttl_override_sec={valid}"
        );
    }
    for invalid in [1_u64, 59, 3601] {
        s.usage.ttl_override_sec = invalid;
        let err = s.validate(root).unwrap_err();
        assert_eq!(err.field, "usage.ttl_override_sec");
    }

    // UpdateSettings roundtrip via config.toml
    let r_set = execute_action(
        root,
        "UpdateSettings",
        json!({ "key": "usage.ttl_override_sec", "value": 600 }),
    );
    assert!(r_set.ok, "{:?}", r_set.error);
    let loaded = crate::load(root).unwrap();
    assert_eq!(loaded.settings.usage.ttl_override_sec, 600);

    let r_bad = execute_action(
        root,
        "UpdateSettings",
        json!({ "key": "usage.ttl_override_sec", "value": 30 }),
    );
    assert!(!r_bad.ok);
    assert_eq!(
        r_bad.error.as_ref().unwrap().field,
        "usage.ttl_override_sec"
    );

    let r_reset = execute_action(
        root,
        "UpdateSettings",
        json!({ "key": "usage.ttl_override_sec", "value": 0 }),
    );
    assert!(r_reset.ok, "{:?}", r_reset.error);
    assert_eq!(
        crate::load(root).unwrap().settings.usage.ttl_override_sec,
        0
    );

    // Project example config parses cleanly and defaults ttl_override_sec to 0
    let example_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("config.example.toml");
    let example_text = fs::read_to_string(&example_path).unwrap();
    let example = crate::parse(&example_text).unwrap();
    assert_eq!(example.usage.ttl_override_sec, 0);
}

#[test]
fn v14_set_usage_quota_solo_claimed_and_three_channel_calibration_models() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let empty_app_state = root.join("test_host/empty_app_state");
    fs::create_dir_all(&empty_app_state).unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state);

    // 1. Action-level validation & persistence for SetUsageQuotaSoloClaimed
    for acc in [
        json!({
            "id": "ultra-fam",
            "label": "Ultra 家庭组",
            "tier": "ultra",
            "is_family_pool": true,
            "share_budget_pct": 33.3
        }),
        json!({
            "id": "ultra-solo",
            "label": "Ultra 独享",
            "tier": "ultra",
            "is_family_pool": false,
            "share_budget_pct": 100.0
        }),
        json!({
            "id": "pro-solo",
            "label": "Pro 独享",
            "tier": "pro",
            "is_family_pool": false,
            "share_budget_pct": 100.0
        }),
    ] {
        let r = execute_action(root, "SaveUsageAccount", json!({ "account": acc }));
        assert!(r.ok, "{:?}", r.error);
    }

    // Reject unknown field, empty snapshot_id, and nonexistent snapshot_id
    let r_extra = execute_action(
        root,
        "SetUsageQuotaSoloClaimed",
        json!({ "snapshot_id": "q-x", "solo_claimed": true, "extra": 1 }),
    );
    assert!(!r_extra.ok);
    assert_eq!(r_extra.error.unwrap().code, "INPUT_JSON");

    let r_empty = execute_action(
        root,
        "SetUsageQuotaSoloClaimed",
        json!({ "snapshot_id": "   ", "solo_claimed": true }),
    );
    assert!(!r_empty.ok);
    assert_eq!(r_empty.error.unwrap().code, "CONFIG_INVALID");

    let r_missing = execute_action(
        root,
        "SetUsageQuotaSoloClaimed",
        json!({ "snapshot_id": "q-does-not-exist", "solo_claimed": true }),
    );
    assert!(!r_missing.ok);
    assert_eq!(r_missing.error.unwrap().code, "USAGE_SNAPSHOT_NOT_FOUND");

    // Seed a CLI snapshot, toggle solo_claimed true (twice for dedup) -> false -> true
    let snap_id = seed_cli_snapshot(
        root,
        "ultra-fam",
        "gemini",
        "5h",
        85.0,
        Some("2026-12-20T22:00:00Z"),
        1_760_000_000_000,
        SnapshotBaseline::default(),
    );

    let r_claim1 = execute_action(
        root,
        "SetUsageQuotaSoloClaimed",
        json!({ "snapshot_id": snap_id, "solo_claimed": true }),
    );
    assert!(r_claim1.ok, "{:?}", r_claim1.error);
    assert_eq!(
        r_claim1.data.unwrap()["solo_claimed_snapshot_ids"],
        json!([snap_id])
    );

    let r_claim2 = execute_action(
        root,
        "SetUsageQuotaSoloClaimed",
        json!({ "snapshot_id": snap_id, "solo_claimed": true }),
    );
    assert!(r_claim2.ok, "{:?}", r_claim2.error);
    assert_eq!(
        r_claim2.data.unwrap()["solo_claimed_snapshot_ids"],
        json!([snap_id]),
        "duplicate solo_claimed must deduplicate"
    );

    let ledger_path = root.join("data/usage/usage-ledger.json");
    let persisted = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(persisted.solo_claimed_snapshot_ids, vec![snap_id.clone()]);

    let r_unclaim = execute_action(
        root,
        "SetUsageQuotaSoloClaimed",
        json!({ "snapshot_id": snap_id, "solo_claimed": false }),
    );
    assert!(r_unclaim.ok, "{:?}", r_unclaim.error);
    assert_eq!(
        r_unclaim.data.unwrap()["solo_claimed_snapshot_ids"],
        json!([])
    );

    // Re-claim and verify DeleteUsageAccount prunes solo_claimed_snapshot_ids
    assert!(
        execute_action(
            root,
            "SetUsageQuotaSoloClaimed",
            json!({ "snapshot_id": snap_id, "solo_claimed": true }),
        )
        .ok
    );
    let r_del = execute_action(
        root,
        "DeleteUsageAccount",
        json!({ "account_id": "ultra-fam" }),
    );
    assert!(r_del.ok, "{:?}", r_del.error);
    assert_eq!(r_del.data.unwrap()["solo_claimed_snapshot_ids"], json!([]));
    let persisted_after_del = load_ledger_file(root, &ledger_path).unwrap();
    assert!(persisted_after_del.solo_claimed_snapshot_ids.is_empty());

    // 2. Unit verification of all 3 strictly independent calibration channels
    let usage = crate::Usage {
        accounts: vec![
            UsageAccount {
                id: "ultra-fam".into(),
                label: "Ultra 家庭组".into(),
                tier: "ultra".into(),
                is_family_pool: true,
                share_budget_pct: 33.3,
                auto_match_fingerprint: String::new(),
                manual_weekly_pool_usd: None,
            },
            UsageAccount {
                id: "ultra-solo".into(),
                label: "Ultra 独享".into(),
                tier: "ultra".into(),
                is_family_pool: false,
                share_budget_pct: 100.0,
                auto_match_fingerprint: String::new(),
                manual_weekly_pool_usd: None,
            },
            UsageAccount {
                id: "pro-solo".into(),
                label: "Pro 独享".into(),
                tier: "pro".into(),
                is_family_pool: false,
                share_budget_pct: 100.0,
                auto_match_fingerprint: String::new(),
                manual_weekly_pool_usd: None,
            },
        ],
        ..Default::default()
    };

    let mut file = UsageLedgerFile::default();
    let t0 = 1_760_000_000_000_u64;
    let push_snap = |file: &mut UsageLedgerFile,
                     id: &str,
                     account_id: &str,
                     bucket: &str,
                     window: &str,
                     rem: f64,
                     reset: &str,
                     ts: u64,
                     cost: f64| {
        file.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: account_id.into(),
            bucket: bucket.into(),
            window: window.into(),
            remaining_pct: rem,
            reset_time_iso: Some(reset.into()),
            recorded_at_ms: ts,
            source: "cli".into(),
            last_seen_at_ms: None,
        });
        file.snapshot_baselines.insert(
            id.into(),
            SnapshotBaseline {
                tokens: 0,
                cost_usd: cost,
                ..Default::default()
            },
        );
    };

    // Active window pair on ultra-fam (5h, gemini): 100% -> 80% (ΔPool = 20%), ΔCost = $15
    // Pro-solo (different tier) has valid pair (cap = $15) — MUST be ignored by ultra-fam!
    // Ultra-solo has only a < 3.0% noise pair (ΔPool = 2.0%) — MUST be ignored!
    let r_cycle_live = "2026-12-25T20:00:00Z";
    push_snap(
        &mut file,
        "fam-live-0",
        "ultra-fam",
        "gemini",
        "5h",
        100.0,
        r_cycle_live,
        t0 + 200_000_000,
        100.0,
    );
    push_snap(
        &mut file,
        "fam-live-1",
        "ultra-fam",
        "gemini",
        "5h",
        80.0,
        r_cycle_live,
        t0 + 201_800_000,
        115.0,
    );
    push_snap(
        &mut file,
        "pro-0",
        "pro-solo",
        "gemini",
        "5h",
        100.0,
        "2026-12-20T20:00:00Z",
        t0,
        0.0,
    );
    push_snap(
        &mut file,
        "pro-1",
        "pro-solo",
        "gemini",
        "5h",
        80.0,
        "2026-12-20T20:00:00Z",
        t0 + 1_800_000,
        3.0,
    );
    push_snap(
        &mut file,
        "us-noise-0",
        "ultra-solo",
        "gemini",
        "5h",
        100.0,
        "2026-12-20T20:00:00Z",
        t0,
        0.0,
    );
    push_snap(
        &mut file,
        "us-noise-1",
        "ultra-solo",
        "gemini",
        "5h",
        98.0,
        "2026-12-20T20:00:00Z",
        t0 + 1_800_000,
        2.5,
    );

    let l1 = build_usage_ledger(&usage, &file);
    let fam1 = l1.accounts.iter().find(|a| a.id == "ultra-fam").unwrap();
    let solo1 = l1.accounts.iter().find(|a| a.id == "ultra-solo").unwrap();
    assert!(solo1.family_share_models.is_empty());
    assert_eq!(fam1.family_share_models.len(), 1);
    let m_builtin = &fam1.family_share_models[0];
    assert_eq!(m_builtin.formula_id, "builtin_default");
    assert_eq!(m_builtin.label, "内置默认池容");
    assert_eq!(m_builtin.window, "5h");
    assert_eq!(m_builtin.bucket, "gemini");
    assert_eq!(m_builtin.pool_capacity_usd_est, 600.0);
    assert_eq!(m_builtin.sample_count, 0);
    assert!(!m_builtin.contamination_warning);
    assert_eq!(m_builtin.pool_used_delta_pct, 20.0);
    assert_eq!(m_builtin.my_est_pct, 2.5);
    assert_eq!(m_builtin.others_est_pct, 17.5);
    assert_eq!(m_builtin.level, "ok");
    assert_eq!(m_builtin.precision, "estimated");

    // Add 3 valid same-tier solo_account pairs on ultra-solo: caps = [120.0, 140.0, 160.0] -> median = 140.0
    push_snap(
        &mut file,
        "us-c1-0",
        "ultra-solo",
        "gemini",
        "5h",
        100.0,
        "2026-12-21T05:00:00Z",
        t0 + 20_000_000,
        10.0,
    );
    push_snap(
        &mut file,
        "us-c1-1",
        "ultra-solo",
        "gemini",
        "5h",
        90.0,
        "2026-12-21T05:00:00Z",
        t0 + 21_000_000,
        22.0, // ΔPool=10, ΔCost=12 => 120.0
    );
    push_snap(
        &mut file,
        "us-c2-0",
        "ultra-solo",
        "gemini",
        "5h",
        100.0,
        "2026-12-21T15:00:00Z",
        t0 + 50_000_000,
        22.0,
    );
    push_snap(
        &mut file,
        "us-c2-1",
        "ultra-solo",
        "gemini",
        "5h",
        80.0,
        "2026-12-21T15:00:00Z",
        t0 + 51_000_000,
        50.0, // ΔPool=20, ΔCost=28 => 140.0
    );
    push_snap(
        &mut file,
        "us-c3-0",
        "ultra-solo",
        "gemini",
        "5h",
        100.0,
        "2026-12-22T05:00:00Z",
        t0 + 90_000_000,
        50.0,
    );
    push_snap(
        &mut file,
        "us-c3-1",
        "ultra-solo",
        "gemini",
        "5h",
        90.0,
        "2026-12-22T05:00:00Z",
        t0 + 91_000_000,
        66.0, // ΔPool=10, ΔCost=16 => 160.0
    );

    let l2 = build_usage_ledger(&usage, &file);
    let fam2 = l2.accounts.iter().find(|a| a.id == "ultra-fam").unwrap();
    // B06 hard invariant: NEVER borrow solo calibration across accounts!
    assert_eq!(fam2.family_share_models.len(), 1);
    let find_model = |models: &[UsageCalibrationEstimate], fid: &str| {
        models
            .iter()
            .find(|m| m.formula_id == fid && m.window == "5h")
            .cloned()
            .unwrap()
    };
    let b2 = find_model(&fam2.family_share_models, "builtin_default");
    assert_eq!(b2.pool_capacity_usd_est, 600.0);
    assert_eq!(b2.my_est_pct, 2.5);
    assert!(
        fam2.family_share_models
            .iter()
            .all(|m| m.formula_id != "solo_account_calibrated"),
        "cross-account solo calibration must be completely removed"
    );

    // Add 2 clean solo_claimed pairs on ultra-fam (earlier cycles): caps = [100.0, 110.0] -> median = 105.0, clean
    push_snap(
        &mut file,
        "fam-s1-0",
        "ultra-fam",
        "gemini",
        "5h",
        100.0,
        "2026-12-20T20:00:00Z",
        t0 + 10_000_000,
        0.0,
    );
    push_snap(
        &mut file,
        "fam-s1-1",
        "ultra-fam",
        "gemini",
        "5h",
        90.0,
        "2026-12-20T20:00:00Z",
        t0 + 11_000_000,
        10.0, // cap = 100.0
    );
    push_snap(
        &mut file,
        "fam-s2-0",
        "ultra-fam",
        "gemini",
        "5h",
        100.0,
        "2026-12-21T20:00:00Z",
        t0 + 40_000_000,
        10.0,
    );
    push_snap(
        &mut file,
        "fam-s2-1",
        "ultra-fam",
        "gemini",
        "5h",
        90.0,
        "2026-12-21T20:00:00Z",
        t0 + 41_000_000,
        21.0, // cap = 110.0
    );
    file.solo_claimed_snapshot_ids = vec!["fam-s1-1".into(), "fam-s2-1".into()];

    let l3 = build_usage_ledger(&usage, &file);
    let fam3 = l3.accounts.iter().find(|a| a.id == "ultra-fam").unwrap();
    assert_eq!(fam3.family_share_models.len(), 2);
    let w3 = find_model(&fam3.family_share_models, "solo_window_calibrated");
    assert_eq!(w3.label, "本号独用窗口标定");
    assert_eq!(w3.sample_count, 2);
    assert!(!w3.contamination_warning);
    assert_eq!(w3.pool_capacity_usd_est, 105.02);

    // Add 2 more solo_claimed pairs: cap = 105.0 AND a teammate-contaminated low outlier cap = 40.0
    // WLS origin fit detects 40.0 < 0.65 * C_0 and refits on clean samples [100, 105, 110]!
    push_snap(
        &mut file,
        "fam-s3-0",
        "ultra-fam",
        "gemini",
        "5h",
        100.0,
        "2026-12-22T20:00:00Z",
        t0 + 80_000_000,
        21.0,
    );
    push_snap(
        &mut file,
        "fam-s3-1",
        "ultra-fam",
        "gemini",
        "5h",
        90.0,
        "2026-12-22T20:00:00Z",
        t0 + 81_000_000,
        31.5, // ΔPool=10, ΔCost=10.5 => cap = 105.0
    );
    push_snap(
        &mut file,
        "fam-s4-0",
        "ultra-fam",
        "gemini",
        "5h",
        100.0,
        "2026-12-23T20:00:00Z",
        t0 + 120_000_000,
        31.5,
    );
    push_snap(
        &mut file,
        "fam-s4-1",
        "ultra-fam",
        "gemini",
        "5h",
        75.0,
        "2026-12-23T20:00:00Z",
        t0 + 121_000_000,
        41.5, // ΔPool=25, ΔCost=10.0 => cap = 40.0 (contaminated!)
    );
    file.solo_claimed_snapshot_ids.push("fam-s3-1".into());
    file.solo_claimed_snapshot_ids.push("fam-s4-1".into());

    let l4 = build_usage_ledger(&usage, &file);
    let fam4 = l4.accounts.iter().find(|a| a.id == "ultra-fam").unwrap();
    assert_eq!(fam4.family_share_models.len(), 2);
    let b4 = find_model(&fam4.family_share_models, "builtin_default");
    assert_eq!(
        b4.pool_capacity_usd_est, 600.0,
        "builtin_default must never be overwritten (Ultra $2400/wk -> $600/5h)"
    );
    let w4 = find_model(&fam4.family_share_models, "solo_window_calibrated");
    assert_eq!(w4.sample_count, 4);
    assert!(w4.contamination_warning);
    assert_eq!(w4.calibration_method, "wls_linear");
    assert!(
        w4.pool_capacity_usd_est >= 100.0 && w4.pool_capacity_usd_est <= 110.0,
        "expected outlier-cleaned WLS capacity in [100, 110], got {}",
        w4.pool_capacity_usd_est
    );
    assert!(w4.r_squared.is_some());
}

#[test]
fn v14_reset_usage_ledger_confirm_guard_backup_and_real_node_cli_e2e() {
    let ws_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let real_node = find_test_node_exe(ws_root);
    let real_usage_dir = ws_root.join("script/usage");
    assert!(
        real_node.is_file(),
        "missing workspace runtime/bin/node.exe"
    );
    assert!(real_usage_dir.join("cli.mjs").is_file(), "missing cli.mjs");

    let (dir, _) = setup_root();
    let root = dir.path();

    let dst_node = root.join("runtime/bin/node.exe");
    fs::create_dir_all(dst_node.parent().unwrap()).unwrap();
    fs::hard_link(&real_node, &dst_node)
        .or_else(|_| fs::copy(&real_node, &dst_node).map(|_| ()))
        .expect("install real node.exe");
    let dst_usage_dir = root.join("script/usage");
    fs::create_dir_all(&dst_usage_dir).unwrap();
    for entry in fs::read_dir(&real_usage_dir).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        if src.is_file()
            && src
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mjs"))
        {
            fs::copy(&src, dst_usage_dir.join(entry.file_name())).unwrap();
        }
    }

    let conv_dir = root.join("test_host/conversations");
    let brain_dir = root.join("test_host/brain");
    let summaries_db = root.join("test_host/conversation_summaries.db");
    fs::create_dir_all(&conv_dir).unwrap();
    fs::create_dir_all(&brain_dir).unwrap();
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.conversations_dir", "value": conv_dir.to_string_lossy()})
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.brain_dir", "value": brain_dir.to_string_lossy()})
        )
        .ok
    );

    let app_state_alice = root.join("app_state_alice");
    fs::create_dir_all(&app_state_alice).unwrap();
    fs::write(
        app_state_alice.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Alice@Example.COM "}"#,
    )
    .unwrap();
    fs::write(
        app_state_alice.join("credential-user-scope"),
        " scope-123\n",
    )
    .unwrap();
    let _guard_alice = TestAppStateDirGuard::new(app_state_alice);

    let fp_a = "1039fe33936166ce";
    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "acc-a",
                    "label": "Alice 号",
                    "tier": "ultra",
                    "is_family_pool": true,
                    "share_budget_pct": 33.3,
                    "auto_match_fingerprint": fp_a
                }
            })
        )
        .ok
    );

    let helper_script = root.join("test_host/make_v14_reset_fixture.mjs");
    fs::write(
        &helper_script,
        r##"
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
function encodeVarint(value) {
  let n = BigInt(value);
  if (n < 0n) n = BigInt.asUintN(64, n);
  const bytes = [];
  while (n >= 0x80n) { bytes.push(Number((n & 0x7fn) | 0x80n)); n >>= 7n; }
  bytes.push(Number(n));
  return Buffer.from(bytes);
}
function encodeVarintField(f, v) { return Buffer.concat([encodeVarint((BigInt(f) << 3n) | 0n), encodeVarint(v)]); }
function encodeBytesField(f, b) {
  const p = Buffer.isBuffer(b) ? b : Buffer.from(String(b), 'utf8');
  return Buffer.concat([encodeVarint((BigInt(f) << 3n) | 2n), encodeVarint(p.length), p]);
}
function encodeDuration(ms) {
  const s = Math.floor(ms / 1000), ns = Math.round((ms % 1000) * 1_000_000);
  const parts = [];
  if (s > 0) parts.push(encodeVarintField(1, s));
  if (ns > 0) parts.push(encodeVarintField(2, ns));
  return Buffer.concat(parts);
}
function encodeTimestamp(tsMs) {
  const s = Math.floor(tsMs / 1000), ns = Math.round((tsMs % 1000) * 1_000_000);
  const parts = [encodeVarintField(1, s)];
  if (ns > 0) parts.push(encodeVarintField(2, ns));
  return Buffer.concat(parts);
}
const spec = JSON.parse(process.argv[2]);
fs.mkdirSync(path.dirname(spec.summariesDb), { recursive: true });
const sdb = new DatabaseSync(spec.summariesDb);
try {
  sdb.exec(`CREATE TABLE IF NOT EXISTS conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT, workspace_uris TEXT, agent_name TEXT, parent_conversation_id TEXT, nesting_depth INTEGER, step_count INTEGER, last_modified_time INTEGER, project_id TEXT);`);
  sdb.prepare(`INSERT OR REPLACE INTO conversation_summaries VALUES (?, ?, ?, '', NULL, 0, 1, ?, 'proj-reset')`)
    .run(spec.sessionId, 'Reset Test Session', '["file:///e:/DEV/reset-proj"]', spec.tsMs);
} finally { sdb.close(); }

const db = new DatabaseSync(spec.dbPath);
try {
  db.exec(`CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER NOT NULL, status INTEGER NOT NULL, metadata BLOB, step_payload BLOB);
           CREATE TABLE IF NOT EXISTS gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);`);
  const usageBuf = Buffer.concat([
    encodeVarintField(1, 1),
    encodeVarintField(2, 12000),
    encodeVarintField(3, 3500),
    encodeVarintField(4, 2000),
    encodeVarintField(5, 18000),
    encodeVarintField(9, 500),
    encodeVarintField(10, 3000),
  ]);
  const genInner = Buffer.concat([
    encodeBytesField(4, usageBuf),
    encodeBytesField(11, encodeDuration(400)),
    encodeBytesField(12, encodeDuration(1800)),
    encodeBytesField(19, 'claude-sonnet-4-5'),
    encodeBytesField(21, 'claude-sonnet-4-5'),
  ]);
  db.prepare('INSERT OR REPLACE INTO gen_metadata (idx, data) VALUES (?, ?)').run(0, encodeBytesField(1, genInner));
  const metaBlob = Buffer.concat([
    encodeBytesField(1, encodeTimestamp(spec.tsMs)),
    encodeBytesField(20, encodeVarintField(3, 0)),
  ]);
  db.prepare('INSERT OR REPLACE INTO steps (idx, step_type, status, metadata, step_payload) VALUES (?, 15, 3, ?, ?)')
    .run(2, metaBlob, encodeBytesField(20, encodeBytesField(1, 'ok')));
} finally { db.close(); }
const dt = new Date(spec.tsMs);
fs.utimesSync(spec.dbPath, dt, dt);
"##,
    )
    .unwrap();

    let sid = "dddd4444-4444-4444-8444-444444444444";
    let step_ts = io::now_ms().saturating_sub(60_000);
    let out = Command::new(&dst_node)
        .args([
            "--no-warnings",
            &helper_script.to_string_lossy(),
            &json!({
                "summariesDb": summaries_db.to_string_lossy(),
                "dbPath": conv_dir.join(format!("{sid}.db")).to_string_lossy(),
                "sessionId": sid,
                "tsMs": step_ts,
            })
            .to_string(),
        ])
        .creation_flags(0x0800_0000)
        .output()
        .expect("run reset fixture");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Cold scan -> then manually assign to acc-a + record snapshot + mark solo_claimed
    let d_init = execute_action(root, "GetUsageDashboard", json!({"range": "all"}));
    assert!(d_init.ok, "{:?}", d_init.error);
    assert!(
        execute_action(
            root,
            "AssignUsageSessionAccount",
            json!({"session_id": sid, "account_id": "acc-a"})
        )
        .ok
    );
    let snap_id = seed_cli_snapshot(
        root,
        "acc-a",
        "gemini",
        "5h",
        82.0,
        Some("2026-12-20T22:00:00Z"),
        1_760_000_000_000,
        SnapshotBaseline::default(),
    );
    assert!(
        execute_action(
            root,
            "SetUsageQuotaSoloClaimed",
            json!({"snapshot_id": snap_id, "solo_claimed": true})
        )
        .ok
    );

    let ledger_path = root.join("data/usage/usage-ledger.json");
    let before_ledger = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(before_ledger.quota_snapshots.len(), 1);
    assert_eq!(before_ledger.solo_claimed_snapshot_ids.len(), 1);

    // 1. Guard: wrong confirm string must fail with CONFIG_INVALID on "confirm" and leave files untouched
    for bad in ["", "reset_usage_ledger", "YES"] {
        let r_bad = execute_action(root, "ResetUsageLedger", json!({"confirm": bad}));
        assert!(!r_bad.ok, "bad confirm {bad:?} must be rejected");
        let err = r_bad.error.unwrap();
        assert_eq!(err.code, "CONFIG_INVALID");
        assert_eq!(err.field, "confirm");
    }
    let after_bad_ledger = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(after_bad_ledger.quota_snapshots.len(), 1);
    assert_eq!(after_bad_ledger.solo_claimed_snapshot_ids.len(), 1);
    assert!(
        !root.join("data/usage/backups").exists(),
        "rejected reset must not create backup dir"
    );

    // 2. Real reset with clear_quota_snapshots: true
    let r_reset = execute_action(
        root,
        "ResetUsageLedger",
        json!({"confirm": "RESET_USAGE_LEDGER", "clear_quota_snapshots": true}),
    );
    assert!(r_reset.ok, "{:?}", r_reset.error);
    let reset_data = r_reset.data.unwrap();
    assert!(reset_data["reset_at_ms"].as_u64().unwrap() > 0);
    assert!(reset_data["cleared_sessions"].as_u64().unwrap() >= 1);
    assert!(reset_data["cleared_steps"].as_u64().unwrap() >= 1);

    let backup_rel = reset_data["backup_dir"].as_str().unwrap();
    assert!(
        backup_rel.starts_with("data/usage/backups/reset-"),
        "unexpected backup_dir: {backup_rel}"
    );
    let backup_abs = root.join(backup_rel);
    assert!(backup_abs.join("usage-index.sqlite").is_file());
    assert!(backup_abs.join("usage-ledger.json").is_file());

    // config.toml accounts & fingerprints 100% preserved
    let cfg = crate::load(root).unwrap().settings.usage;
    assert_eq!(cfg.accounts.len(), 1);
    assert_eq!(cfg.accounts[0].id, "acc-a");
    assert_eq!(cfg.accounts[0].auto_match_fingerprint, fp_a);

    // Quota snapshots, baselines, solo_claimed, session_accounts cleared
    let cleared_ledger = load_ledger_file(root, &ledger_path).unwrap();
    assert!(cleared_ledger.quota_snapshots.is_empty());
    assert!(cleared_ledger.snapshot_baselines.is_empty());
    assert!(cleared_ledger.solo_claimed_snapshot_ids.is_empty());
    assert!(cleared_ledger.session_accounts.is_empty());
    assert_eq!(reset_data["ledger"]["quota_snapshots"], json!([]));
    assert_eq!(reset_data["ledger"]["solo_claimed_snapshot_ids"], json!([]));

    // Historical host session re-scanned cleanly as historical_unattributed
    let sess_after = execute_action(root, "GetUsageSession", json!({"session_id": sid}))
        .data
        .unwrap();
    assert_eq!(sess_after["account_id"], "unattributed");
    assert_eq!(sess_after["step_series"][0]["step_idx"], 2);
    assert_eq!(sess_after["step_series"][0]["account_id"], "unattributed");
    let inspect_attr = Command::new(&dst_node)
        .args([
            "--no-warnings",
            "-e",
            "const { DatabaseSync } = require('node:sqlite'); const db = new DatabaseSync(process.argv[1], { readOnly: true }); console.log(JSON.stringify(db.prepare('SELECT step_idx, account_id, attr_source FROM ledger_steps WHERE session_id = ? ORDER BY step_idx').all(process.argv[2]))); db.close();",
            &root
                .join("data/usage/usage-index.sqlite")
                .to_string_lossy(),
            sid,
        ])
        .creation_flags(0x0800_0000)
        .output()
        .expect("inspect ledger_steps after reset");
    assert!(inspect_attr.status.success());
    let rows: Value = serde_json::from_slice(&inspect_attr.stdout).unwrap();
    assert_eq!(
        rows,
        json!([{"step_idx": 2, "account_id": "unattributed", "attr_source": "historical_unattributed"}])
    );

    // 3. Reset with clear_quota_snapshots: false retains quota_snapshots / snapshot_baselines / solo_claimed_snapshot_ids
    let snap2_id = seed_cli_snapshot(
        root,
        "acc-a",
        "gemini",
        "5h",
        77.0,
        Some("2026-12-20T22:00:00Z"),
        1_760_000_060_000,
        SnapshotBaseline::default(),
    );
    assert!(
        execute_action(
            root,
            "SetUsageQuotaSoloClaimed",
            json!({"snapshot_id": snap2_id, "solo_claimed": true})
        )
        .ok
    );

    let r_reset_keep = execute_action(
        root,
        "ResetUsageLedger",
        json!({"confirm": "RESET_USAGE_LEDGER", "clear_quota_snapshots": false}),
    );
    assert!(r_reset_keep.ok, "{:?}", r_reset_keep.error);
    let keep_data = r_reset_keep.data.unwrap();
    assert_eq!(
        keep_data["ledger"]["quota_snapshots"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        keep_data["ledger"]["solo_claimed_snapshot_ids"],
        json!([snap2_id])
    );
    let kept_ledger = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(kept_ledger.quota_snapshots.len(), 1);
    assert!(kept_ledger.snapshot_baselines.contains_key(&snap2_id));
    assert_eq!(kept_ledger.solo_claimed_snapshot_ids, vec![snap2_id]);
}

#[test]
fn v14_restore_usage_session_attribution_real_node_cli_e2e() {
    let ws_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let real_node = find_test_node_exe(ws_root);
    let real_usage_dir = ws_root.join("script/usage");
    assert!(
        real_node.is_file(),
        "missing workspace runtime/bin/node.exe"
    );
    assert!(real_usage_dir.join("cli.mjs").is_file(), "missing cli.mjs");

    let (dir, _) = setup_root();
    let root = dir.path();

    let dst_node = root.join("runtime/bin/node.exe");
    fs::create_dir_all(dst_node.parent().unwrap()).unwrap();
    fs::hard_link(&real_node, &dst_node)
        .or_else(|_| fs::copy(&real_node, &dst_node).map(|_| ()))
        .expect("install real node.exe");
    let dst_usage_dir = root.join("script/usage");
    fs::create_dir_all(&dst_usage_dir).unwrap();
    for entry in fs::read_dir(&real_usage_dir).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        if src.is_file()
            && src
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mjs"))
        {
            fs::copy(&src, dst_usage_dir.join(entry.file_name())).unwrap();
        }
    }

    let conv_dir = root.join("test_host/conversations");
    let brain_dir = root.join("test_host/brain");
    let summaries_db = root.join("test_host/conversation_summaries.db");
    fs::create_dir_all(&conv_dir).unwrap();
    fs::create_dir_all(&brain_dir).unwrap();
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.conversations_dir", "value": conv_dir.to_string_lossy()})
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.brain_dir", "value": brain_dir.to_string_lossy()})
        )
        .ok
    );

    let helper_script = root.join("test_host/make_v14_restore_fixture.mjs");
    fs::write(
        &helper_script,
        r##"
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
function encodeVarint(value) {
  let n = BigInt(value);
  if (n < 0n) n = BigInt.asUintN(64, n);
  const bytes = [];
  while (n >= 0x80n) { bytes.push(Number((n & 0x7fn) | 0x80n)); n >>= 7n; }
  bytes.push(Number(n));
  return Buffer.from(bytes);
}
function encodeVarintField(f, v) { return Buffer.concat([encodeVarint((BigInt(f) << 3n) | 0n), encodeVarint(v)]); }
function encodeBytesField(f, b) {
  const p = Buffer.isBuffer(b) ? b : Buffer.from(String(b), 'utf8');
  return Buffer.concat([encodeVarint((BigInt(f) << 3n) | 2n), encodeVarint(p.length), p]);
}
function encodeDuration(ms) {
  const s = Math.floor(ms / 1000), ns = Math.round((ms % 1000) * 1_000_000);
  const parts = [];
  if (s > 0) parts.push(encodeVarintField(1, s));
  if (ns > 0) parts.push(encodeVarintField(2, ns));
  return Buffer.concat(parts);
}
function encodeTimestamp(tsMs) {
  const s = Math.floor(tsMs / 1000), ns = Math.round((tsMs % 1000) * 1_000_000);
  const parts = [encodeVarintField(1, s)];
  if (ns > 0) parts.push(encodeVarintField(2, ns));
  return Buffer.concat(parts);
}
const spec = JSON.parse(process.argv[2]);
if (spec.kind === 'summaries') {
  fs.mkdirSync(path.dirname(spec.dbPath), { recursive: true });
  const db = new DatabaseSync(spec.dbPath);
  try {
    db.exec(`CREATE TABLE IF NOT EXISTS conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT, workspace_uris TEXT, agent_name TEXT, parent_conversation_id TEXT, nesting_depth INTEGER, step_count INTEGER, last_modified_time INTEGER, project_id TEXT);`);
    const stmt = db.prepare(`INSERT OR REPLACE INTO conversation_summaries VALUES (?, ?, ?, '', ?, ?, ?, ?, 'proj-restore')`);
    for (const r of spec.rows) {
      stmt.run(r.conversation_id, r.title, '["file:///e:/DEV/restore-proj"]', r.parent_conversation_id ?? null, r.nesting_depth ?? 0, r.step_count ?? 1, r.last_modified_time);
    }
  } finally { db.close(); }
  process.exit(0);
}
fs.mkdirSync(path.dirname(spec.dbPath), { recursive: true });
const db = new DatabaseSync(spec.dbPath);
try {
  db.exec(`CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER NOT NULL, status INTEGER NOT NULL, metadata BLOB, step_payload BLOB);
           CREATE TABLE IF NOT EXISTS gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);`);
  const insGen = db.prepare('INSERT OR REPLACE INTO gen_metadata (idx, data) VALUES (?, ?)');
  const insStep = db.prepare('INSERT OR REPLACE INTO steps (idx, step_type, status, metadata, step_payload) VALUES (?, 15, 3, ?, ?)');
  for (const s of spec.steps) {
    const usageBuf = Buffer.concat([
      encodeVarintField(1, 1),
      encodeVarintField(2, s.freshInput),
      encodeVarintField(3, s.visibleOutput + s.thinking),
      encodeVarintField(4, s.cacheWrite),
      encodeVarintField(5, s.cacheRead),
      encodeVarintField(9, s.thinking),
      encodeVarintField(10, s.visibleOutput),
    ]);
    const genInner = Buffer.concat([
      encodeBytesField(4, usageBuf),
      encodeBytesField(11, encodeDuration(400)),
      encodeBytesField(12, encodeDuration(1800)),
      encodeBytesField(19, 'claude-sonnet-4-5'),
      encodeBytesField(21, 'claude-sonnet-4-5'),
    ]);
    insGen.run(s.genIdx, encodeBytesField(1, genInner));
    const metaBlob = Buffer.concat([
      encodeBytesField(1, encodeTimestamp(s.tsMs)),
      encodeBytesField(20, encodeVarintField(3, s.genIdx)),
    ]);
    insStep.run(s.stepIdx, metaBlob, encodeBytesField(20, encodeBytesField(1, 'ok')));
  }
} finally { db.close(); }
if (typeof spec.mtimeMs === 'number') {
  const dt = new Date(spec.mtimeMs);
  fs.utimesSync(spec.dbPath, dt, dt);
}
"##,
    )
    .unwrap();

    let run_fixture = |spec: Value| {
        let out = Command::new(&dst_node)
            .args([
                "--no-warnings",
                &helper_script.to_string_lossy(),
                &spec.to_string(),
            ])
            .creation_flags(0x0800_0000)
            .output()
            .expect("run restore fixture");
        assert!(
            out.status.success(),
            "restore fixture failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let app_state_empty = root.join("app_state_empty");
    let app_state_alice = root.join("app_state_alice");
    let app_state_bob = root.join("app_state_bob");
    fs::create_dir_all(&app_state_empty).unwrap();
    fs::create_dir_all(&app_state_alice).unwrap();
    fs::create_dir_all(&app_state_bob).unwrap();
    fs::write(
        app_state_alice.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Alice@Example.COM "}"#,
    )
    .unwrap();
    fs::write(
        app_state_alice.join("credential-user-scope"),
        " scope-123\n",
    )
    .unwrap();
    fs::write(
        app_state_bob.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Bob@Example.com"}"#,
    )
    .unwrap();

    let fp_a = "1039fe33936166ce";
    let fp_b = "2e0cda44b976bb4f";
    for acc in [
        json!({
            "id": "acc-a",
            "label": "Alice 号",
            "tier": "pro",
            "is_family_pool": false,
            "share_budget_pct": 100.0,
            "auto_match_fingerprint": fp_a
        }),
        json!({
            "id": "acc-c",
            "label": "手动覆盖号",
            "tier": "ultra",
            "is_family_pool": false,
            "share_budget_pct": 100.0
        }),
    ] {
        assert!(execute_action(root, "SaveUsageAccount", json!({ "account": acc })).ok);
    }

    let s_parent = "eeee5555-5555-4555-8555-555555555555";
    let s_child = "ffff6666-6666-4666-8666-666666666666";
    let t0 = io::now_ms();
    let step2_hist_ts = t0.saturating_sub(120_000);

    let step2_tokens: u64 = 10_000 + 2_000 + 15_000 + 2_000 + 500;
    let step4_tokens: u64 = 20_000 + 3_000 + 25_000 + 4_000 + 1_000;
    let step6_tokens: u64 = 12_000 + 1_000 + 18_000 + 2_500 + 500;
    let child_tokens: u64 = 8_000 + 1_000 + 9_000 + 1_500 + 500;

    // 1. Cold scan with pre-enable Step 2 (no fp_hash -> historical_unattributed)
    run_fixture(json!({
        "kind": "summaries",
        "dbPath": summaries_db.to_string_lossy(),
        "rows": [{
            "conversation_id": s_parent,
            "title": "Restore Parent",
            "last_modified_time": step2_hist_ts
        }]
    }));
    run_fixture(json!({
        "kind": "session",
        "dbPath": conv_dir.join(format!("{s_parent}.db")).to_string_lossy(),
        "mtimeMs": step2_hist_ts,
        "steps": [{
            "stepIdx": 2,
            "genIdx": 0,
            "tsMs": step2_hist_ts,
            "freshInput": 10_000,
            "cacheWrite": 2_000,
            "cacheRead": 15_000,
            "visibleOutput": 2_000,
            "thinking": 500
        }]
    }));
    {
        let _g = TestAppStateDirGuard::new(app_state_empty.clone());
        let d0 = execute_action(root, "GetUsageDashboard", json!({"range": "all"}));
        assert!(d0.ok, "{:?}", d0.error);
    }

    // 2. Append Step 4 on s_parent + Step 2 on s_child under Alice (fp_a -> auto_fp acc-a)
    thread::sleep(Duration::from_millis(30));
    let t1 = io::now_ms();
    {
        let _g = TestAppStateDirGuard::new(app_state_alice.clone());
        run_fixture(json!({
            "kind": "summaries",
            "dbPath": summaries_db.to_string_lossy(),
            "rows": [
                {
                    "conversation_id": s_parent,
                    "title": "Restore Parent",
                    "last_modified_time": t1
                },
                {
                    "conversation_id": s_child,
                    "title": "Restore Child",
                    "parent_conversation_id": s_parent,
                    "nesting_depth": 1,
                    "last_modified_time": t1 + 50
                }
            ]
        }));
        run_fixture(json!({
            "kind": "session",
            "dbPath": conv_dir.join(format!("{s_parent}.db")).to_string_lossy(),
            "steps": [
                {
                    "stepIdx": 2,
                    "genIdx": 0,
                    "tsMs": step2_hist_ts,
                    "freshInput": 10_000,
                    "cacheWrite": 2_000,
                    "cacheRead": 15_000,
                    "visibleOutput": 2_000,
                    "thinking": 500
                },
                {
                    "stepIdx": 4,
                    "genIdx": 1,
                    "tsMs": t1,
                    "freshInput": 20_000,
                    "cacheWrite": 3_000,
                    "cacheRead": 25_000,
                    "visibleOutput": 4_000,
                    "thinking": 1_000
                }
            ]
        }));
        run_fixture(json!({
            "kind": "session",
            "dbPath": conv_dir.join(format!("{s_child}.db")).to_string_lossy(),
            "steps": [{
                "stepIdx": 2,
                "genIdx": 0,
                "tsMs": t1 + 50,
                "freshInput": 8_000,
                "cacheWrite": 1_000,
                "cacheRead": 9_000,
                "visibleOutput": 1_500,
                "thinking": 500
            }]
        }));
        let d1 = execute_action(
            root,
            "GetUsageDashboard",
            json!({"range": "all", "force_refresh": true}),
        );
        assert!(d1.ok, "{:?}", d1.error);
    }

    // 3. Append Step 6 on s_parent under unbound Bob (fp_b -> draft:2e0cda44)
    thread::sleep(Duration::from_millis(30));
    let t2 = io::now_ms();
    {
        let _g = TestAppStateDirGuard::new(app_state_bob.clone());
        run_fixture(json!({
            "kind": "session",
            "dbPath": conv_dir.join(format!("{s_parent}.db")).to_string_lossy(),
            "steps": [
                {
                    "stepIdx": 2,
                    "genIdx": 0,
                    "tsMs": step2_hist_ts,
                    "freshInput": 10_000,
                    "cacheWrite": 2_000,
                    "cacheRead": 15_000,
                    "visibleOutput": 2_000,
                    "thinking": 500
                },
                {
                    "stepIdx": 4,
                    "genIdx": 1,
                    "tsMs": t1,
                    "freshInput": 20_000,
                    "cacheWrite": 3_000,
                    "cacheRead": 25_000,
                    "visibleOutput": 4_000,
                    "thinking": 1_000
                },
                {
                    "stepIdx": 6,
                    "genIdx": 2,
                    "tsMs": t2,
                    "freshInput": 12_000,
                    "cacheWrite": 1_000,
                    "cacheRead": 18_000,
                    "visibleOutput": 2_500,
                    "thinking": 500
                }
            ]
        }));
        let d2 = execute_action(
            root,
            "GetUsageDashboard",
            json!({"range": "all", "force_refresh": true}),
        );
        assert!(d2.ok, "{:?}", d2.error);
    }

    let _g_empty = TestAppStateDirGuard::new(app_state_empty);

    // 4. Manually overwrite parent + child to acc-c
    let r_assign = execute_action(
        root,
        "AssignUsageSessionAccount",
        json!({
            "session_id": s_parent,
            "account_id": "acc-c",
            "cascade_subagents": true
        }),
    );
    assert!(r_assign.ok, "{:?}", r_assign.error);
    let ledger_path = root.join("data/usage/usage-ledger.json");
    let before_restore = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(
        before_restore
            .session_accounts
            .get(s_parent)
            .map(String::as_str),
        Some("acc-c")
    );
    assert_eq!(
        before_restore
            .session_accounts
            .get(s_child)
            .map(String::as_str),
        Some("acc-c")
    );
    let p_over = execute_action(root, "GetUsageSession", json!({"session_id": s_parent}))
        .data
        .unwrap();
    let c_over = execute_action(root, "GetUsageSession", json!({"session_id": s_child}))
        .data
        .unwrap();
    assert_eq!(p_over["account_id"], "acc-c");
    assert_eq!(c_over["account_id"], "acc-c");

    // 5a. Restore parent ONLY (cascade_subagents: false) -> child remains acc-c
    let r_restore_only = execute_action(
        root,
        "RestoreUsageSessionAttribution",
        json!({ "session_id": s_parent, "cascade_subagents": false }),
    );
    assert!(r_restore_only.ok, "{:?}", r_restore_only.error);
    let c_still = execute_action(root, "GetUsageSession", json!({"session_id": s_child}))
        .data
        .unwrap();
    assert_eq!(c_still["account_id"], "acc-c");

    // Re-overwrite parent to acc-c, then restore with default cascade_subagents (true)
    assert!(
        execute_action(
            root,
            "AssignUsageSessionAccount",
            json!({ "session_id": s_parent, "account_id": "acc-c", "cascade_subagents": true })
        )
        .ok
    );
    let r_restore_all = execute_action(
        root,
        "RestoreUsageSessionAttribution",
        json!({ "session_id": s_parent }),
    );
    assert!(r_restore_all.ok, "{:?}", r_restore_all.error);

    // usage-ledger.json.session_accounts cleared for both parent and child
    let after_restore = load_ledger_file(root, &ledger_path).unwrap();
    assert!(!after_restore.session_accounts.contains_key(s_parent));
    assert!(!after_restore.session_accounts.contains_key(s_child));

    // Verify per-step restoration on parent: Step 2 -> historical_unattributed, Step 4 -> auto_fp acc-a, Step 6 -> draft_fp draft:2e0cda44
    let p_restored = execute_action(root, "GetUsageSession", json!({"session_id": s_parent}))
        .data
        .unwrap();
    let p_steps = p_restored["step_series"].as_array().unwrap();
    assert_eq!(p_steps.len(), 3);
    assert_eq!(p_steps[0]["step_idx"], 2);
    assert_eq!(p_steps[0]["account_id"], "unattributed");
    assert_eq!(p_steps[1]["step_idx"], 4);
    assert_eq!(p_steps[1]["account_id"], "acc-a");
    assert_eq!(p_steps[2]["step_idx"], 6);
    assert_eq!(p_steps[2]["account_id"], "draft:2e0cda44");

    // Verify child subagent restored to auto_fp acc-a
    let c_restored = execute_action(root, "GetUsageSession", json!({"session_id": s_child}))
        .data
        .unwrap();
    assert_eq!(c_restored["account_id"], "acc-a");
    assert_eq!(c_restored["step_series"][0]["step_idx"], 2);
    assert_eq!(c_restored["step_series"][0]["account_id"], "acc-a");

    // Also verify exact attr_source values persisted in usage-index.sqlite ledger_steps
    let inspect_restored = Command::new(&dst_node)
        .args([
            "--no-warnings",
            "-e",
            "const { DatabaseSync } = require('node:sqlite'); const db = new DatabaseSync(process.argv[1], { readOnly: true }); console.log(JSON.stringify(db.prepare('SELECT session_id, step_idx, account_id, attr_source FROM ledger_steps ORDER BY session_id, step_idx').all())); db.close();",
            &root
                .join("data/usage/usage-index.sqlite")
                .to_string_lossy(),
        ])
        .creation_flags(0x0800_0000)
        .output()
        .expect("inspect restored ledger_steps");
    assert!(inspect_restored.status.success());
    let restored_rows: Value = serde_json::from_slice(&inspect_restored.stdout).unwrap();
    assert_eq!(
        restored_rows,
        json!([
            {"session_id": s_parent, "step_idx": 2, "account_id": "unattributed", "attr_source": "historical_unattributed"},
            {"session_id": s_parent, "step_idx": 4, "account_id": "acc-a", "attr_source": "auto_fp"},
            {"session_id": s_parent, "step_idx": 6, "account_id": "draft:2e0cda44", "attr_source": "draft_fp"},
            {"session_id": s_child, "step_idx": 2, "account_id": "acc-a", "attr_source": "auto_fp"}
        ])
    );

    // Verify GetUsageLedger totals match restored steps
    let ledger_after = execute_action(root, "GetUsageLedger", json!({}))
        .data
        .unwrap();
    let find_acc = |id: &str| {
        ledger_after["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap()
    };
    assert_eq!(
        find_acc("acc-a")["attributed_tokens_total"],
        step4_tokens + child_tokens
    );
    assert_eq!(find_acc("acc-c")["attributed_tokens_total"], 0);
    assert_eq!(ledger_after["unattributed_tokens"], step2_tokens);
    assert!(
        ledger_after["unclaimed_fingerprints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["fp_hash"] == fp_b && u["total_tokens"] == step6_tokens),
        "expected restored draft fingerprint {fp_b} in unclaimed_fingerprints: {:?}",
        ledger_after["unclaimed_fingerprints"]
    );
}

#[test]
fn v15_is_refill_jump_and_small_bounce_preserves_baseline() {
    let c1 = Some("2026-12-20T20:00:00Z");
    let c1_jitter = Some("2026-12-20T20:10:00Z"); // within +-15m
    let c2 = Some("2026-12-21T01:00:00Z"); // real cycle advance

    // Same cycle or missing reset_time_iso: small bounce +0.01%..+9.99% is NOT a refill jump
    assert!(!is_refill_jump(91.0, 91.01, c1, c1));
    assert!(!is_refill_jump(91.0, 92.0, c1, c1_jitter));
    assert!(!is_refill_jump(90.0, 99.99, c1, c1));
    assert!(!is_refill_jump(91.0, 92.0, None, None));
    assert!(!is_refill_jump(91.0, 92.0, c1, None));
    assert!(!is_refill_jump(91.0, 85.0, c1, c1));

    // >= 10.0% jump or reset_time_iso cycle advance IS a refill jump
    assert!(is_refill_jump(90.0, 100.0, c1, c1));
    assert!(is_refill_jump(80.0, 95.0, None, None));
    assert!(is_refill_jump(91.0, 92.0, c1, c2));
    assert!(is_refill_jump(91.0, 85.0, c1, c2));

    let family = UsageAccount {
        id: "ultra-fam".into(),
        label: "Ultra 家庭组".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 33.3,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: None,
    };
    let t0 = 1_760_000_000_000_u64;
    let push = |file: &mut UsageLedgerFile,
                id: &str,
                rem: f64,
                reset: Option<&str>,
                ts: u64,
                cost: f64| {
        file.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: "ultra-fam".into(),
            bucket: "gemini".into(),
            window: "5h".into(),
            remaining_pct: rem,
            reset_time_iso: reset.map(str::to_owned),
            recorded_at_ms: ts,
            source: "cli".into(),
            last_seen_at_ms: None,
        });
        file.snapshot_baselines.insert(
            id.into(),
            SnapshotBaseline {
                tokens: 0,
                cost_usd: cost,
                ..Default::default()
            },
        );
    };

    // Same cycle small bounce [100%, 91%, 92%, 85%] preserves 100% baseline -> pool_used_delta_pct == 15.0
    let mut file = UsageLedgerFile::default();
    push(&mut file, "s0", 100.0, c1, t0, 0.0);
    push(&mut file, "s1", 91.0, c1, t0 + 600_000, 3.0);
    push(&mut file, "s2", 92.0, c1_jitter, t0 + 1_200_000, 4.0);
    push(&mut file, "s3", 85.0, c1, t0 + 1_800_000, 6.0);
    let (share, bucket) = compute_family_share_for_window(&family, &file, "5h").unwrap();
    assert_eq!(bucket, "gemini");
    assert_eq!(share.pool_used_delta_pct, 15.0);

    // Missing reset_time_iso with small bounce [100%, 91%, 92%, 85%] also preserves baseline
    let mut file_none = UsageLedgerFile::default();
    push(&mut file_none, "n0", 100.0, None, t0, 0.0);
    push(&mut file_none, "n1", 91.0, None, t0 + 600_000, 3.0);
    push(&mut file_none, "n2", 92.0, None, t0 + 1_200_000, 4.0);
    push(&mut file_none, "n3", 85.0, None, t0 + 1_800_000, 6.0);
    let (share_none, _) = compute_family_share_for_window(&family, &file_none, "5h").unwrap();
    assert_eq!(share_none.pool_used_delta_pct, 15.0);

    // Real refill jump >= 10% without reset_time_iso [100%, 70%, 95%, 85%] cuts at 70% -> 95% (delta == 10.0)
    let mut file_refill = UsageLedgerFile::default();
    push(&mut file_refill, "r0", 100.0, None, t0, 0.0);
    push(&mut file_refill, "r1", 70.0, None, t0 + 600_000, 10.0);
    push(&mut file_refill, "r2", 95.0, None, t0 + 1_200_000, 10.0);
    push(&mut file_refill, "r3", 85.0, None, t0 + 1_800_000, 15.0);
    let (share_refill, _) = compute_family_share_for_window(&family, &file_refill, "5h").unwrap();
    assert_eq!(share_refill.pool_used_delta_pct, 10.0);

    // Real cycle advance cuts baseline even when remaining bounce is small [100%(c1), 90%(c1), 92%(c2), 85%(c2)]
    let mut file_cycle = UsageLedgerFile::default();
    push(&mut file_cycle, "c0", 100.0, c1, t0, 0.0);
    push(&mut file_cycle, "c1", 90.0, c1, t0 + 600_000, 5.0);
    push(&mut file_cycle, "c2", 92.0, c2, t0 + 1_200_000, 5.0);
    push(&mut file_cycle, "c3", 85.0, c2, t0 + 1_800_000, 9.0);
    let (share_cycle, _) = compute_family_share_for_window(&family, &file_cycle, "5h").unwrap();
    assert_eq!(share_cycle.pool_used_delta_pct, 7.0);
}

#[test]
fn v15_consecutive_solo_claimed_long_span_merge_and_snr_metadata() {
    let empty_app_state = tempfile::tempdir().unwrap();
    let _app_state_guard = TestAppStateDirGuard::new(empty_app_state.path().to_path_buf());

    let usage = crate::Usage {
        accounts: vec![UsageAccount {
            id: "ultra-fam".into(),
            label: "Ultra 家庭组".into(),
            tier: "ultra".into(),
            is_family_pool: true,
            share_budget_pct: 33.3,
            auto_match_fingerprint: String::new(),
            manual_weekly_pool_usd: None,
        }],
        ..Default::default()
    };

    let t0 = 1_760_000_000_000_u64;
    let c1 = Some("2026-12-20T20:00:00Z");
    let c2 = Some("2026-12-21T01:00:00Z");
    let push = |file: &mut UsageLedgerFile,
                id: &str,
                rem: f64,
                reset: Option<&str>,
                ts: u64,
                cost: f64| {
        file.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: "ultra-fam".into(),
            bucket: "gemini".into(),
            window: "5h".into(),
            remaining_pct: rem,
            reset_time_iso: reset.map(str::to_owned),
            recorded_at_ms: ts,
            source: "cli".into(),
            last_seen_at_ms: None,
        });
        file.snapshot_baselines.insert(
            id.into(),
            SnapshotBaseline {
                tokens: 0,
                cost_usd: cost,
                ..Default::default()
            },
        );
    };
    let find_model = |usage: &crate::Usage, file: &UsageLedgerFile, fid: &str| {
        let ledger = build_usage_ledger(usage, file);
        let acc = ledger
            .accounts
            .iter()
            .find(|a| a.id == "ultra-fam")
            .unwrap();
        acc.family_share_models
            .iter()
            .find(|m| m.formula_id == fid && m.window == "5h")
            .cloned()
            .unwrap()
    };

    // 1. Consecutive 4 snapshots [100%, 98%(c), 96%(c), 89%(c)] merge into 1 long-span sample (ΔPool=11.0%, snr="high")
    let mut f_high = UsageLedgerFile::default();
    push(&mut f_high, "h0", 100.0, c1, t0, 0.0);
    push(&mut f_high, "h1", 98.0, c1, t0 + 600_000, 2.2);
    push(&mut f_high, "h2", 96.0, c1, t0 + 1_200_000, 4.4);
    push(&mut f_high, "h3", 89.0, c1, t0 + 1_800_000, 12.1); // ΔPool=11.0, ΔCost=12.1 => cap=110.0
    f_high.solo_claimed_snapshot_ids = vec!["h1".into(), "h2".into(), "h3".into()];

    let builtin = find_model(&usage, &f_high, "builtin_default");
    assert_eq!(builtin.effective_delta_pool_pct, 11.0);
    assert_eq!(builtin.uncertainty_pct_est, 0.0);
    assert_eq!(builtin.snr_level, "reference");

    let high = find_model(&usage, &f_high, "solo_window_calibrated");
    assert_eq!(high.sample_count, 1);
    assert_eq!(high.pool_capacity_usd_est, 110.0);
    assert_eq!(high.effective_delta_pool_pct, 11.0);
    assert_eq!(high.uncertainty_pct_est, 9.1);
    assert_eq!(high.snr_level, "high");

    // 2. Medium SNR (5.0 <= ΔPool < 10.0): ΔPool=6.0 -> uncertainty=16.7, snr="medium"
    let mut f_med = UsageLedgerFile::default();
    push(&mut f_med, "m0", 100.0, c1, t0, 0.0);
    push(&mut f_med, "m1", 94.0, c1, t0 + 600_000, 6.0);
    f_med.solo_claimed_snapshot_ids = vec!["m1".into()];
    let med = find_model(&usage, &f_med, "solo_window_calibrated");
    assert_eq!(med.sample_count, 1);
    assert_eq!(med.effective_delta_pool_pct, 6.0);
    assert_eq!(med.uncertainty_pct_est, 16.7);
    assert_eq!(med.snr_level, "medium");

    // 3. Low SNR (ΔPool < 5.0): ΔPool=4.0 -> uncertainty=25.0, snr="low"
    let mut f_low = UsageLedgerFile::default();
    push(&mut f_low, "l0", 100.0, c1, t0, 0.0);
    push(&mut f_low, "l1", 96.0, c1, t0 + 600_000, 4.0);
    f_low.solo_claimed_snapshot_ids = vec!["l1".into()];
    let low = find_model(&usage, &f_low, "solo_window_calibrated");
    assert_eq!(low.sample_count, 1);
    assert_eq!(low.effective_delta_pool_pct, 4.0);
    assert_eq!(low.uncertainty_pct_est, 25.0);
    assert_eq!(low.snr_level, "low");

    // 4. Small bounce inside consecutive claimed run [100%, 97%(c), 98%(c), 88%(c)] still merges into 1 span (ΔPool=12.0%)
    let mut f_bounce = UsageLedgerFile::default();
    push(&mut f_bounce, "b0", 100.0, c1, t0, 0.0);
    push(&mut f_bounce, "b1", 97.0, c1, t0 + 600_000, 3.0);
    push(&mut f_bounce, "b2", 98.0, c1, t0 + 1_200_000, 3.5);
    push(&mut f_bounce, "b3", 88.0, c1, t0 + 1_800_000, 15.0); // ΔPool=12.0, ΔCost=15.0 => cap=125.0
    f_bounce.solo_claimed_snapshot_ids = vec!["b1".into(), "b2".into(), "b3".into()];
    let bounced = find_model(&usage, &f_bounce, "solo_window_calibrated");
    assert_eq!(bounced.sample_count, 1);
    assert_eq!(bounced.pool_capacity_usd_est, 125.0);
    assert_eq!(bounced.effective_delta_pool_pct, 12.0);
    assert_eq!(bounced.uncertainty_pct_est, 8.3);
    assert_eq!(bounced.snr_level, "high");

    // 5. Cycle switch cuts consecutive claimed run and allows first claimed snap of new cycle to anchor next span
    let mut f_split_cycle = UsageLedgerFile::default();
    push(&mut f_split_cycle, "sc0", 100.0, c1, t0, 0.0);
    push(&mut f_split_cycle, "sc1", 92.0, c1, t0 + 600_000, 8.0); // run 1: ΔPool=8.0, cap=100.0
    push(&mut f_split_cycle, "sc2", 100.0, c2, t0 + 19_000_000, 8.0);
    push(&mut f_split_cycle, "sc3", 88.0, c2, t0 + 19_600_000, 22.4); // run 2: ΔPool=12.0, ΔCost=14.4 => cap=120.0
    f_split_cycle.solo_claimed_snapshot_ids = vec!["sc1".into(), "sc2".into(), "sc3".into()];
    let split_cycle = find_model(&usage, &f_split_cycle, "solo_window_calibrated");
    assert_eq!(split_cycle.sample_count, 2);
    assert_eq!(split_cycle.pool_capacity_usd_est, 114.01);
    assert_eq!(split_cycle.effective_delta_pool_pct, 10.0);
    assert_eq!(split_cycle.uncertainty_pct_est, 10.0);
    assert_eq!(split_cycle.snr_level, "high");

    // 6. Refill jump >= 10% (even without reset_time_iso) cuts consecutive claimed run into 2 spans
    let mut f_split_refill = UsageLedgerFile::default();
    push(&mut f_split_refill, "sr0", 100.0, None, t0, 0.0);
    push(&mut f_split_refill, "sr1", 90.0, None, t0 + 600_000, 10.0); // run 1: ΔPool=10.0, cap=100.0
    push(
        &mut f_split_refill,
        "sr2",
        100.0,
        None,
        t0 + 1_200_000,
        10.0,
    ); // +10% refill jump!
    push(&mut f_split_refill, "sr3", 86.0, None, t0 + 1_800_000, 26.8); // run 2: ΔPool=14.0, ΔCost=16.8 => cap=120.0
    f_split_refill.solo_claimed_snapshot_ids = vec!["sr1".into(), "sr2".into(), "sr3".into()];
    let split_refill = find_model(&usage, &f_split_refill, "solo_window_calibrated");
    assert_eq!(split_refill.sample_count, 2);
    assert_eq!(split_refill.pool_capacity_usd_est, 113.33);
    assert_eq!(split_refill.effective_delta_pool_pct, 12.0);
    assert_eq!(split_refill.snr_level, "high");
}

#[test]
fn v15_bounce_debounce_reconcile_samples_and_trigger_logic() {
    let c1 = Some("2026-12-20T20:00:00Z".to_string());
    let c2 = Some("2026-12-21T01:00:00Z".to_string());
    let existing = vec![
        UsageQuotaSnapshot {
            id: "old-1".into(),
            account_id: "ultra-fam".into(),
            bucket: "gemini".into(),
            window: "5h".into(),
            remaining_pct: 91.0,
            reset_time_iso: c1.clone(),
            recorded_at_ms: 1_760_000_000_000,
            source: "cli".into(),
            last_seen_at_ms: None,
        },
        UsageQuotaSnapshot {
            id: "old-2".into(),
            account_id: "ultra-fam".into(),
            bucket: "3p".into(),
            window: "5h".into(),
            remaining_pct: 80.0,
            reset_time_iso: c1.clone(),
            recorded_at_ms: 1_760_000_000_000,
            source: "cli".into(),
            last_seen_at_ms: None,
        },
    ];
    let mk = |bucket: &str, window: &str, rem: f64, reset: Option<String>| ParsedQuotaReading {
        bucket: bucket.into(),
        window: window.into(),
        remaining_pct: rem,
        reset_time_iso: reset,
    };

    // 1. Normal drop: zero extra reads (calls == 0)
    let normal = vec![mk("gemini", "5h", 89.0, c1.clone())];
    assert!(!has_suspected_bounce(&normal, "ultra-fam", &existing));
    let mut called = 0usize;
    let (out_normal, calls_normal) =
        probe_with_bounce_debounce(normal.clone(), "ultra-fam", &existing, 2, |_| {
            called += 1;
            None
        });
    assert_eq!(calls_normal, 0);
    assert_eq!(called, 0);
    assert_eq!(out_normal, normal);

    // 2. Same-cycle +1% bounce triggers 2 extra reads and takes median across 3 samples
    let bounced = vec![
        mk("gemini", "5h", 92.0, c1.clone()),
        mk("3p", "5h", 79.0, None),
    ];
    assert!(has_suspected_bounce(&bounced, "ultra-fam", &existing));
    let c1_refined = Some("2026-12-20T20:01:00Z".to_string());
    let (out_med, calls_med) =
        probe_with_bounce_debounce(bounced.clone(), "ultra-fam", &existing, 2, |attempt| {
            match attempt {
                0 => Some(vec![
                    mk("gemini", "5h", 91.0, c1_refined.clone()),
                    mk("3p", "5h", 78.0, c1.clone()),
                ]),
                1 => Some(vec![
                    mk("gemini", "5h", 91.0, None),
                    mk("3p", "5h", 78.5, None),
                ]),
                _ => None,
            }
        });
    assert_eq!(calls_med, 2);
    assert_eq!(out_med.len(), 2);
    assert_eq!(out_med[0].bucket, "gemini");
    assert_eq!(out_med[0].remaining_pct, 91.0); // median([91.0, 91.0, 92.0])
    assert_eq!(out_med[0].reset_time_iso, c1_refined); // latest non-None preserved
    assert_eq!(out_med[1].bucket, "3p");
    assert_eq!(out_med[1].remaining_pct, 78.5); // median([78.0, 78.5, 79.0])
    assert_eq!(out_med[1].reset_time_iso, c1);

    // 3. Partial extra read failure falls back to 2-sample median
    let (out_partial, calls_partial) =
        probe_with_bounce_debounce(bounced.clone(), "ultra-fam", &existing, 2, |attempt| {
            if attempt == 0 {
                Some(vec![
                    mk("gemini", "5h", 91.0, c1.clone()),
                    mk("3p", "5h", 78.0, None),
                ])
            } else {
                None
            }
        });
    assert_eq!(calls_partial, 2);
    assert_eq!(out_partial[0].remaining_pct, 91.5); // median([91.0, 92.0])
    assert_eq!(out_partial[1].remaining_pct, 78.5); // median([78.0, 79.0])

    // 4. All extra reads fail: gracefully falls back to first readings
    let (out_fallback, calls_fallback) =
        probe_with_bounce_debounce(bounced.clone(), "ultra-fam", &existing, 2, |_| None);
    assert_eq!(calls_fallback, 2);
    assert_eq!(out_fallback, bounced);

    // 5. Real refill (>= 10% jump) does NOT trigger debounce (calls == 0)
    let refill_jump = vec![mk("3p", "5h", 90.0, c1.clone())]; // +10.0%
    assert!(!has_suspected_bounce(&refill_jump, "ultra-fam", &existing));
    let (out_refill, calls_refill) =
        probe_with_bounce_debounce(refill_jump.clone(), "ultra-fam", &existing, 2, |_| {
            panic!("refill >= 10% must not trigger extra reads")
        });
    assert_eq!(calls_refill, 0);
    assert_eq!(out_refill, refill_jump);

    // 6. Reset cycle advance does NOT trigger debounce even for +1% delta (calls == 0)
    let cycle_adv = vec![mk("gemini", "5h", 92.0, c2.clone())];
    assert!(!has_suspected_bounce(&cycle_adv, "ultra-fam", &existing));
    let (out_adv, calls_adv) =
        probe_with_bounce_debounce(cycle_adv.clone(), "ultra-fam", &existing, 2, |_| {
            panic!("reset_time advance must not trigger extra reads")
        });
    assert_eq!(calls_adv, 0);
    assert_eq!(out_adv, cycle_adv);

    // 7. Direct reconcile_bounce_samples check: order, 2-decimal rounding, clamping
    let reconciled = reconcile_bounce_samples(&[
        vec![
            mk("3p", "weekly", 105.0, None),
            mk("gemini", "5h", 33.334, c1.clone()),
        ],
        vec![
            mk("gemini", "5h", 33.336, c2.clone()),
            mk("3p", "weekly", 102.0, c1),
        ],
    ]);
    assert_eq!(reconciled.len(), 2);
    assert_eq!(
        (reconciled[0].bucket.as_str(), reconciled[0].window.as_str()),
        ("3p", "weekly")
    );
    assert_eq!(reconciled[0].remaining_pct, 100.0);
    assert_eq!(
        (reconciled[1].bucket.as_str(), reconciled[1].window.as_str()),
        ("gemini", "5h")
    );
    assert_eq!(reconciled[1].remaining_pct, 33.34);
    assert_eq!(reconciled[1].reset_time_iso, c2);
}

#[test]
fn v16_quota_probe_interval_min_validation_hot_update_and_example_config() {
    let (dir, _) = setup_root();
    let root = dir.path();

    let mut s = Settings::default();
    assert_eq!(s.usage.quota_probe_interval_min, 5);
    assert!(s.validate(root).is_ok());

    for valid in [0_u64, 1, 5, 15, 60] {
        s.usage.quota_probe_interval_min = valid;
        assert!(s.validate(root).is_ok(), "expected valid interval={valid}");
    }
    for invalid in [61_u64, 120] {
        s.usage.quota_probe_interval_min = invalid;
        let err = s.validate(root).unwrap_err();
        assert_eq!(err.field, "usage.quota_probe_interval_min");
    }

    // Legacy config missing quota_probe_interval_min defaults to 5.
    let legacy = crate::parse("[usage]\nenabled = true\n").unwrap();
    assert_eq!(legacy.usage.quota_probe_interval_min, 5);

    // Hot update does NOT trigger pending_restart and syncs to langpack-runtime.json if present.
    let runtime_path = root.join("data/state/langpack-runtime.json");
    fs::create_dir_all(runtime_path.parent().unwrap()).unwrap();
    fs::write(&runtime_path, r#"{"settings":{}}"#).unwrap();

    let r_set = execute_action(
        root,
        "UpdateSettings",
        json!({ "key": "usage.quota_probe_interval_min", "value": 10 }),
    );
    assert!(r_set.ok, "{:?}", r_set.error);
    assert_eq!(r_set.data.unwrap()["pending_restart"], false);
    assert_eq!(
        crate::load(root)
            .unwrap()
            .settings
            .usage
            .quota_probe_interval_min,
        10
    );
    let synced: Value = serde_json::from_str(&fs::read_to_string(&runtime_path).unwrap()).unwrap();
    assert_eq!(synced["settings"]["usage"]["quota_probe_interval_min"], 10);

    let r_bad = execute_action(
        root,
        "UpdateSettings",
        json!({ "key": "usage.quota_probe_interval_min", "value": 61 }),
    );
    assert!(!r_bad.ok);
    assert_eq!(
        r_bad.error.as_ref().unwrap().field,
        "usage.quota_probe_interval_min"
    );

    let example_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("config.example.toml");
    let example = crate::parse(&fs::read_to_string(&example_path).unwrap()).unwrap();
    assert_eq!(example.usage.quota_probe_interval_min, 5);
}

#[test]
fn v16_probe_fingerprint_mismatch_canary_cache_and_auto_probe_guards() {
    let _loopback = crate::control::io::loopback_test_lock();
    let (dir, _) = setup_root();
    let root = dir.path();

    let fp_a = "1039fe33936166ce"; // ("Alice@Example.COM ", " scope-123\n")
    let app_state_alice = root.join("app_state_alice");
    let app_state_bob = root.join("app_state_bob");
    let app_state_empty = root.join("app_state_empty");
    fs::create_dir_all(&app_state_alice).unwrap();
    fs::create_dir_all(&app_state_bob).unwrap();
    fs::create_dir_all(&app_state_empty).unwrap();
    fs::write(
        app_state_alice.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Alice@Example.COM "}"#,
    )
    .unwrap();
    fs::write(
        app_state_alice.join("credential-user-scope"),
        " scope-123\n",
    )
    .unwrap();
    fs::write(
        app_state_bob.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Bob@Example.com"}"#,
    )
    .unwrap();

    let free_ports: Vec<u16> = (0..3)
        .map(|_| {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        })
        .collect();
    for (k, p) in [
        ("proxy.firefox_port", free_ports[0]),
        ("proxy.app_port", free_ports[1]),
        ("proxy.controller_port", free_ports[2]),
    ] {
        assert!(execute_action(root, "UpdateSettings", json!({"key": k, "value": p})).ok);
    }
    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "ultra-a",
                    "label": "Ultra A",
                    "tier": "ultra",
                    "is_family_pool": true,
                    "share_budget_pct": 33.3,
                    "auto_match_fingerprint": fp_a
                }
            })
        )
        .ok
    );

    // Guard 1: quota_auto_cli = false -> silent skip
    {
        let _g = TestAppStateDirGuard::new(app_state_alice.clone());
        let r = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
        assert!(r.ok, "{:?}", r.error);
        let data = r.data.unwrap();
        assert_eq!(data["skipped"], true);
        assert_eq!(data["reason"], "QUOTA_CLI_DISABLED");
    }

    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.quota_auto_cli", "value": true})
        )
        .ok
    );

    // Guard 2: ProbeUsageQuotaCli fingerprint mismatch & missing -> QUOTA_CLI_ACCOUNT_MISMATCH
    {
        let _g = TestAppStateDirGuard::new(app_state_bob.clone());
        let r_mis = execute_action(root, "ProbeUsageQuotaCli", json!({"account_id": "ultra-a"}));
        assert!(!r_mis.ok);
        assert_eq!(r_mis.error.unwrap().code, "QUOTA_CLI_ACCOUNT_MISMATCH");
    }
    {
        let _g = TestAppStateDirGuard::new(app_state_empty.clone());
        let r_none = execute_action(root, "ProbeUsageQuotaCli", json!({"account_id": "ultra-a"}));
        assert!(!r_none.ok);
        assert_eq!(r_none.error.unwrap().code, "QUOTA_CLI_ACCOUNT_MISMATCH");
    }

    // Guard 3: interval == 0 -> silent skip AUTO_PROBE_DISABLED
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.quota_probe_interval_min", "value": 0})
        )
        .ok
    );
    {
        let _g = TestAppStateDirGuard::new(app_state_alice.clone());
        let r_zero = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
        assert!(r_zero.ok);
        assert_eq!(r_zero.data.unwrap()["reason"], "AUTO_PROBE_DISABLED");
    }
    assert!(
        execute_action(
            root,
            "UpdateSettings",
            json!({"key": "usage.quota_probe_interval_min", "value": 5})
        )
        .ok
    );

    // Guard 4: core offline -> silent skip QUOTA_CLI_CORE_REQUIRED
    {
        let _g = TestAppStateDirGuard::new(app_state_alice.clone());
        let r_nocore = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
        assert!(r_nocore.ok);
        assert_eq!(r_nocore.data.unwrap()["reason"], "QUOTA_CLI_CORE_REQUIRED");
    }

    // Start mock core + fake compliant runtime/cli/agy.exe
    let mihomo_exe = root.join("runtime/bin/mihomo.exe");
    fs::create_dir_all(mihomo_exe.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &mihomo_exe).unwrap();
    let ready_file = root.join(".mock-core-ready");
    let stop_file = root.join(".mock-core-stop");
    let child = win32::spawn_retained(
        &mihomo_exe,
        &[
            "--mock-core".into(),
            free_ports[1].to_string(),
            ready_file.to_string_lossy().into_owned(),
            stop_file.to_string_lossy().into_owned(),
        ],
        root,
        true,
    )
    .unwrap();
    let _guard = MockCoreGuard { child, stop_file };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready_file.exists() {
        assert!(Instant::now() < deadline, "mock core failed to listen");
        thread::sleep(Duration::from_millis(10));
    }
    let ctx = Context::new(root).unwrap();
    ctx.write_identity(Kind::Core, &_guard.child.process, json!({}))
        .unwrap();

    let agy_exe = root.join("runtime/cli/agy.exe");
    fs::create_dir_all(agy_exe.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &agy_exe).unwrap();
    fs::write(root.join(".test-agy-mode"), b"compliant-proxy").unwrap();

    let state_dir = root.join("data/usage");
    let canary_path = state_dir.join("quota-canary-cache.json");

    // Guard 5 (after core & agy are ready): unbound or unavailable fingerprint -> silent skip
    {
        let _g = TestAppStateDirGuard::new(app_state_bob);
        let r_unbound = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
        assert!(r_unbound.ok, "{:?}", r_unbound.error);
        let unbound = r_unbound.data.unwrap();
        assert_eq!(unbound["skipped"], true);
        assert_eq!(unbound["reason"], "ACCOUNT_FINGERPRINT_UNBOUND");
    }
    {
        let _g = TestAppStateDirGuard::new(app_state_empty);
        let r_unavail = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
        assert!(r_unavail.ok, "{:?}", r_unavail.error);
        let unavail = r_unavail.data.unwrap();
        assert_eq!(unavail["skipped"], true);
        assert_eq!(unavail["reason"], "ACCOUNT_FINGERPRINT_UNAVAILABLE");
    }

    // First auto probe runs canary, writes cache + quota-probe-status.json, and returns skipped=false.
    let _g_alice = TestAppStateDirGuard::new(app_state_alice);
    let r_auto1 = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
    assert!(r_auto1.ok, "{:?}", r_auto1.error);
    let auto1 = r_auto1.data.unwrap();
    assert_eq!(auto1["skipped"], false);
    assert_eq!(auto1["reason"], "ok");
    assert_eq!(auto1["account_id"], "ultra-a");
    assert!(canary_path.is_file());
    let cache1: Value = serde_json::from_str(&fs::read_to_string(&canary_path).unwrap()).unwrap();
    let verified1 = cache1["verified_at_ms"].as_u64().unwrap();
    assert_eq!(cache1["app_port"], free_ports[1]);
    assert_eq!(cache1["core_pid"], _guard.child.process.pid);
    assert!(cache1["agy_sha256"].as_str().is_some_and(|h| h.len() == 64));
    assert!(
        cache1.get("agy_size").is_none() && cache1.get("agy_mtime_ms").is_none(),
        "canary cache must key on agy.exe SHA-256 only, never on (size, mtime)"
    );

    let status1 = load_auto_probe_status(root, &state_dir).unwrap();
    assert_eq!(status1.last_result, "ok");
    assert_eq!(status1.consecutive_failures, 0);
    assert!(status1.last_success_ms.is_some());
    assert!(status1.next_due_ms.unwrap() > status1.last_attempt_ms);

    // GetUsageLedger surfaces auto_probe_status.
    let gl = execute_action(root, "GetUsageLedger", json!({}));
    assert!(gl.ok);
    assert_eq!(gl.data.unwrap()["auto_probe_status"]["last_result"], "ok");

    // Second run reuses canary cache (verified_at_ms unchanged, even when agy switches to direct-bypass? No, prove by checking verified_at_ms unchanged!).
    thread::sleep(Duration::from_millis(20));
    let r_auto2 = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
    assert!(r_auto2.ok, "{:?}", r_auto2.error);
    let cache2: Value = serde_json::from_str(&fs::read_to_string(&canary_path).unwrap()).unwrap();
    assert_eq!(cache2["verified_at_ms"].as_u64().unwrap(), verified1);

    // force_canary: true MUST re-run canary and refresh verified_at_ms (and catch direct-bypass!).
    fs::write(root.join(".test-agy-mode"), b"direct-bypass").unwrap();
    let r_force_fail = execute_action(
        root,
        "RunAutoUsageQuotaProbe",
        json!({"force_canary": true}),
    );
    assert!(!r_force_fail.ok);
    assert_eq!(
        r_force_fail.error.unwrap().code,
        "QUOTA_CLI_PROXY_UNVERIFIED"
    );
    assert!(!canary_path.exists(), "failed canary must invalidate cache");
    let status_fail = load_auto_probe_status(root, &state_dir).unwrap();
    assert_eq!(status_fail.last_result, "error");
    assert_eq!(status_fail.consecutive_failures, 1);
    assert_eq!(
        status_fail.last_error_code.as_deref(),
        Some("QUOTA_CLI_PROXY_UNVERIFIED")
    );

    // Restoring compliant-proxy and seeding expired (>6h) or mismatched agy_sha256 forces canary rerun.
    fs::write(root.join(".test-agy-mode"), b"compliant-proxy").unwrap();
    let expired = json!({
        "agy_sha256": cache1["agy_sha256"],
        "core_pid": cache1["core_pid"],
        "core_creation_ticks": cache1["core_creation_ticks"],
        "app_port": cache1["app_port"],
        "verified_at_ms": io::now_ms().saturating_sub(6 * 3_600_000 + 5_000)
    });
    fs::write(&canary_path, serde_json::to_vec(&expired).unwrap()).unwrap();
    let r_re = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
    assert!(r_re.ok, "{:?}", r_re.error);
    let cache3: Value = serde_json::from_str(&fs::read_to_string(&canary_path).unwrap()).unwrap();
    assert!(cache3["verified_at_ms"].as_u64().unwrap() > verified1);

    // Mismatched core_creation_ticks (same PID, reused ticks) MUST invalidate cache.
    let wrong_ticks = json!({
        "agy_sha256": cache3["agy_sha256"],
        "core_pid": cache3["core_pid"],
        "core_creation_ticks": cache3["core_creation_ticks"].as_u64().unwrap().saturating_add(1),
        "app_port": cache3["app_port"],
        "verified_at_ms": io::now_ms()
    });
    fs::write(&canary_path, serde_json::to_vec(&wrong_ticks).unwrap()).unwrap();
    let r_ticks = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
    assert!(r_ticks.ok, "{:?}", r_ticks.error);
    let cache_ticks: Value =
        serde_json::from_str(&fs::read_to_string(&canary_path).unwrap()).unwrap();
    assert_eq!(
        cache_ticks["core_creation_ticks"],
        cache1["core_creation_ticks"]
    );

    // Mismatched sha256 or corrupt JSON must re-run canary safely.
    fs::write(&canary_path, b"{corrupt").unwrap();
    let r_corrupt = execute_action(root, "RunAutoUsageQuotaProbe", json!({}));
    assert!(r_corrupt.ok, "{:?}", r_corrupt.error);
    let cache4: Value = serde_json::from_str(&fs::read_to_string(&canary_path).unwrap()).unwrap();
    assert_eq!(cache4["agy_sha256"], cache1["agy_sha256"]);
}

#[test]
fn v16_usage_ledger_lock_blocks_concurrent_writer_and_reclaims_orphan_file() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let state_dir = root.join("data/usage");
    let lock_path = state_dir.join("usage-ledger.lock");

    let lock = acquire_usage_ledger_lock(root, &state_dir, 500).unwrap();
    assert!(lock_path.is_file());
    let busy = acquire_usage_ledger_lock(root, &state_dir, 100);
    assert!(busy.is_err());
    assert_eq!(busy.err().unwrap().code, "CONTROL_BUSY");
    drop(lock);
    assert!(!lock_path.exists(), "lock file must be deleted on drop");

    // Stale orphan file with no OS lock handle is reclaimed cleanly and deleted after drop.
    fs::write(&lock_path, r#"{"pid":999999,"acquired_at_ms":1}"#).unwrap();
    let reclaimed = acquire_usage_ledger_lock(root, &state_dir, 200).unwrap();
    drop(reclaimed);
    assert!(!lock_path.exists());
}

#[test]
fn v16_flat_run_snapshot_folding_and_pool_split_baseline_isolation() {
    // 1. classify_quota_bucket matches Contract v1.6 §3 exactly.
    for g in [
        "gemini-4-neon",
        "Gemini Carbon (High)",
        "gemini-4-helium",
        "gemini-4-hydrogen",
        "gemini-4-argon",
        "gemini-flash-worker-agy",
        "models/gemini-2.5-pro",
    ] {
        assert_eq!(classify_quota_bucket(g), "gemini", "model={g}");
    }
    for p in ["claude-opus-5-5", "claude-sonnet-4-5", "gpt-5", "haiku-4"] {
        assert_eq!(classify_quota_bucket(p), "3p", "model={p}");
    }

    // 2. Flat run folding: 1st & 2nd kept; 3rd & 4th fold into 2nd advancing last_seen_at_ms and baseline.
    let mut file = UsageLedgerFile::default();
    let t0 = 1_760_000_000_000_u64;
    let r = Some("2026-12-20T22:00:00Z".to_string());
    let mk_snap = |id: &str, rem: f64, ts: u64| UsageQuotaSnapshot {
        id: id.into(),
        account_id: "u1".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: rem,
        reset_time_iso: r.clone(),
        recorded_at_ms: ts,
        source: "cli".into(),
        last_seen_at_ms: Some(ts),
    };
    let mk_bl = |g_cost: f64, p_cost: f64| SnapshotBaseline {
        tokens: 1_000,
        cost_usd: g_cost + p_cost,
        gemini_tokens: Some(1_000),
        gemini_cost_usd: Some(g_cost),
        third_party_tokens: Some(0),
        third_party_cost_usd: Some(p_cost),
    };
    append_cli_quota_snapshot_with_folding(&mut file, mk_snap("s1", 90.0, t0), mk_bl(10.0, 0.0));
    append_cli_quota_snapshot_with_folding(
        &mut file,
        mk_snap("s2", 90.0, t0 + 300_000),
        mk_bl(10.002, 0.0),
    );
    assert_eq!(file.quota_snapshots.len(), 2);
    append_cli_quota_snapshot_with_folding(
        &mut file,
        mk_snap("s3", 90.0, t0 + 600_000),
        mk_bl(10.004, 0.0),
    );
    append_cli_quota_snapshot_with_folding(
        &mut file,
        mk_snap("s4", 90.0, t0 + 900_000),
        mk_bl(10.006, 0.0),
    );
    assert_eq!(
        file.quota_snapshots.len(),
        2,
        "flat reads must fold into tail"
    );
    assert_eq!(file.quota_snapshots[0].id, "s1");
    assert_eq!(file.quota_snapshots[1].id, "s2");
    assert_eq!(file.quota_snapshots[1].recorded_at_ms, t0 + 900_000);
    assert_eq!(file.quota_snapshots[1].last_seen_at_ms, Some(t0 + 900_000));
    assert_eq!(file.snapshot_baselines["s2"].gemini_cost_usd, Some(10.006));
    // Drop breaks flat run and appends new entry.
    append_cli_quota_snapshot_with_folding(
        &mut file,
        mk_snap("s5", 88.0, t0 + 1_200_000),
        mk_bl(12.0, 0.0),
    );
    assert_eq!(file.quota_snapshots.len(), 3);

    // 3. Pool isolation + legacy None fallback:
    let fam = UsageAccount {
        id: "u1".into(),
        label: "Ultra".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 33.3,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: Some(400.0),
    };
    let mut mixed = UsageLedgerFile::default();
    for (id, bucket, rem, ts, g_c, p_c) in [
        ("p0", "3p", 100.0, t0, 10.0, 5.0),
        ("p1", "3p", 80.0, t0 + 600_000, 110.0, 5.0), // +$100 Gemini, $0 3P -> 3P my_est_pct must stay 0.0!
    ] {
        mixed.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: "u1".into(),
            bucket: bucket.into(),
            window: "5h".into(),
            remaining_pct: rem,
            reset_time_iso: r.clone(),
            recorded_at_ms: ts,
            source: "cli".into(),
            last_seen_at_ms: None,
        });
        mixed.snapshot_baselines.insert(
            id.into(),
            SnapshotBaseline {
                tokens: 0,
                cost_usd: g_c + p_c,
                gemini_tokens: Some(0),
                gemini_cost_usd: Some(g_c),
                third_party_tokens: Some(0),
                third_party_cost_usd: Some(p_c),
            },
        );
    }
    let (share_3p, bucket_3p) = compute_family_share_for_window(&fam, &mixed, "5h").unwrap();
    assert_eq!(bucket_3p, "3p");
    assert_eq!(share_3p.pool_used_delta_pct, 20.0);
    assert_eq!(
        share_3p.my_est_pct, 0.0,
        "Gemini spend must never leak into 3p pool"
    );
    assert_eq!(share_3p.others_est_pct, 20.0);

    // Legacy None baseline: gemini falls back to total cost_usd, 3p falls back to 0.
    let legacy_bl = SnapshotBaseline {
        tokens: 1_000,
        cost_usd: 15.0,
        ..Default::default()
    };
    assert_eq!(legacy_bl.pool_cost_and_tokens("gemini"), (15.0, 1_000));
    assert_eq!(legacy_bl.pool_cost_and_tokens("3p"), (0.0, 0));
}

#[test]
fn v16_set_usage_solo_window_validation_and_cleanup() {
    let (dir, _) = setup_root();
    let root = dir.path();
    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "u1",
                    "label": "Ultra 1",
                    "tier": "ultra",
                    "is_family_pool": true,
                    "share_budget_pct": 33.3
                }
            })
        )
        .ok
    );

    let t0 = 1_760_000_000_000_u64;
    // Reject <10m, inverted, sensitive note, unknown field, missing account.
    for bad in [
        json!({"op":"add","account_id":"u1","start_ms":t0,"end_ms":t0 + 599_999}),
        json!({"op":"add","account_id":"u1","start_ms":t0 + 1000,"end_ms":t0}),
        json!({"op":"add","account_id":"u1","start_ms":t0,"end_ms":t0 + 3_600_000,"note":"alice@example.com"}),
        json!({"op":"add","account_id":"u1","start_ms":t0,"end_ms":t0 + 3_600_000,"note":"Bearer abc123"}),
        json!({"op":"add","account_id":"u1","start_ms":t0,"end_ms":t0 + 3_600_000,"note":"line\nbreak"}),
        json!({"op":"add","account_id":"missing","start_ms":t0,"end_ms":t0 + 3_600_000}),
        json!({"op":"add","account_id":"u1","start_ms":t0,"end_ms":t0 + 3_600_000,"extra":1}),
    ] {
        let r = execute_action(root, "SetUsageSoloWindow", bad.clone());
        assert!(!r.ok, "expected failure for {bad}");
    }

    // B06: >24h solo windows are now ALLOWED (no 24h cap)!
    let r_long = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({"op":"add","account_id":"u1","start_ms":t0,"end_ms":t0 + 48 * 3_600_000,"note":"两天独享"}),
    );
    assert!(
        r_long.ok,
        "48h solo window must be allowed: {:?}",
        r_long.error
    );
    let long_id = r_long.data.unwrap()["solo_windows"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        execute_action(
            root,
            "SetUsageSoloWindow",
            json!({"op":"remove","id":long_id})
        )
        .ok
    );

    let r_add = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({"op":"add","account_id":"u1","start_ms":t0,"end_ms":t0 + 3_600_000,"note":"凌晨独享"}),
    );
    assert!(r_add.ok, "{:?}", r_add.error);
    let sw_id = r_add.data.unwrap()["solo_windows"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Remove nonexistent fails, remove existing succeeds.
    let r_miss = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({"op":"remove","id":"sw-none"}),
    );
    assert!(!r_miss.ok);
    assert_eq!(r_miss.error.unwrap().code, "USAGE_SOLO_WINDOW_NOT_FOUND");
    let r_rm = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({"op":"remove","id":sw_id}),
    );
    assert!(r_rm.ok, "{:?}", r_rm.error);
    assert!(
        r_rm.data.unwrap()["solo_windows"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // DeleteUsageAccount clears solo_windows owned by that account.
    assert!(
        execute_action(
            root,
            "SetUsageSoloWindow",
            json!({"op":"add","account_id":"u1","start_ms":t0,"end_ms":t0 + 3_600_000})
        )
        .ok
    );
    let r_del = execute_action(root, "DeleteUsageAccount", json!({"account_id":"u1"}));
    assert!(r_del.ok);
    assert!(
        r_del.data.unwrap()["solo_windows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn v16_wls_origin_regression_cross_reset_split_outlier_and_5h_derived_weekly() {
    let empty_app_state = tempfile::tempdir().unwrap();
    let _g = TestAppStateDirGuard::new(empty_app_state.path().to_path_buf());
    let usage = crate::Usage {
        accounts: vec![UsageAccount {
            id: "ultra-fam".into(),
            label: "Ultra".into(),
            tier: "ultra".into(),
            is_family_pool: true,
            share_budget_pct: 33.3,
            auto_match_fingerprint: String::new(),
            manual_weekly_pool_usd: None,
        }],
        ..Default::default()
    };

    let mut file = UsageLedgerFile::default();
    let t0 = 1_760_000_000_000_u64;
    let c1 = "2026-12-20T20:00:00Z";
    let c2 = "2026-12-21T01:00:00Z";
    let wk = "2026-12-26T00:00:00Z";
    let push = |file: &mut UsageLedgerFile,
                id: &str,
                window: &str,
                rem: f64,
                reset: &str,
                ts: u64,
                cost: f64,
                source: &str| {
        file.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: "ultra-fam".into(),
            bucket: "gemini".into(),
            window: window.into(),
            remaining_pct: rem,
            reset_time_iso: Some(reset.into()),
            recorded_at_ms: ts,
            source: source.into(),
            last_seen_at_ms: None,
        });
        file.snapshot_baselines.insert(
            id.into(),
            SnapshotBaseline {
                tokens: 0,
                cost_usd: cost,
                gemini_tokens: Some(0),
                gemini_cost_usd: Some(cost),
                third_party_tokens: Some(0),
                third_party_cost_usd: Some(0.0),
            },
        );
    };

    // Lead-in snap (5m before solo window start) + cross-5h-reset window splits into two clean 5h spans:
    // Span 1: [lead 100%, in1 90%] -> Δx=10, Δy=20 -> cap=200
    // Span 2: [in2 100%, in3 85%] -> Δx=15, Δy=30 -> cap=200
    push(&mut file, "l0", "5h", 100.0, c1, t0 - 300_000, 0.0, "cli");
    push(&mut file, "l1", "5h", 90.0, c1, t0 + 600_000, 20.0, "cli");
    push(
        &mut file,
        "l2",
        "5h",
        100.0,
        c2,
        t0 + 1_200_000,
        20.0,
        "cli",
    );
    push(&mut file, "l3", "5h", 85.0, c2, t0 + 1_800_000, 50.0, "cli");
    // Legacy manual snapshot MUST be ignored by WLS regression!
    push(
        &mut file,
        "man1",
        "5h",
        50.0,
        c2,
        t0 + 2_100_000,
        51.0,
        "manual",
    );
    file.solo_claimed_snapshot_ids.push("man1".into());
    file.solo_windows.push(UsageSoloWindow {
        id: "sw-1".into(),
        account_id: "ultra-fam".into(),
        start_ms: t0,
        start_mode: "exact".into(),
        end_ms: Some(t0 + 3_600_000),
        note: "跨重置独享".into(),
        created_at_ms: t0,
    });
    // Weekly active pair outside sw-1 (NO weekly solo window) -> derives 5h * ratio (4.0 default -> $800)!
    // Builtin Ultra default is now $2400/wk (120/2400 = 5% <= 20%, not truncated).
    push(
        &mut file,
        "w0",
        "weekly",
        100.0,
        wk,
        t0 + 20_000_000,
        0.0,
        "cli",
    );
    push(
        &mut file,
        "w1",
        "weekly",
        80.0,
        wk,
        t0 + 23_600_000,
        120.0,
        "cli",
    );

    let ledger = build_usage_ledger(&usage, &file);
    let acc = &ledger.accounts[0];
    let m5 = acc
        .family_share_models
        .iter()
        .find(|m| m.formula_id == "solo_window_calibrated" && m.window == "5h")
        .unwrap();
    assert_eq!(m5.sample_count, 2);
    assert_eq!(m5.pool_capacity_usd_est, 200.0);
    assert_eq!(m5.calibration_method, "wls_linear");
    assert_eq!(m5.r_squared, Some(1.0));
    assert!(!m5.contamination_warning);
    assert_eq!(
        acc.family_share_5h.as_ref().unwrap().formula_id,
        "solo_window_calibrated"
    );

    let m_builtin_wk = acc
        .family_share_models
        .iter()
        .find(|m| m.formula_id == "builtin_default" && m.window == "weekly")
        .unwrap();
    assert_eq!(m_builtin_wk.pool_capacity_usd_est, 2400.0);
    assert!(!m_builtin_wk.truncated_by_pool_cap);

    let m_derived = acc
        .family_share_models
        .iter()
        .find(|m| m.formula_id == "solo_5h_derived_weekly" && m.window == "weekly")
        .unwrap();
    assert_eq!(m_derived.calibration_method, "derived_from_5h");
    assert_eq!(m_derived.pool_capacity_usd_est, 800.0);
    assert_eq!(m_derived.my_est_pct, 15.0);
    assert_eq!(m_derived.others_est_pct, 5.0);
    assert!(!m_derived.truncated_by_pool_cap);
    assert_eq!(
        acc.family_share_weekly.as_ref().unwrap().formula_id,
        "solo_5h_derived_weekly"
    );

    // One-sided outlier with only 2 total samples (1 clean $200, 1 contaminated $40 -> clean < 2):
    // downweights outlier by 0.1x and sets contamination_warning=true!
    let mut f2 = UsageLedgerFile::default();
    push(&mut f2, "a0", "5h", 100.0, c1, t0, 0.0, "cli");
    push(&mut f2, "a1", "5h", 90.0, c1, t0 + 600_000, 20.0, "cli"); // cap = 200
    push(&mut f2, "a2", "5h", 100.0, c2, t0 + 18_000_000, 20.0, "cli");
    push(&mut f2, "a3", "5h", 80.0, c2, t0 + 18_600_000, 28.0, "cli"); // cap = 40 (outlier!)
    f2.solo_claimed_snapshot_ids = vec!["a1".into(), "a3".into()];
    let l2 = build_usage_ledger(&usage, &f2);
    let m2 = l2.accounts[0]
        .family_share_models
        .iter()
        .find(|m| m.formula_id == "solo_window_calibrated" && m.window == "5h")
        .unwrap();
    assert!(m2.contamination_warning);
    assert!(
        m2.r_squared.is_none(),
        "clean_count < 2 yields r_squared=None"
    );
    assert!(
        m2.pool_capacity_usd_est > 100.0,
        "0.1x downweight must pull capacity above naive ~62, got {}",
        m2.pool_capacity_usd_est
    );

    // Verify AutoProbeStatus default/serde compatibility
    let st = UsageAutoProbeStatus {
        last_attempt_ms: t0,
        last_success_ms: Some(t0),
        next_due_ms: Some(t0 + 300_000),
        last_result: "ok".into(),
        last_error_code: None,
        consecutive_failures: 0,
        interval_min: 5,
    };
    let round: UsageAutoProbeStatus = serde_json::from_value(json!(st)).unwrap();
    assert_eq!(round, st);
}

#[test]
fn b01_parse_optional_nonneg_f64_returns_none_for_invalid_values() {
    assert_eq!(parse_optional_nonneg_f64(None), None);
    assert_eq!(parse_optional_nonneg_f64(Some(&json!(null))), None);
    assert_eq!(parse_optional_nonneg_f64(Some(&json!(-0.5))), None);
    assert_eq!(parse_optional_nonneg_f64(Some(&json!("abc"))), None);
    assert_eq!(parse_optional_nonneg_f64(Some(&json!(0.0))), Some(0.0));
    assert_eq!(parse_optional_nonneg_f64(Some(&json!(12.5))), Some(12.5));
    let stats = parse_account_stats_entry(&json!({
        "attributed_tokens_total": 100,
        "attributed_cost_usd_est": 1.0,
        "gemini_cost_usd_est": -2.5,
        "third_party_cost_usd_est": 3.5
    }));
    assert_eq!(stats.gemini_cost_usd_est, None);
    assert_eq!(stats.third_party_cost_usd_est, Some(3.5));
}

#[test]
fn b01_portable_probe_env_no_server_and_legacy_cli_fallback() {
    let _loopback = crate::control::io::loopback_test_lock();
    let (dir, _) = setup_root();
    let root = dir.path();

    let free_ports = (0..2)
        .map(|_| {
            let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            l.local_addr().unwrap().port()
        })
        .collect::<Vec<_>>();

    let fp = "1039fe33936166ce"; // ("Alice@Example.COM ", " scope-123\n")
    let portable_home = root.join("data/antigravity-home");
    let portable_app_state = portable_home.join("AppData/Roaming/Antigravity");
    fs::create_dir_all(&portable_app_state).unwrap();
    fs::write(
        portable_app_state.join("app_storage.json"),
        r#"{"agy.onboarding.lastLoginUsername":"Alice@Example.COM "}"#,
    )
    .unwrap();
    fs::write(
        portable_app_state.join("credential-user-scope"),
        " scope-123\n",
    )
    .unwrap();

    let mut s = Settings::default();
    s.portable.enabled = true;
    s.portable.home_dir = "data/antigravity-home".into();
    s.portable.force_file_token_storage = true;
    s.portable.preserve_dev_toolchains = true;
    s.proxy.firefox_port = free_ports[0];
    s.proxy.app_port = free_ports[1];
    s.usage.quota_auto_cli = true;
    s.usage.accounts = vec![UsageAccount {
        id: "portable-a".into(),
        label: "Portable A".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 50.0,
        auto_match_fingerprint: fp.into(),
        manual_weekly_pool_usd: None,
    }];
    fs::write(
        root.join("config.toml"),
        toml::to_string_pretty(&s).unwrap(),
    )
    .unwrap();

    // Install mock core + ONLY legacy cli/agy.exe (runtime/cli/agy.exe absent) to test fallback.
    let mihomo_exe = root.join("runtime/bin/mihomo.exe");
    fs::create_dir_all(mihomo_exe.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &mihomo_exe).unwrap();
    let ready_file = root.join(".mock-core-ready");
    let stop_file = root.join(".mock-core-stop");
    let child = win32::spawn_retained(
        &mihomo_exe,
        &[
            "--mock-core".into(),
            free_ports[1].to_string(),
            ready_file.to_string_lossy().into_owned(),
            stop_file.to_string_lossy().into_owned(),
        ],
        root,
        true,
    )
    .unwrap();
    let _guard = MockCoreGuard { child, stop_file };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready_file.exists() {
        assert!(Instant::now() < deadline, "mock core failed to listen");
        thread::sleep(Duration::from_millis(10));
    }
    let ctx = Context::new(root).unwrap();
    ctx.write_identity(Kind::Core, &_guard.child.process, json!({}))
        .unwrap();

    // Verify default conv/brain dirs resolve inside portable home when unset.
    assert!(
        ctx.usage_conv_dir()
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase()
            .ends_with(r"data\antigravity-home\.gemini\antigravity\conversations")
    );
    assert!(
        ctx.usage_brain_dir()
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase()
            .ends_with(r"data\antigravity-home\.gemini\antigravity\brain")
    );

    let legacy_agy = root.join("cli/agy.exe");
    fs::create_dir_all(legacy_agy.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &legacy_agy).unwrap();
    fs::write(root.join(".test-agy-mode"), b"compliant-proxy").unwrap();
    fs::write(root.join(".test-agy-capture-enabled"), b"1").unwrap();

    let resp = execute_action(
        root,
        "ProbeUsageQuotaCli",
        json!({"account_id": "portable-a"}),
    );
    assert!(resp.ok, "{:?}", resp.error);
    let cap: Value =
        serde_json::from_str(&fs::read_to_string(root.join(".test-agy-capture.json")).unwrap())
            .unwrap();
    assert_eq!(cap["no_server"], true);
    assert_eq!(cap["disable_auto_update"], "true");
    assert_eq!(cap["ci"], "true");
    assert_eq!(cap["force_file"], "true");
    assert_eq!(
        cap["userprofile"].as_str().unwrap().to_ascii_lowercase(),
        crate::absolute(root, "data/antigravity-home")
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase()
    );
    assert!(
        cap["appdata"]
            .as_str()
            .unwrap()
            .replace('/', "\\")
            .to_ascii_lowercase()
            .ends_with(r"data\antigravity-home\appdata\roaming")
    );
    assert!(
        cap["localappdata"]
            .as_str()
            .unwrap()
            .replace('/', "\\")
            .to_ascii_lowercase()
            .ends_with(r"data\antigravity-home\appdata\local")
    );
    assert!(
        cap["host_dir"]
            .as_str()
            .unwrap()
            .replace('/', "\\")
            .to_ascii_lowercase()
            .ends_with(r"data\antigravity-home\.agy-desktop-host")
    );
    assert!(!cap["cargo_home"].as_str().unwrap_or_default().is_empty());
    assert!(!cap["rustup_home"].as_str().unwrap_or_default().is_empty());
}

#[test]
fn b06_flexible_datetime_parser_matrix() {
    use crate::parse_flexible_datetime_ms;

    // 2026-12-21T17:00:00Z == 2026-12-22T01:00:00+08:00
    let expected = parse_flexible_datetime_ms("2026-12-21T17:00:00Z", 0).unwrap();
    for valid in [
        "2026-12-21T17:00:00Z",
        "2026-12-21t17:00:00z",
        "2026-12-22T01:00:00+08:00",
        "2026-12-22T01:00:00+0800",
        "2026-12-22T01:00",
        "2026-12-22T01:00:00",
        "2026-12-22 01:00",
        "2026-12-22 01:00:00",
        "2026/12/22 01:00",
        "2026-12-22_01:00",
        "  2026-12-22 01:00:00.000  ",
    ] {
        assert_eq!(
            parse_flexible_datetime_ms(valid, 480),
            Some(expected),
            "valid input failed: {valid}"
        );
    }
    assert_eq!(
        parse_flexible_datetime_ms("2026-12-22T01:00:00.123456789Z", 0),
        Some(parse_flexible_datetime_ms("2026-12-22T01:00:00Z", 0).unwrap() + 123)
    );
    assert!(parse_flexible_datetime_ms("2024-02-29T00:00:00Z", 0).is_some());
    for invalid in [
        "",
        "not-a-date",
        "2026-12/22 01:00",     // mixed separators
        "2026-02-29 01:00",     // non-leap year
        "2026-12-22T23:59:60Z", // leap second rejected
        "2026-12-22T01:00:00+25:00",
        "2026-12-22 01:00 extra",
        "1969-12-31T23:59:59Z",            // pre-epoch rejected
        "2026-12-22T01:00:00.Z",           // empty fractional digits
        "2026-12-22T01:00:00.1234567890Z", // >9 fractional digits
        "2026-1-2 01:00",                  // non 4-2-2
        "2026年12月22日 01:00",            // non-ASCII
    ] {
        assert_eq!(
            parse_flexible_datetime_ms(invalid, 480),
            None,
            "invalid input accepted: {invalid}"
        );
    }
}

#[test]
fn b06_cli_not_signed_in_detection_and_get_cli_integration_metadata_only() {
    assert!(is_cli_not_signed_in_output(
        b"",
        b"Error: You are not logged into Antigravity. Please run 'agy.exe login'."
    ));
    assert!(is_cli_not_signed_in_output(b"Please sign in first", b""));
    assert!(!is_cli_not_signed_in_output(b"", b"connection refused"));

    let (dir, _) = setup_root();
    let root = dir.path();
    let mut s = Settings::default();
    s.portable.enabled = true;
    s.portable.home_dir = "data/antigravity-home".into();
    s.portable.force_file_token_storage = true;
    fs::write(
        root.join("config.toml"),
        toml::to_string_pretty(&s).unwrap(),
    )
    .unwrap();

    // Create dummy agy.exe + ag-cli.exe (no token file yet -> not_signed_in)
    let cli_exe = root.join("runtime/cli/agy.exe");
    fs::create_dir_all(cli_exe.parent().unwrap()).unwrap();
    fs::write(&cli_exe, b"fake-cli").unwrap();
    fs::write(root.join("ag-cli.exe"), b"fake-shim").unwrap();

    let r1 = execute_action(root, "GetCliIntegration", json!({}));
    assert!(r1.ok, "{:?}", r1.error);
    let d1 = r1.data.unwrap();
    assert_eq!(d1["shim_present"], true);
    assert_eq!(d1["cli_present"], true);
    assert_eq!(d1["portable_enabled"], true);
    assert_eq!(d1["force_file_token_storage"], true);
    assert_eq!(d1["app_module_enabled"], true);
    assert_eq!(d1["cli_token_file_present"], false);
    assert_eq!(d1["cli_auth_state"], "not_signed_in");
    assert!(
        d1["login_command"]
            .as_str()
            .unwrap()
            .contains("--ag-no-server login --no-browser")
    );
    assert!(
        d1["pebrel_command"]
            .as_str()
            .unwrap()
            .contains("ag-cli.exe")
    );

    // Create synthetic non-empty token file metadata fixture (contains sentinel string that must NEVER appear in output)
    let token_file = root.join("data/antigravity-home/.gemini/antigravity-oauth-token-unified");
    fs::create_dir_all(token_file.parent().unwrap()).unwrap();
    fs::write(&token_file, b"DO_NOT_READ_OR_EMIT_THIS_SENTINEL").unwrap();
    let r2 = execute_action(root, "GetCliIntegration", json!({}));
    assert!(r2.ok, "{:?}", r2.error);
    let raw = serde_json::to_string(&r2.data).unwrap();
    assert!(!raw.contains("DO_NOT_READ_OR_EMIT_THIS_SENTINEL"));
    assert_eq!(r2.data.unwrap()["cli_auth_state"], "signed_in");
}

#[test]
fn b06_per_account_solo_timeline_unbounded_update_close_overlap_and_dual_track() {
    let (dir, _) = setup_root();
    let root = dir.path();
    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "acc-a",
                    "label": "Ultra A",
                    "tier": "ultra",
                    "is_family_pool": true,
                    "share_budget_pct": 50.0
                }
            })
        )
        .ok
    );
    assert!(
        execute_action(
            root,
            "SaveUsageAccount",
            json!({
                "account": {
                    "id": "acc-b",
                    "label": "Ultra B",
                    "tier": "ultra",
                    "is_family_pool": true,
                    "share_budget_pct": 50.0,
                    "manual_weekly_pool_usd": 1200.0
                }
            })
        )
        .ok
    );

    // Seed earliest snapshot anchor for acc-a
    let t0 = 1_760_000_000_000_u64;
    let ledger_path = root.join("data/usage/usage-ledger.json");
    let mut lf = load_ledger_file(root, &ledger_path).unwrap();
    lf.account_fingerprint_anchors.insert("acc-a".into(), t0);
    save_ledger_file(root, &ledger_path, &mut lf).unwrap();

    // Start unbounded solo from fingerprint_zero on acc-a
    let r_open = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({
            "op": "add",
            "account_id": "acc-a",
            "start_mode": "fingerprint_zero",
            "unbounded": true,
            "note": "持续独享"
        }),
    );
    assert!(r_open.ok, "{:?}", r_open.error);
    let sw_a_id = r_open.data.as_ref().unwrap()["solo_windows"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        r_open.data.as_ref().unwrap()["solo_windows"][0]["start_ms"],
        t0
    );
    assert_eq!(
        r_open.data.as_ref().unwrap()["solo_windows"][0]["start_mode"],
        "fingerprint_zero"
    );
    assert!(r_open.data.as_ref().unwrap()["solo_windows"][0]["end_ms"].is_null());

    // Second unbounded or overlapping window on SAME account MUST fail with USAGE_SOLO_WINDOW_OVERLAP
    let r_dup = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({"op":"add","account_id":"acc-a","start_ms":t0 + 600_000,"unbounded":true}),
    );
    assert!(!r_dup.ok);
    assert_eq!(r_dup.error.unwrap().code, "USAGE_SOLO_WINDOW_OVERLAP");

    // Overlapping unbounded window on DIFFERENT account (acc-b) MUST SUCCEED (strictly independent!)
    let r_b = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({
            "op": "add",
            "account_id": "acc-b",
            "start_iso": "2025-10-09T09:00:00Z",
            "unbounded": true
        }),
    );
    assert!(
        r_b.ok,
        "different account must allow independent timeline: {:?}",
        r_b.error
    );

    // Update note on acc-a
    let r_upd = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({"op":"update","id":sw_a_id,"note":"已更新备注"}),
    );
    assert!(r_upd.ok, "{:?}", r_upd.error);
    assert!(
        r_upd.data.unwrap()["solo_windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == sw_a_id && w["note"] == "已更新备注")
    );

    // Close active solo on acc-a with any positive span (e.g., +60s)
    let r_close = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({"op":"close_active","account_id":"acc-a","end_ms":t0 + 60_000}),
    );
    assert!(r_close.ok, "{:?}", r_close.error);
    let closed_win = r_close.data.unwrap()["solo_windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == sw_a_id)
        .cloned()
        .unwrap();
    assert_eq!(closed_win["end_ms"], t0 + 60_000);

    // Verify dual-track defaults persisted: acc-a -> $2400, acc-b -> manual $1200
    let r_ledger = execute_action(root, "GetUsageLedger", json!({}));
    assert!(r_ledger.ok);
    let accs = r_ledger.data.unwrap()["accounts"]
        .as_array()
        .unwrap()
        .clone();
    let acc_a = accs.iter().find(|a| a["id"] == "acc-a").unwrap();
    let acc_b = accs.iter().find(|a| a["id"] == "acc-b").unwrap();
    assert!(acc_a.get("manual_weekly_pool_usd").is_none());
    assert_eq!(acc_a["effective_manual_weekly_pool_usd"], 2400.0);
    assert_eq!(acc_b["manual_weekly_pool_usd"], 1200.0);
    assert_eq!(acc_b["effective_manual_weekly_pool_usd"], 1200.0);
}

#[test]
fn b06_exact_solo_mode_and_zero_usage_anomaly_alert_excluded_from_wls() {
    let empty_app_state = tempfile::tempdir().unwrap();
    let _g = TestAppStateDirGuard::new(empty_app_state.path().to_path_buf());
    let usage = crate::Usage {
        accounts: vec![UsageAccount {
            id: "ultra-solo-live".into(),
            label: "Ultra Live".into(),
            tier: "ultra".into(),
            is_family_pool: true,
            share_budget_pct: 50.0,
            auto_match_fingerprint: String::new(),
            manual_weekly_pool_usd: Some(2000.0),
        }],
        ..Default::default()
    };
    let mut file = UsageLedgerFile::default();
    let t0 = 1_760_000_000_000_u64;
    let c1 = "2026-12-20T20:00:00Z";
    let push = |f: &mut UsageLedgerFile, id: &str, rem: f64, ts: u64, tokens: u64, cost: f64| {
        f.quota_snapshots.push(UsageQuotaSnapshot {
            id: id.into(),
            account_id: "ultra-solo-live".into(),
            bucket: "gemini".into(),
            window: "5h".into(),
            remaining_pct: rem,
            reset_time_iso: Some(c1.into()),
            recorded_at_ms: ts,
            source: "cli".into(),
            last_seen_at_ms: None,
        });
        f.snapshot_baselines.insert(
            id.into(),
            SnapshotBaseline {
                tokens,
                cost_usd: cost,
                gemini_tokens: Some(tokens),
                gemini_cost_usd: Some(cost),
                third_party_tokens: Some(0),
                third_party_cost_usd: Some(0.0),
            },
        );
    };
    // Clean solo segment: 100% -> 90%, local spent $50 (implies cap = $500 / 5h)
    push(&mut file, "s0", 100.0, t0, 0, 0.0);
    push(&mut file, "s1", 90.0, t0 + 600_000, 10_000_000, 50.0);
    // Anomalous zero-usage drop inside solo: 90% -> 80%, local spent 0 tokens / $0.00!
    push(&mut file, "s2", 80.0, t0 + 1_200_000, 10_000_000, 50.0);
    file.solo_windows.push(UsageSoloWindow {
        id: "sw-open".into(),
        account_id: "ultra-solo-live".into(),
        start_ms: t0,
        start_mode: "exact".into(),
        end_ms: None,
        note: "持续独享".into(),
        created_at_ms: t0,
    });

    let ledger =
        crate::build_usage_ledger_with_context_at(&usage, &file, None, None, t0 + 1_800_000);
    let acc = &ledger.accounts[0];
    assert!(acc.is_currently_solo);
    assert_eq!(acc.active_solo_window_id.as_deref(), Some("sw-open"));

    // Anomaly detected and recorded
    assert_eq!(acc.solo_anomalies.len(), 1);
    assert_eq!(acc.solo_anomalies[0].quota_drop_pct, 10.0);
    assert_eq!(acc.solo_anomalies[0].local_tokens, 0);

    // Track A (`manual_reference`) and Track B (`solo_window_calibrated`) both present and separated.
    // Anomalous segment [s1, s2] MUST be excluded so WLS capacity equals exact $500.0!
    let m_manual = acc
        .family_share_models
        .iter()
        .find(|m| m.formula_id == "manual_reference" && m.window == "5h")
        .unwrap();
    assert_eq!(m_manual.pool_capacity_usd_est, 500.0);
    let m_solo = acc
        .family_share_models
        .iter()
        .find(|m| m.formula_id == "solo_window_calibrated" && m.window == "5h")
        .unwrap();
    assert_eq!(m_solo.pool_capacity_usd_est, 500.0);
    assert_eq!(m_solo.sample_count, 1);

    // Active solo mode trusts official deduction (exact_solo)
    let f5 = acc.family_share_5h.as_ref().unwrap();
    assert_eq!(f5.precision, "exact_solo");
    assert_eq!(f5.my_est_pct, f5.pool_used_delta_pct);
    assert_eq!(f5.others_est_pct, 0.0);
}

#[test]
fn r02_n01_update_settings_modules_usage_syncs_langpack_runtime_immediately() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let rt_path = root.join("data/state/langpack-runtime.json");
    fs::create_dir_all(rt_path.parent().unwrap()).unwrap();
    fs::write(&rt_path, r#"{"settings":{"modules":{"usage":true}}}"#).unwrap();
    let r = execute_action(
        root,
        "UpdateSettings",
        json!({"key": "modules.usage", "value": false}),
    );
    assert!(r.ok, "{:?}", r.error);
    let rt: Value = serde_json::from_str(&fs::read_to_string(&rt_path).unwrap()).unwrap();
    assert_eq!(rt["settings"]["modules"]["usage"], false);
    let gated = execute_action(root, "GetUsageLedger", json!({}));
    assert!(!gated.ok);
    assert_eq!(gated.error.unwrap().code, "MODULE_DISABLED");
}

#[test]
fn b06_probe_quota_cli_not_signed_in_returns_dedicated_code_without_canary_cache() {
    let _loopback = crate::control::io::loopback_test_lock();
    let (dir, _) = setup_root();
    let root = dir.path();

    let free_ports = (0..2)
        .map(|_| {
            let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            l.local_addr().unwrap().port()
        })
        .collect::<Vec<_>>();

    let mut s = Settings::default();
    s.portable.enabled = true;
    s.portable.home_dir = "data/antigravity-home".into();
    s.portable.force_file_token_storage = true;
    s.proxy.firefox_port = free_ports[0];
    s.proxy.app_port = free_ports[1];
    s.usage.quota_auto_cli = true;
    s.usage.accounts = vec![UsageAccount {
        id: "unauth-cli".into(),
        label: "Unauth CLI".into(),
        tier: "ultra".into(),
        is_family_pool: false,
        share_budget_pct: 100.0,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: None,
    }];
    fs::write(
        root.join("config.toml"),
        toml::to_string_pretty(&s).unwrap(),
    )
    .unwrap();

    let mihomo_exe = root.join("runtime/bin/mihomo.exe");
    fs::create_dir_all(mihomo_exe.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &mihomo_exe).unwrap();
    let ready_file = root.join(".mock-core-ready");
    let stop_file = root.join(".mock-core-stop");
    let child = win32::spawn_retained(
        &mihomo_exe,
        &[
            "--mock-core".into(),
            free_ports[1].to_string(),
            ready_file.to_string_lossy().into_owned(),
            stop_file.to_string_lossy().into_owned(),
        ],
        root,
        true,
    )
    .unwrap();
    let _guard = MockCoreGuard { child, stop_file };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready_file.exists() {
        assert!(Instant::now() < deadline, "mock core failed to listen");
        thread::sleep(Duration::from_millis(10));
    }
    let ctx = Context::new(root).unwrap();
    ctx.write_identity(Kind::Core, &_guard.child.process, json!({}))
        .unwrap();

    let agy_exe = root.join("runtime/cli/agy.exe");
    fs::create_dir_all(agy_exe.parent().unwrap()).unwrap();
    fs::copy(stub_binary(), &agy_exe).unwrap();
    fs::write(root.join(".test-agy-mode"), b"not-signed-in").unwrap();

    let resp = execute_action(
        root,
        "ProbeUsageQuotaCli",
        json!({"account_id": "unauth-cli"}),
    );
    assert!(!resp.ok);
    assert_eq!(resp.error.unwrap().code, "QUOTA_CLI_NOT_SIGNED_IN");
    assert!(
        !root.join("data/usage/quota-canary-cache.json").exists(),
        "canary cache must NOT be written on unauthenticated early exit"
    );
}

#[test]
fn r03_f03_status_cli_ready_recognizes_legacy_cli_path() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let mut s = Settings::default();
    s.modules.app = false;
    s.paths.cli = "runtime/cli/agy.exe".into();
    fs::write(
        root.join("config.toml"),
        toml::to_string_pretty(&s).unwrap(),
    )
    .unwrap();

    // Absent everywhere -> both Status.cli_ready and GetCliIntegration.cli_present are false.
    let st_missing = execute_action(root, "Status", json!({}));
    assert!(st_missing.ok);
    assert_eq!(st_missing.status.unwrap()["cli_ready"], false);
    let integ_missing = execute_action(root, "GetCliIntegration", json!({}));
    assert!(integ_missing.ok);
    assert_eq!(integ_missing.data.unwrap()["cli_present"], false);

    // Present only at legacy cli/agy.exe -> both must report true.
    let legacy_cli = root.join("cli/agy.exe");
    fs::create_dir_all(legacy_cli.parent().unwrap()).unwrap();
    fs::write(&legacy_cli, b"legacy-cli-stub").unwrap();

    let st_legacy = execute_action(root, "Status", json!({}));
    assert!(st_legacy.ok);
    assert_eq!(st_legacy.status.unwrap()["cli_ready"], true);
    let integ_legacy = execute_action(root, "GetCliIntegration", json!({}));
    assert!(integ_legacy.ok);
    assert_eq!(integ_legacy.data.unwrap()["cli_present"], true);
}

#[test]
fn r03_f04_close_active_closes_active_bounded_solo_window_and_validates_bounds() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let mut s = Settings::default();
    s.usage.accounts = vec![UsageAccount {
        id: "solo-bounded".into(),
        label: "Solo Bounded".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 50.0,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: None,
    }];
    fs::write(
        root.join("config.toml"),
        toml::to_string_pretty(&s).unwrap(),
    )
    .unwrap();

    let now = io::now_ms();
    let start_ms = now - 3_600_000;
    let future_end_ms = now + 7_200_000;
    let add_resp = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({
            "op": "add",
            "account_id": "solo-bounded",
            "start_ms": start_ms,
            "end_ms": future_end_ms,
            "note": "bounded active"
        }),
    );
    assert!(add_resp.ok, "add failed: {:?}", add_resp.error);

    let ledger_before = execute_action(root, "GetUsageLedger", json!({}));
    assert!(ledger_before.ok);
    let data_before = ledger_before.data.unwrap();
    let acc_before = data_before["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "solo-bounded")
        .unwrap();
    assert_eq!(acc_before["is_currently_solo"], true);
    let active_id = acc_before["active_solo_window_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Closing the active bounded window explicitly at `close_ms` inside (start, future_end).
    let close_ms = now;
    let close_resp = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({
            "op": "close_active",
            "account_id": "solo-bounded",
            "end_ms": close_ms,
            "note": "closed early"
        }),
    );
    assert!(close_resp.ok, "close_active failed: {:?}", close_resp.error);
    let data_after = close_resp.data.unwrap();
    let acc_after = data_after["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "solo-bounded")
        .unwrap();
    assert_eq!(acc_after["is_currently_solo"], false);
    assert!(acc_after["active_solo_window_id"].is_null());
    let win_after = data_after["solo_windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == active_id)
        .unwrap();
    assert_eq!(win_after["end_ms"].as_u64(), Some(close_ms));
    assert_eq!(win_after["note"], "closed early");

    // Calling close_active again when no window is active must return USAGE_SOLO_WINDOW_NOT_FOUND.
    let close_again = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({
            "op": "close_active",
            "account_id": "solo-bounded"
        }),
    );
    assert!(!close_again.ok);
    assert_eq!(
        close_again.error.unwrap().code,
        "USAGE_SOLO_WINDOW_NOT_FOUND"
    );

    // Unbounded window with explicit end_ms <= start_ms must still return CONFIG_INVALID.
    let add_unbounded = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({
            "op": "add",
            "account_id": "solo-bounded",
            "start_ms": future_end_ms + 60_000,
            "unbounded": true
        }),
    );
    assert!(
        add_unbounded.ok,
        "add unbounded failed: {:?}",
        add_unbounded.error
    );
    let invalid_close = execute_action(
        root,
        "SetUsageSoloWindow",
        json!({
            "op": "close_active",
            "account_id": "solo-bounded",
            "end_ms": future_end_ms
        }),
    );
    assert!(!invalid_close.ok);
    assert_eq!(invalid_close.error.unwrap().code, "CONFIG_INVALID");
}

#[test]
fn b08_delete_usage_quota_snapshot_removes_only_target_and_handles_not_found() {
    let (dir, _) = setup_root();
    let root = dir.path();
    let mut s = Settings::default();
    s.usage.accounts = vec![UsageAccount {
        id: "ultra-main".into(),
        label: "Ultra Main".into(),
        tier: "ultra".into(),
        is_family_pool: true,
        share_budget_pct: 50.0,
        auto_match_fingerprint: String::new(),
        manual_weekly_pool_usd: None,
    }];
    fs::write(
        root.join("config.toml"),
        toml::to_string_pretty(&s).unwrap(),
    )
    .unwrap();

    let state_dir = root.join("data/usage");
    fs::create_dir_all(&state_dir).unwrap();
    let ledger_path = state_dir.join("usage-ledger.json");
    let now = io::now_ms();
    let mut ledger = UsageLedgerFile::default();
    ledger.quota_snapshots.push(UsageQuotaSnapshot {
        id: "snap-keep".into(),
        account_id: "ultra-main".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 90.0,
        reset_time_iso: None,
        recorded_at_ms: now - 600_000,
        source: "cli".into(),
        last_seen_at_ms: Some(now - 600_000),
    });
    ledger.quota_snapshots.push(UsageQuotaSnapshot {
        id: "snap-del".into(),
        account_id: "ultra-main".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 98.83,
        reset_time_iso: None,
        recorded_at_ms: now - 60_000,
        source: "cli".into(),
        last_seen_at_ms: Some(now - 60_000),
    });
    ledger
        .snapshot_baselines
        .insert("snap-keep".into(), SnapshotBaseline::default());
    ledger
        .snapshot_baselines
        .insert("snap-del".into(), SnapshotBaseline::default());
    ledger.solo_claimed_snapshot_ids = vec!["snap-keep".into(), "snap-del".into()];
    ledger
        .session_accounts
        .insert("sess-keep".into(), "ultra-main".into());
    save_ledger_file(root, &ledger_path, &mut ledger).unwrap();

    // Validation errors: empty id, unknown field, missing id.
    let empty_id = execute_action(root, "DeleteUsageQuotaSnapshot", json!({"id": "   "}));
    assert!(!empty_id.ok);
    assert_eq!(empty_id.error.unwrap().code, "CONFIG_INVALID");

    let extra_field = execute_action(
        root,
        "DeleteUsageQuotaSnapshot",
        json!({"id": "snap-del", "extra": true}),
    );
    assert!(!extra_field.ok);
    assert_eq!(extra_field.error.unwrap().code, "INPUT_JSON");

    let missing = execute_action(root, "DeleteUsageQuotaSnapshot", json!({"id": "no-such"}));
    assert!(!missing.ok);
    assert_eq!(missing.error.unwrap().code, "USAGE_SNAPSHOT_NOT_FOUND");

    // Happy path: deletes only snap-del and its baseline + solo claim.
    let ok_del = execute_action(root, "DeleteUsageQuotaSnapshot", json!({"id": "snap-del"}));
    assert!(ok_del.ok, "{:?}", ok_del.error);
    let data = ok_del.data.unwrap();
    assert_eq!(data["deleted_id"], "snap-del");
    assert_eq!(data["account_id"], "ultra-main");
    assert_eq!(data["bucket"], "gemini");
    assert_eq!(data["window"], "5h");
    assert_eq!(data["baseline_removed"], true);
    assert_eq!(data["solo_claim_removed"], true);
    assert_eq!(data["remaining_snapshots"], 1);
    assert_eq!(
        data["ledger"]["quota_snapshots"].as_array().unwrap().len(),
        1
    );

    let persisted = load_ledger_file(root, &ledger_path).unwrap();
    assert_eq!(persisted.quota_snapshots.len(), 1);
    assert_eq!(persisted.quota_snapshots[0].id, "snap-keep");
    assert!(persisted.snapshot_baselines.contains_key("snap-keep"));
    assert!(!persisted.snapshot_baselines.contains_key("snap-del"));
    assert_eq!(persisted.solo_claimed_snapshot_ids, vec!["snap-keep"]);
    assert_eq!(
        persisted
            .session_accounts
            .get("sess-keep")
            .map(String::as_str),
        Some("ultra-main")
    );

    // Repeating deletion fails cleanly with USAGE_SNAPSHOT_NOT_FOUND.
    let second = execute_action(root, "DeleteUsageQuotaSnapshot", json!({"id": "snap-del"}));
    assert!(!second.ok);
    assert_eq!(second.error.unwrap().code, "USAGE_SNAPSHOT_NOT_FOUND");

    // Disabled usage module fails closed with MODULE_DISABLED.
    s.modules.usage = false;
    fs::write(
        root.join("config.toml"),
        toml::to_string_pretty(&s).unwrap(),
    )
    .unwrap();
    let disabled = execute_action(root, "DeleteUsageQuotaSnapshot", json!({"id": "snap-keep"}));
    assert!(!disabled.ok);
    assert_eq!(disabled.error.unwrap().code, "MODULE_DISABLED");
}

/// Minimal `.exe`-like byte fixtures for the canary cache, built locally in this process only:
/// the canary negative proxy test provably fails closed without any live CLI.
#[cfg(test)]
mod r05_f02_canary_cache {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::UNIX_EPOCH;

    static FIXTURE_SEQ: AtomicU64 = AtomicU64::new(0);

    const CORE_PID: u32 = 4_096;
    const CORE_TICKS: u64 = 133_000_000_000_000_001;
    const APP_PORT: u16 = 5_789;
    const VERIFIED_AT_MS: u64 = 1_700_000_000_000;

    fn fixture_dir(tag: &str) -> PathBuf {
        let n = FIXTURE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ag-r05-f02-{}-{}-{}", tag, std::process::id(), n));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_fixture(path: &Path, bytes: &[u8], mtime_ms: u64) -> (u64, u64) {
        fs::write(path, bytes).unwrap();
        let stamp = UNIX_EPOCH + std::time::Duration::from_millis(mtime_ms);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        let meta = fs::metadata(path).unwrap();
        let mtime = meta
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        (meta.len(), mtime)
    }

    fn write_cache_json(state_dir: &Path, body: Value) {
        fs::write(
            state_dir.join(super::QUOTA_CANARY_CACHE_FILENAME),
            serde_json::to_vec_pretty(&body).unwrap(),
        )
        .unwrap();
    }

    fn write_cache_for_exe(state_dir: &Path, agy_exe: &Path) -> Value {
        let sha = crate::hash_file(agy_exe).unwrap();
        let body = json!({
            "agy_sha256": sha,
            "core_pid": CORE_PID,
            "core_creation_ticks": CORE_TICKS,
            "app_port": APP_PORT,
            "verified_at_ms": VERIFIED_AT_MS,
        });
        write_cache_json(state_dir, body.clone());
        body
    }

    #[test]
    fn r05_f02_canary_cache_hit_always_verifies_agy_sha256_and_rejects_same_size_mtime_swap() {
        let root = fixture_dir("swap");
        let state_dir = root.join("data").join("usage");
        fs::create_dir_all(&state_dir).unwrap();
        let agy_exe = root.join("agy.exe");
        let original: Vec<u8> = (0..4096u32)
            .map(|i| (i.wrapping_mul(37) & 0xff) as u8)
            .collect();
        let mut swapped = original.clone();
        // Same byte length, flipped middle byte: identical size, identical mtime, different content.
        swapped[2048] ^= 0xff;
        assert_ne!(original, swapped);

        let stamp_ms = 1_700_000_500_000u64;
        let (orig_size, orig_mtime) = write_fixture(&agy_exe, &original, stamp_ms);
        let cache_body = write_cache_for_exe(&state_dir, &agy_exe);
        let now_ms = VERIFIED_AT_MS + 60_000;
        assert!(
            crate::control::usage::canary_cache_hit_for_test(
                &state_dir, &agy_exe, CORE_PID, CORE_TICKS, APP_PORT, now_ms,
            ),
            "matching content identity with fresh core/port/TTL must hit"
        );

        // Swap the executable payload in place while pinning `(size, mtime)` back to the same
        // values. Under the removed `(size, mtime)` key this was a cache hit; a content-keyed
        // cache must miss and force a fresh canary run.
        fs::write(&agy_exe, &swapped).unwrap();
        let (swap_size, swap_mtime) = write_fixture(&agy_exe, &swapped, stamp_ms);
        assert_eq!(
            swap_size, orig_size,
            "fixture must not change the file size"
        );
        assert_eq!(
            swap_mtime, orig_mtime,
            "fixture must not change the file mtime"
        );
        assert_ne!(
            crate::hash_file(&agy_exe).unwrap(),
            cache_body["agy_sha256"].as_str().unwrap(),
            "swap must change the SHA-256"
        );
        assert!(
            !crate::control::usage::canary_cache_hit_for_test(
                &state_dir, &agy_exe, CORE_PID, CORE_TICKS, APP_PORT, now_ms,
            ),
            "same (size, mtime) but different bytes must never hit the canary cache"
        );

        // Restoring the original bytes reappears as a hit, proving the mismatch is content-driven.
        write_fixture(&agy_exe, &original, stamp_ms);
        assert!(crate::control::usage::canary_cache_hit_for_test(
            &state_dir, &agy_exe, CORE_PID, CORE_TICKS, APP_PORT, now_ms,
        ));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn r05_f02_canary_cache_cheap_gates_and_malformed_entries_fail_closed() {
        let root = fixture_dir("gates");
        let state_dir = root.join("data").join("usage");
        fs::create_dir_all(&state_dir).unwrap();
        let agy_exe = root.join("agy.exe");
        let bytes: Vec<u8> = (0..512u32).map(|i| (i & 0xff) as u8).collect();
        write_fixture(&agy_exe, &bytes, 1_700_000_600_000);
        let cache_body = write_cache_for_exe(&state_dir, &agy_exe);
        let sha = cache_body["agy_sha256"].as_str().unwrap().to_string();

        let hit = |pid: u32, ticks: u64, port: u16, now_ms: u64| {
            crate::control::usage::canary_cache_hit_for_test(
                &state_dir, &agy_exe, pid, ticks, port, now_ms,
            )
        };
        assert!(hit(CORE_PID, CORE_TICKS, APP_PORT, VERIFIED_AT_MS + 1));
        // Cheap gates reject before the content hash is even read.
        assert!(!hit(CORE_PID + 1, CORE_TICKS, APP_PORT, VERIFIED_AT_MS + 1));
        assert!(!hit(CORE_PID, CORE_TICKS + 1, APP_PORT, VERIFIED_AT_MS + 1));
        assert!(!hit(CORE_PID, CORE_TICKS, APP_PORT + 1, VERIFIED_AT_MS + 1));
        assert!(!hit(CORE_PID, CORE_TICKS, APP_PORT, VERIFIED_AT_MS - 1));
        assert!(!hit(
            CORE_PID,
            CORE_TICKS,
            APP_PORT,
            VERIFIED_AT_MS + super::QUOTA_CANARY_CACHE_TTL_MS + 1
        ));
        assert!(hit(
            CORE_PID,
            CORE_TICKS,
            APP_PORT,
            VERIFIED_AT_MS + super::QUOTA_CANARY_CACHE_TTL_MS
        ));

        // A legacy cache JSON carrying the removed `(size, mtime)` key still deserializes (unknown
        // fields are ignored) and is keyed only by the SHA-256; the rest is unaffected.
        let legacy = json!({
            "agy_sha256": sha,
            "agy_size": 512u64,
            "agy_mtime_ms": 1_700_000_600_000u64,
            "core_pid": CORE_PID,
            "core_creation_ticks": CORE_TICKS,
            "app_port": APP_PORT,
            "verified_at_ms": VERIFIED_AT_MS,
        });
        write_cache_json(&state_dir, legacy);
        assert!(hit(CORE_PID, CORE_TICKS, APP_PORT, VERIFIED_AT_MS + 1));

        // Malformed hash shapes and corrupt JSON fail closed (cache rejected, canary re-runs).
        for bad_sha in [
            String::new(),
            "deadbeef".to_string(),
            sha.to_uppercase(),
            format!("{sha}00"),
            "z".repeat(64),
        ] {
            write_cache_json(
                &state_dir,
                json!({
                    "agy_sha256": bad_sha,
                    "core_pid": CORE_PID,
                    "core_creation_ticks": CORE_TICKS,
                    "app_port": APP_PORT,
                    "verified_at_ms": VERIFIED_AT_MS,
                }),
            );
            assert!(!hit(CORE_PID, CORE_TICKS, APP_PORT, VERIFIED_AT_MS + 1));
        }
        fs::write(
            state_dir.join(super::QUOTA_CANARY_CACHE_FILENAME),
            b"{not-json",
        )
        .unwrap();
        assert!(!hit(CORE_PID, CORE_TICKS, APP_PORT, VERIFIED_AT_MS + 1));

        // Missing cache, missing or unreadable executable and a zero `core_creation_ticks` all miss.
        fs::remove_file(state_dir.join(super::QUOTA_CANARY_CACHE_FILENAME)).unwrap();
        assert!(!hit(CORE_PID, CORE_TICKS, APP_PORT, VERIFIED_AT_MS + 1));
        let mut zero_body = cache_body.clone();
        zero_body["core_creation_ticks"] = json!(0);
        write_cache_json(&state_dir, zero_body);
        assert!(!hit(CORE_PID, 0, APP_PORT, VERIFIED_AT_MS + 1));
        write_cache_for_exe(&state_dir, &agy_exe);
        fs::remove_file(&agy_exe).unwrap();
        assert!(
            !hit(CORE_PID, CORE_TICKS, APP_PORT, VERIFIED_AT_MS + 1),
            "unreadable executable must fail closed"
        );

        fs::remove_dir_all(&root).unwrap();
    }

    /// Drives the exact shared production decision and observes its reusable hash, the
    /// one-shot cache read on stale cheap gates, and the `force_canary` no-cache-read path.
    #[test]
    fn r05_f02_shared_decision_reuses_hash_and_force_canary_never_reads_cache() {
        let root = fixture_dir("decision");
        let state_dir = root.join("data").join("usage");
        fs::create_dir_all(&state_dir).unwrap();
        let agy_exe = root.join("agy.exe");
        let bytes: Vec<u8> = (0..1024u32)
            .map(|i| (i.wrapping_mul(11) & 0xff) as u8)
            .collect();
        write_fixture(&agy_exe, &bytes, 1_700_000_700_000);
        write_cache_for_exe(&state_dir, &agy_exe);
        let sha = crate::hash_file(&agy_exe).unwrap();
        let now_ms = VERIFIED_AT_MS + 30_000;

        // Production path: a hit reports the hash it computed, matching the executable's
        // content identity, so the caller never needs to hash the file again.
        let hit = crate::control::usage::canary_cache_decision_for_test(
            &state_dir, &agy_exe, CORE_PID, CORE_TICKS, APP_PORT, now_ms, false,
        );
        assert!(hit.hit, "fresh matching identity must hit");
        assert_eq!(
            hit.agy_sha256.as_deref(),
            Some(sha.as_str()),
            "a hit must expose the hash it computed for reuse"
        );

        // `force_canary` must not read the cache at all, so a force decision is a clean miss
        // even while a perfectly valid cache file is present.
        let forced = crate::control::usage::canary_cache_decision_for_test(
            &state_dir, &agy_exe, CORE_PID, CORE_TICKS, APP_PORT, now_ms, true,
        );
        assert!(!forced.hit, "force_canary must never reuse the cache");
        assert_eq!(forced.agy_sha256, None, "force_canary must not hash");

        // A stale cheap gate (wrong port) must also avoid hashing; a decision from the wrapper
        // reports no hash because the comparison stage was never reached.
        let stale = crate::control::usage::canary_cache_decision_for_test(
            &state_dir,
            &agy_exe,
            CORE_PID,
            CORE_TICKS,
            APP_PORT + 1,
            now_ms,
            false,
        );
        assert!(!stale.hit);
        assert_eq!(stale.agy_sha256, None, "cheap-gate failure must not hash");

        // The wrapper and the production path share one evaluator, so a corrupt cache that the
        // wrapper rejects is rejected by the same shared decision, not a parallel copy.
        fs::write(
            state_dir.join(super::QUOTA_CANARY_CACHE_FILENAME),
            b"{broken",
        )
        .unwrap();
        let corrupt = crate::control::usage::canary_cache_decision_for_test(
            &state_dir, &agy_exe, CORE_PID, CORE_TICKS, APP_PORT, now_ms, false,
        );
        assert!(!corrupt.hit);
        assert_eq!(corrupt.agy_sha256, None);

        fs::remove_dir_all(&root).unwrap();
    }

    /// Drives the production `Context::decide_canary_cache` method (the exact call
    /// `probe_quota_cli_exec` makes) against a fixture root, so a shortcut reintroduced only at
    /// the production call site is caught by this test rather than only by the wrapper.
    #[test]
    fn r05_f02_context_production_decision_rejects_swap_and_reuses_hash() {
        let (dir, context) = setup_root();
        let root = dir.path();
        let state_dir = root.join("data").join("usage");
        fs::create_dir_all(&state_dir).unwrap();
        let agy_exe = root.join("agy.exe");
        let original: Vec<u8> = (0..2048u32)
            .map(|i| (i.wrapping_mul(29) & 0xff) as u8)
            .collect();
        let mut swapped = original.clone();
        swapped[1024] ^= 0xff;
        let stamp_ms = 1_700_000_800_000u64;
        write_fixture(&agy_exe, &original, stamp_ms);
        write_cache_for_exe(&state_dir, &agy_exe);
        let sha = crate::hash_file(&agy_exe).unwrap();
        let now_ms = VERIFIED_AT_MS + 45_000;

        // The production method hits and returns the hash it computed for reuse.
        let hit = context.decide_canary_cache(CanaryCacheQuery {
            state_dir: &state_dir,
            agy_exe: &agy_exe,
            core_pid: CORE_PID,
            core_creation_ticks: CORE_TICKS,
            app_port: APP_PORT,
            now_ms,
            force_canary: false,
        });
        assert!(hit.hit, "production decision must hit a matching cache");
        assert_eq!(hit.agy_sha256.as_deref(), Some(sha.as_str()));

        // Same-size, same-mtime payload swap: the production call site must miss and must not
        // report a hash (cheap gates passed, so it hashed, but the comparison rejected it).
        write_fixture(&agy_exe, &swapped, stamp_ms);
        let swapped_decision = context.decide_canary_cache(CanaryCacheQuery {
            state_dir: &state_dir,
            agy_exe: &agy_exe,
            core_pid: CORE_PID,
            core_creation_ticks: CORE_TICKS,
            app_port: APP_PORT,
            now_ms,
            force_canary: false,
        });
        assert!(
            !swapped_decision.hit,
            "production decision must reject a same-(size, mtime) byte swap"
        );
        assert_eq!(
            swapped_decision.agy_sha256.as_deref(),
            Some(crate::hash_file(&agy_exe).unwrap().as_str()),
            "the production path must still expose the hash it computed"
        );

        // `force_canary` at the production method never reuses the cache.
        write_fixture(&agy_exe, &original, stamp_ms);
        let forced = context.decide_canary_cache(CanaryCacheQuery {
            state_dir: &state_dir,
            agy_exe: &agy_exe,
            core_pid: CORE_PID,
            core_creation_ticks: CORE_TICKS,
            app_port: APP_PORT,
            now_ms,
            force_canary: true,
        });
        assert!(!forced.hit);
        assert_eq!(forced.agy_sha256, None);

        fs::remove_dir_all(root).unwrap();
    }
}
