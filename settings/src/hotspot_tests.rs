use super::*;
use std::{
    fs,
    sync::{Arc, Mutex},
};
#[derive(Clone, Copy, Default)]
enum GatewayMode {
    #[default]
    Ready,
    DelayedReady(usize),
    NeverReadyApipa,
    NeverReadyEmpty,
}
#[derive(Default)]
struct State {
    calls: Vec<&'static str>,
    live: bool,
    on: bool,
    bad_identity: bool,
    missing_profile: bool,
    profile_checks: usize,
    profile_ready_after: usize,
    exit_on_profile_check: Option<usize>,
    gateway_mode: GatewayMode,
    gateway_checks: usize,
}
struct Mock {
    admin: bool,
    fail: &'static str,
    missing: bool,
    transition: bool,
    state: Mutex<State>,
}
impl Mock {
    fn new(fail: &'static str) -> Arc<Self> {
        Arc::new(Self {
            admin: true,
            fail,
            missing: false,
            transition: false,
            state: Mutex::new(State::default()),
        })
    }
    fn step(&self, op: &'static str) -> Result<()> {
        self.state.lock().unwrap().calls.push(op);
        if self.fail == op {
            Err(error("MOCK_FAILURE", "模拟系统失败。"))
        } else {
            Ok(())
        }
    }
}
impl HotspotSystem for Mock {
    fn is_admin(&self) -> bool {
        self.admin
    }
    fn spawn(&self, p: &Plan, commit: &dyn Fn(&Sidecar) -> Result<()>) -> Result<Sidecar> {
        self.step("spawn")?;
        self.state.lock().unwrap().live = true;
        let child = Sidecar {
            pid: 4_000_000_001,
            exe: p.exe.clone(),
            creation_ticks: 7,
            config_path: p.config.clone(),
            config_sha256: crate::hash_file(&p.config)?,
            source_guid: String::new(),
            mode: p.options.mode.clone(),
            root: p.root.clone(),
            options: p.options.clone(),
            environment: None,
        };
        if let Err(e) = commit(&child) {
            self.state.lock().unwrap().live = false;
            return Err(e);
        }
        Ok(child)
    }
    fn owns(&self, _: &Sidecar) -> bool {
        let s = self.state.lock().unwrap();
        s.live && !s.bad_identity
    }
    fn stop_child(&self, c: &Sidecar) -> Result<()> {
        self.step("stop_child")?;
        if !self.owns(c) && self.state.lock().unwrap().live {
            return Err(error("HOTSPOT_IDENTITY", "模拟 PID 复用，禁止停止。"));
        }
        self.state.lock().unwrap().live = false;
        Ok(())
    }
    fn prepare_adapter(&self, _: &Sidecar, _: Duration) -> Result<String> {
        self.step("adapter")?;
        Ok("00000000-0000-0000-0000-000000000001".into())
    }
    fn has_profile(&self, _: &str) -> Result<bool> {
        let mut state = self.state.lock().unwrap();
        state.profile_checks += 1;
        if state
            .exit_on_profile_check
            .is_some_and(|check| state.profile_checks >= check)
        {
            state.live = false;
            return Ok(false);
        }
        Ok(!self.missing
            && !state.missing_profile
            && state.profile_checks > state.profile_ready_after)
    }
    fn observe(&self, guid: &str) -> Result<Observation> {
        if guid.is_empty() {
            return Err(error("HOTSPOT_IDENTITY", "模拟拒绝空 GUID。"));
        }
        if !self.has_profile(guid)? {
            return Err(error("HOTSPOT_SOURCE_MISSING", "模拟网卡已消失。"));
        }
        let s = self.state.lock().unwrap();
        Ok(Observation {
            state: if s.on {
                if self.transition {
                    "in_transition"
                } else {
                    "on"
                }
            } else {
                "off"
            }
            .into(),
            clients: 2,
            max_clients: 8,
        })
    }
    fn capture_environment(&self) -> Result<Environment> {
        self.step("capture")?;
        Ok(Environment {
            peerless: Some(1),
            public_timeout: None,
        })
    }
    fn apply_environment(&self, _: &Sidecar) -> Result<()> {
        self.step("apply")
    }
    fn restore_environment(&self, _: &Sidecar) -> Result<()> {
        self.step("restore")
    }
    fn configure(&self, c: &Sidecar) -> Result<()> {
        assert_eq!(c.options.passphrase, "SyntheticPass123");
        self.step("configure")
    }
    fn start(&self, _: &str, _: Duration) -> Result<()> {
        self.step("start")?;
        self.state.lock().unwrap().on = true;
        Ok(())
    }
    fn stop(&self, _: &str, _: Duration) -> Result<()> {
        self.step("stop")?;
        self.state.lock().unwrap().on = false;
        Ok(())
    }
    fn gateway_status(&self, _: &str) -> Result<(bool, String)> {
        let mut s = self.state.lock().unwrap();
        s.gateway_checks += 1;
        if !s.on {
            return Ok((false, String::new()));
        }
        match s.gateway_mode {
            GatewayMode::Ready => Ok((true, "192.168.137.1".into())),
            GatewayMode::DelayedReady(after) => {
                if s.gateway_checks > after {
                    Ok((true, "192.168.137.1".into()))
                } else {
                    Ok((false, "169.254.x.x".into()))
                }
            }
            GatewayMode::NeverReadyApipa => Ok((false, "169.254.x.x".into())),
            GatewayMode::NeverReadyEmpty => Ok((false, String::new())),
        }
    }
    fn restart_icssvc(&self, _: Duration) -> Result<()> {
        self.step("restart_icssvc")
    }
}
fn context(mock: Arc<Mock>) -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = Settings::default();
    settings.modules.hotspot = true;
    settings.hotspot.mode = "normal".into();
    settings.hotspot.passphrase = "SyntheticPass123".into();
    settings.lifecycle.start_timeout_ms = 1000;
    settings.lifecycle.stop_timeout_ms = 1000;
    fs::write(
        dir.path().join("config.toml"),
        toml::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();
    let mut c = Context::new(dir.path()).unwrap();
    c.hotspot_system = mock;
    (dir, c)
}
#[test]
fn hotspot_nonadmin_has_no_machine_side_effects() {
    let mock = Arc::new(Mock {
        admin: false,
        ..Mock {
            admin: true,
            fail: "",
            missing: false,
            transition: false,
            state: Mutex::new(State::default()),
        }
    });
    let (_dir, mut c) = context(mock.clone());
    assert_eq!(c.start_hotspot(None).unwrap_err().code, "ADMIN_REQUIRED");
    assert_eq!(c.stop_hotspot().unwrap_err().code, "ADMIN_REQUIRED");
    assert!(mock.state.lock().unwrap().calls.is_empty());
}
#[test]
fn hotspot_normal_roundtrip_has_exact_order_and_no_password_in_status_or_identity() {
    let mock = Mock::new("");
    let (dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    assert_eq!(c.hotspot_status()["hotspot_session_active"], true);
    assert_eq!(c.hotspot_status()["hotspot_state"], "on");
    assert_eq!(
        c.set_hotspot_mode("proxy").unwrap_err().code,
        "HOTSPOT_RUNNING"
    );
    assert!(
        !fs::read_to_string(c.hotspot_path().unwrap())
            .unwrap()
            .contains("SyntheticPass123")
    );
    assert!(!c.hotspot_status().to_string().contains("SyntheticPass123"));
    let response = super::super::dispatch(&mut c, "GetSettings", json!({})).unwrap();
    assert!(
        !serde_json::to_string(&response)
            .unwrap()
            .contains("SyntheticPass123")
    );
    c.stop_proxy_hotspot().unwrap();
    assert!(
        mock.state.lock().unwrap().live,
        "normal hotspot survives StopAll core cleanup"
    );
    c.stop_hotspot().unwrap();
    assert_eq!(c.hotspot_status()["hotspot_session_active"], false);
    assert!(!c.hotspot_path().unwrap().exists());
    assert_eq!(
        mock.state.lock().unwrap().calls,
        vec![
            "spawn",
            "adapter",
            "capture",
            "apply",
            "configure",
            "start",
            "stop",
            "restore",
            "stop_child"
        ]
    );
    assert!(dir.path().is_dir());
}
#[test]
fn hotspot_proxy_requires_verified_main_core_before_spawning() {
    let mock = Mock::new("");
    let (_dir, mut c) = context(mock.clone());
    assert_eq!(
        c.start_hotspot(Some("proxy")).unwrap_err().code,
        "HOTSPOT_CORE_REQUIRED"
    );
    assert!(mock.state.lock().unwrap().calls.is_empty());
}
#[test]
fn hotspot_missing_profile_waits_to_deadline_then_rolls_back_without_fallback() {
    let mock = Mock::new("");
    mock.state.lock().unwrap().missing_profile = true;
    let (_dir, mut c) = context(mock.clone());
    let started = Instant::now();
    assert_eq!(
        c.start_hotspot(None).unwrap_err().code,
        "HOTSPOT_SOURCE_MISSING"
    );
    assert!(started.elapsed() >= Duration::from_millis(900));
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(!mock.state.lock().unwrap().live);
    assert_eq!(
        mock.state.lock().unwrap().calls,
        vec!["spawn", "adapter", "stop_child"]
    );
    assert!(!c.hotspot_path().unwrap().exists());
}
#[test]
fn hotspot_start_waits_for_delayed_profile_publication() {
    let mock = Mock::new("");
    mock.state.lock().unwrap().profile_ready_after = 2;
    let (_dir, mut context) = context(mock.clone());
    context.start_hotspot(None).unwrap();
    assert!(mock.state.lock().unwrap().profile_checks >= 3);
    context.stop_hotspot().unwrap();
}

#[test]
fn hotspot_start_aborts_when_owned_sidecar_exits_during_profile_wait() {
    let mock = Mock::new("");
    {
        let mut state = mock.state.lock().unwrap();
        state.exit_on_profile_check = Some(2);
        state.profile_ready_after = 2;
    }
    let (_dir, mut context) = context(mock.clone());
    assert_eq!(
        context.start_hotspot(None).unwrap_err().code,
        "HOTSPOT_CORE_EXITED"
    );
    let state = mock.state.lock().unwrap();
    assert!(state.profile_checks >= 2);
    assert!(!state.live);
    assert!(!context.hotspot_path().unwrap().exists());
}
#[test]
fn hotspot_failures_at_each_stage_stop_child_and_restore_environment() {
    for stage in ["spawn", "adapter", "capture", "apply", "configure", "start"] {
        let mock = Mock::new(stage);
        let (_dir, mut c) = context(mock.clone());
        assert_eq!(
            c.start_hotspot(None).unwrap_err().code,
            "MOCK_FAILURE",
            "{stage}"
        );
        let state = mock.state.lock().unwrap();
        assert!(!state.live, "{stage}");
        if ["apply", "configure", "start"].contains(&stage) {
            assert!(state.calls.contains(&"restore"), "{stage}");
        }
        assert!(!c.hotspot_path().unwrap().exists(), "{stage}");
    }
}
#[test]
fn hotspot_transition_timeout_is_bounded_and_rolled_back() {
    let mock = Arc::new(Mock {
        transition: true,
        ..Mock {
            admin: true,
            fail: "",
            missing: false,
            transition: false,
            state: Mutex::new(State::default()),
        }
    });
    let (_dir, mut c) = context(mock.clone());
    let start = Instant::now();
    assert_eq!(
        c.start_hotspot(None).unwrap_err().code,
        "HOTSPOT_TRANSITION_BUSY"
    );
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(!mock.state.lock().unwrap().live);
}
#[test]
fn hotspot_pid_reuse_keeps_identity_and_never_stops_foreign_process() {
    let mock = Mock::new("");
    let (_dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    mock.state.lock().unwrap().bad_identity = true;
    assert_eq!(c.stop_hotspot().unwrap_err().code, "HOTSPOT_IDENTITY");
    assert!(mock.state.lock().unwrap().live);
    assert!(c.hotspot_path().unwrap().exists());
}
#[test]
fn hotspot_proxy_guard_and_stopall_order_with_mock_only() {
    let mock = Mock::new("");
    let (_dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    let mut child = c.hotspot_record().unwrap().unwrap();
    child.mode = "proxy".into();
    child.options.mode = "proxy".into();
    c.save_hotspot(&child).unwrap();
    assert_eq!(c.stop_proxy().unwrap_err().code, "HOTSPOT_IN_USE");
    let result = super::super::dispatch(&mut c, "StopAll", json!({}));
    assert!(result.is_ok());
    assert!(!mock.state.lock().unwrap().live);
    assert!(!c.hotspot_path().unwrap().exists());
}

#[test]
fn normal_dns_applies_only_to_normal_sidecar() {
    let settings = Settings::default();
    let mut options = settings.hotspot.clone();
    for dns in [
        "223.5.5.5",
        " 192.0.2.53:53 ",
        "192.0.2.53:53#DIRECT",
        "https://dns.example.org/dns-query",
        "system",
    ] {
        options.normal_dns = dns.into();
        options.mode = "normal".into();
        let normal = sidecar_config(&settings, &options, "fake-secret");
        assert_eq!(normal["dns"]["nameserver"], json!([dns.trim()]));
        options.mode = "proxy".into();
        let proxy = sidecar_config(&settings, &options, "fake-secret");
        assert_eq!(
            proxy["dns"]["nameserver"],
            json!(["https://1.1.1.1/dns-query#RESI"])
        );
    }
}

#[test]
fn hotspot_generated_sidecars_have_explicit_no_host_route_takeover() {
    let settings = Settings::default();
    for mode in ["proxy", "normal"] {
        let mut options = settings.hotspot.clone();
        options.mode = mode.into();
        let v = sidecar_config(&settings, &options, "fake-secret");
        assert_eq!(v["tun"]["auto-route"], false);
        assert_eq!(v["tun"]["auto-detect-interface"], false);
        assert_eq!(
            v["lan-allowed-ips"],
            json!(["127.0.0.1/8", "192.168.137.0/24"])
        );
        assert_eq!(v["tun"]["strict-route"], false);
        assert_eq!(v["tun"]["device"], "HotspotTUN");
        assert_eq!(
            v["rules"][0],
            if mode == "proxy" {
                "MATCH,RESI"
            } else {
                "MATCH,DIRECT"
            }
        );
        if mode == "proxy" {
            assert_eq!(v["proxies"][0]["server"], "127.0.0.1");
            assert!(v["proxies"][0].get("password").is_none());
        }
    }
}

#[test]
fn hotspot_identity_matches_pid_creation_executable_and_config_together() {
    let (_dir, mut c) = context(Mock::new(""));
    c.start_hotspot(None).unwrap();
    let child = read_hotspot_record(&c.root, &c.effective.paths.state)
        .unwrap()
        .unwrap();
    let process = win32::Process {
        pid: child.pid,
        parent: 0,
        exe: child.exe.clone(),
        creation_ticks: child.creation_ticks,
        args: vec![
            child.exe.to_string_lossy().into_owned(),
            "-f".into(),
            child.config_path.to_string_lossy().into_owned(),
        ],
    };
    assert!(matches_process(&child, &process));
    let mut other = process.clone();
    other.pid += 1;
    assert!(!matches_process(&child, &other));
    let mut other = process.clone();
    other.creation_ticks += 1;
    assert!(!matches_process(&child, &other));
    let mut other = process.clone();
    other.exe = c.root.join("another.exe");
    assert!(!matches_process(&child, &other));
    let mut other = process;
    other.args[2] = c
        .root
        .join("data/state/proxy/main.json")
        .to_string_lossy()
        .into_owned();
    assert!(!matches_process(&child, &other));
    c.stop_hotspot().unwrap();
}

#[test]
fn hotspot_record_cannot_claim_main_core_configuration() {
    let mock = Mock::new("");
    let (_dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    let child = read_hotspot_record(&c.root, &c.effective.paths.state)
        .unwrap()
        .unwrap();
    let mut forged = child.clone();
    forged.config_path = c.root.join("data/state/proxy/main.json");
    c.save_hotspot(&forged).unwrap();
    let before = mock.state.lock().unwrap().calls.clone();
    assert_eq!(c.stop_hotspot().unwrap_err().code, "HOTSPOT_IDENTITY");
    assert_eq!(mock.state.lock().unwrap().calls, before);
    c.save_hotspot(&child).unwrap();
    c.stop_hotspot().unwrap();
}

#[test]
fn hotspot_partial_restore_failure_still_reaps_child_and_keeps_recovery_record() {
    let mock = Mock::new("restore");
    let (_dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    assert_eq!(c.hotspot_status()["hotspot_session_active"], true);
    assert_eq!(c.stop_hotspot().unwrap_err().code, "MOCK_FAILURE");
    assert!(c.hotspot_path().unwrap().exists());
    let state = mock.state.lock().unwrap();
    assert!(!state.live);
    assert!(state.calls.ends_with(&["stop", "restore", "stop_child"]));
    drop(state);
    assert_eq!(c.hotspot_status()["hotspot_session_active"], true);
    assert_eq!(c.start_hotspot(None).unwrap_err().code, "HOTSPOT_RUNNING");
    c.hotspot_system = Mock::new("");
    c.stop_hotspot().unwrap();
    assert_eq!(c.hotspot_status()["hotspot_session_active"], false);
    assert!(!c.hotspot_path().unwrap().exists());
}

#[test]
fn hotspot_empty_or_missing_guid_recovery_is_reported_and_cleanable() {
    for empty_guid in [true, false] {
        let mock = Mock::new("");
        let (_dir, mut c) = context(mock.clone());
        c.start_hotspot(None).unwrap();
        let mut child = c.hotspot_record().unwrap().unwrap();
        if empty_guid {
            child.source_guid.clear();
            child.environment = None;
        }
        c.save_hotspot(&child).unwrap();
        {
            let mut state = mock.state.lock().unwrap();
            state.live = false;
            state.on = false;
            state.missing_profile = true;
        }
        assert_eq!(c.hotspot_status()["hotspot_session_active"], true);
        assert_eq!(c.hotspot_status()["hotspot_core_pid"], 0);
        if !empty_guid {
            assert_eq!(c.hotspot_status()["hotspot_state"], "unavailable");
        }
        assert_eq!(c.start_hotspot(None).unwrap_err().code, "HOTSPOT_RUNNING");
        c.stop_hotspot().unwrap();
        assert_eq!(c.hotspot_status()["hotspot_session_active"], false);
        assert!(!c.hotspot_path().unwrap().exists());
    }
}

#[test]
fn hotspot_status_and_get_hotspot_expose_corrupt_recovery_record() {
    let (_dir, mut c) = context(Mock::new(""));
    let path = c.hotspot_path().unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"{").unwrap();

    let status = c.hotspot_status();
    assert_eq!(status["hotspot_session_active"], false);
    assert_eq!(status["hotspot_state"], "unavailable");
    assert_eq!(status["hotspot_error"]["code"], "HOTSPOT_IDENTITY");
    let (_, data) = super::super::dispatch(&mut c, "GetHotspot", json!({})).unwrap();
    let data = data.unwrap();
    assert_eq!(data["hotspot_session_active"], false);
    assert_eq!(data["hotspot_error"]["code"], "HOTSPOT_IDENTITY");
}

#[test]
fn hotspot_gateway_status_reports_ready_apipa_and_skips_when_off() {
    let mock = Mock::new("");
    let (_dir, mut c) = context(mock.clone());
    // When hotspot is off, gateway_status must NOT be queried.
    let off = c.hotspot_status();
    assert_eq!(off["hotspot_gateway_ready"], false);
    assert_eq!(off["hotspot_gateway_ip"], "");
    assert_eq!(mock.state.lock().unwrap().gateway_checks, 0);

    c.start_hotspot(None).unwrap();
    let ready = c.hotspot_status();
    assert_eq!(ready["hotspot_gateway_ready"], true);
    assert_eq!(ready["hotspot_gateway_ip"], "192.168.137.1");

    mock.state.lock().unwrap().gateway_mode = GatewayMode::NeverReadyApipa;
    let apipa = c.hotspot_status();
    assert_eq!(apipa["hotspot_state"], "on");
    assert_eq!(apipa["hotspot_gateway_ready"], false);
    assert_eq!(apipa["hotspot_gateway_ip"], "169.254.x.x");

    c.stop_hotspot().unwrap();
    let checks_before = mock.state.lock().unwrap().gateway_checks;
    let after_stop = c.hotspot_status();
    assert_eq!(after_stop["hotspot_gateway_ready"], false);
    assert_eq!(after_stop["hotspot_gateway_ip"], "");
    assert_eq!(mock.state.lock().unwrap().gateway_checks, checks_before);
}

#[test]
fn hotspot_start_waits_for_delayed_gateway_and_rolls_back_on_timeout() {
    // Delayed ready succeeds within bounded window
    let mock = Mock::new("");
    mock.state.lock().unwrap().gateway_mode = GatewayMode::DelayedReady(2);
    let (_dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    assert!(mock.state.lock().unwrap().gateway_checks >= 3);
    assert_eq!(c.hotspot_status()["hotspot_gateway_ready"], true);
    c.stop_hotspot().unwrap();

    // Never ready (APIPA and empty) rolls back and returns HOTSPOT_GATEWAY_NOT_READY
    for mode in [GatewayMode::NeverReadyApipa, GatewayMode::NeverReadyEmpty] {
        let mock = Mock::new("");
        mock.state.lock().unwrap().gateway_mode = mode;
        let (_dir, mut c) = context(mock.clone());
        let started = Instant::now();
        assert_eq!(
            c.start_hotspot(None).unwrap_err().code,
            "HOTSPOT_GATEWAY_NOT_READY"
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        let state = mock.state.lock().unwrap();
        assert!(!state.live);
        assert!(!state.on);
        assert!(state.calls.ends_with(&["stop", "restore", "stop_child"]));
        assert!(!c.hotspot_path().unwrap().exists());
    }
}

#[test]
fn hotspot_reset_exact_order_and_nonadmin_guard() {
    let non_admin = Arc::new(Mock {
        admin: false,
        fail: "",
        missing: false,
        transition: false,
        state: Mutex::new(State::default()),
    });
    let (_dir0, mut c0) = context(non_admin.clone());
    assert_eq!(c0.reset_hotspot(None).unwrap_err().code, "ADMIN_REQUIRED");
    assert!(non_admin.state.lock().unwrap().calls.is_empty());

    let mock = Mock::new("");
    let (_dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    mock.state.lock().unwrap().calls.clear();

    c.reset_hotspot(None).unwrap();
    assert_eq!(
        mock.state.lock().unwrap().calls,
        vec![
            "stop",
            "restore",
            "stop_child",
            "restart_icssvc",
            "spawn",
            "adapter",
            "capture",
            "apply",
            "configure",
            "start"
        ]
    );
    assert_eq!(c.hotspot_status()["hotspot_state"], "on");
    assert_eq!(c.hotspot_status()["hotspot_gateway_ready"], true);
    c.stop_hotspot().unwrap();
}

#[test]
fn hotspot_reset_recovers_half_residual_session_and_rejects_bad_mode() {
    let mock = Mock::new("");
    let (_dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    assert_eq!(
        c.reset_hotspot(Some("invalid")).unwrap_err().code,
        "HOTSPOT_MODE"
    );
    // Simulate user turning off hotspot via Windows Quick Settings (half-residual session:
    // WinRT state is already "off", but identity & sidecar remain).
    {
        let mut s = mock.state.lock().unwrap();
        s.on = false;
        s.calls.clear();
    }
    assert_eq!(c.hotspot_status()["hotspot_session_active"], true);
    assert_eq!(c.hotspot_status()["hotspot_state"], "off");
    c.reset_hotspot(None).unwrap();
    assert_eq!(c.hotspot_status()["hotspot_state"], "on");
    assert_eq!(c.hotspot_status()["hotspot_gateway_ready"], true);
    assert_eq!(
        mock.state.lock().unwrap().calls,
        vec![
            "stop",
            "restore",
            "stop_child",
            "restart_icssvc",
            "spawn",
            "adapter",
            "capture",
            "apply",
            "configure",
            "start"
        ]
    );
    c.stop_hotspot().unwrap();
}

#[test]
fn hotspot_reset_proxy_mode_without_main_core_cleans_and_restarts_icssvc_without_direct_fallback() {
    let mock = Mock::new("");
    let (_dir, mut c) = context(mock.clone());
    c.start_hotspot(None).unwrap();
    mock.state.lock().unwrap().calls.clear();

    assert_eq!(
        c.reset_hotspot(Some("proxy")).unwrap_err().code,
        "HOTSPOT_CORE_REQUIRED"
    );
    let state = mock.state.lock().unwrap();
    assert!(!state.live);
    assert!(!state.on);
    assert_eq!(
        state.calls,
        vec!["stop", "restore", "stop_child", "restart_icssvc"]
    );
    assert!(!c.hotspot_path().unwrap().exists());
}

#[test]
fn f04_legacy_v074_hotspot_sidecar_identity_is_recognized_and_stopped() {
    let mock = Mock::new("");
    let (dir, mut c) = context(mock.clone());
    let legacy_cfg = dir.path().join("proxy/runtime/hotspot/sidecar.json");
    fs::create_dir_all(legacy_cfg.parent().unwrap()).unwrap();
    fs::write(&legacy_cfg, b"{}").unwrap();
    let legacy_record = Sidecar {
        pid: 4242,
        creation_ticks: 99,
        exe: c.effective.paths.mihomo.clone().into(),
        config_path: legacy_cfg.clone(),
        config_sha256: "0".repeat(64),
        source_guid: "legacy-guid".into(),
        root: c.root.clone(),
        mode: "proxy".into(),
        options: Hotspot {
            mode: "proxy".into(),
            ..Hotspot::default()
        },
        environment: None,
    };
    c.save_hotspot(&legacy_record).unwrap();
    {
        let mut s = mock.state.lock().unwrap();
        s.live = true;
        s.on = true;
    }

    let loaded = read_hotspot_record(&c.root, &c.effective.paths.state)
        .unwrap()
        .expect("legacy sidecar must be accepted");
    assert_eq!(loaded.config_path, legacy_cfg);
    assert_eq!(loaded.pid, 4242);

    // Also accepted when config still points at unmigrated v0.7.4 state path.
    let loaded_unmigrated = read_hotspot_record(&c.root, "proxy/runtime/state")
        .unwrap()
        .expect("legacy sidecar must be accepted with legacy state path");
    assert_eq!(loaded_unmigrated.pid, 4242);

    // Cleanup via stop_hotspot recognizes and clears the legacy identity.
    c.stop_hotspot().unwrap();
    assert!(!c.hotspot_path().unwrap().exists());
}
