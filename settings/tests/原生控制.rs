#![cfg(windows)]
mod support;
use ag_settings::{
    Profile,
    control::{ACTIONS, ControlResponse},
};
use serde_json::json;
use std::{
    collections::BTreeSet,
    fs,
    net::TcpListener,
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    process::Command,
    thread,
};
use support::Fixture;

#[test]
fn all_24_actions_keep_native_envelope_and_utf8_contract() {
    let f = Fixture::new();
    for action in [
        "Status",
        "GetSettings",
        "ValidateSettings",
        "ReloadSettings",
        "ListProfiles",
        "GetIntegrity",
        "Verify",
    ] {
        f.ok(action, json!({}));
    }
    f.ok("TrustFiles", json!({"scope":"all"}));
    f.ok(
        "UpdateSettings",
        json!({"key":"monitor.status_interval_ms","value":1000}),
    );
    f.ok("CreateProfile", json!({"id":"work","name":"全中文显示名"}));
    let list = f.ok("ListProfiles", json!({})).data.unwrap();
    assert_eq!(list[1]["name"], "全中文显示名");
    fs::create_dir_all(f.root().join("data/firefox-profiles/register")).unwrap();
    f.ok(
        "RegisterProfile",
        json!({"id":"registered","name":"已登记中文","path":"data/firefox-profiles/register"}),
    );
    f.ok("SelectProfile", json!({"id":"registered"}));
    f.ok(
        "RenameProfile",
        json!({"id":"registered","new_name":"renamed"}),
    );
    fs::create_dir_all(f.root().join("data/firefox-profiles/redirect")).unwrap();
    f.ok(
        "RelocateProfile",
        json!({"id":"renamed","path":"data/firefox-profiles/redirect"}),
    );
    f.ok(
        "DeleteProfile",
        json!({"id":"renamed","delete_files":false}),
    );
    f.ok(
        "SetRoute",
        json!({"first_hop":"xhttp-reality-vless","second_hop":"ss2022"}),
    );
    f.ok("StartProxy", json!({}));
    assert_eq!(f.status()["active_route_label"], "家庭中文路线");
    f.ok("StartApp", json!({}));
    f.wait_status("langpack_ready", json!(true));
    assert_eq!(f.status()["hook_loaded"], true);
    f.ok("RestartLangpack", json!({}));
    f.ok("StopApp", json!({}));
    f.ok("StartFirefox", json!({}));
    f.ok("StopFirefox", json!({}));
    f.ok("StopProxy", json!({}));
    f.clean();
    assert_eq!(
        *f.seen.borrow(),
        ACTIONS
            .into_iter()
            .take(24)
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
    );
    let response = f.ok("Status", json!({}));
    let text = serde_json::to_string(&response).unwrap();
    let decoded: ControlResponse = serde_json::from_str(&text).unwrap();
    assert!(decoded.ok);
    assert!(text.contains("家庭中文路线"));
    assert!(!text.contains("????"));
}
#[test]
fn missing_profile_is_nonblocking_and_only_firefox_start_is_rejected() {
    let f = Fixture::new();
    fs::remove_dir_all(f.root().join("data/firefox-profiles/default")).unwrap();
    let s = f.status();
    assert_eq!(s["settings_valid"], true);
    assert_eq!(s["firefox_selected_profile_valid"], false);
    assert_eq!(
        s["firefox_profile_issues"][0]["code"],
        "PROFILE_DIR_MISSING"
    );
    let list = f.ok("ListProfiles", json!({})).data.unwrap();
    assert_eq!(list[0]["exists"], false);
    assert_eq!(list[0]["owner_valid"], false);
    f.ok("ValidateSettings", json!({}));
    f.ok(
        "UpdateSettings",
        json!({"key":"monitor.status_interval_ms","value":2345}),
    );
    f.error("StartFirefox", json!({}), "PROFILE_DIR_MISSING");
    assert_eq!(f.status()["proxy_running"], false);
    f.ok("StartProxy", json!({}));
    f.ok("StartApp", json!({}));
    f.ok("RestartLangpack", json!({}));
    f.ok("StopApp", json!({}));
    f.ok(
        "SetRoute",
        json!({"first_hop":"xhttp-reality-vless","second_hop":"none"}),
    );
    f.clean();
}
#[test]
fn directory_health_distinguishes_missing_owner_and_wrong_owner() {
    let f = Fixture::new();
    fs::remove_file(
        f.root()
            .join("data/firefox-profiles/default/.ag-profile-owner.json"),
    )
    .unwrap();
    assert_eq!(
        f.status()["firefox_profile_issues"][0]["code"],
        "PROFILE_OWNER_MISSING"
    );
    f.json(
        "data/firefox-profiles/default/.ag-profile-owner.json",
        json!({"project_root":"not-this-project"}),
    );
    let status = f.status();
    assert_eq!(status["settings_valid"], true);
    assert_eq!(
        status["firefox_profile_issues"][0]["code"],
        "PROFILE_NOT_OWNED"
    );
}
#[test]
fn default_can_be_renamed_deleted_and_recreated_without_snapshot_changes() {
    let f = Fixture::new();
    let snapshot = serde_json::to_vec(&ag_settings::load(f.root()).unwrap()).unwrap();
    fs::write(f.root().join(".local/runtime-settings.json"), &snapshot).unwrap();
    fs::write(
        f.root()
            .join("data/firefox-profiles/default/cookies.sqlite"),
        b"synthetic-cookie",
    )
    .unwrap();
    f.ok(
        "RenameProfile",
        json!({"id":"default","new_name":"primary"}),
    );
    assert!(!f.root().join("data/firefox-profiles/default").exists());
    assert_eq!(
        f.bytes("data/firefox-profiles/primary/cookies.sqlite"),
        b"synthetic-cookie"
    );
    assert_eq!(f.settings().firefox.selected_profile, "primary");
    assert_eq!(
        f.read("data/firefox-profiles/primary/.ag-profile-owner.json")["profile_id"],
        "primary"
    );
    assert_eq!(
        f.read(".local/firefox-profiles.json")[0]["profile_id"],
        "primary"
    );
    assert_eq!(f.bytes(".local/runtime-settings.json"), snapshot);
    let text = String::from_utf8(f.bytes("config.toml")).unwrap();
    assert!(text.contains("# 保留根注释"));
    assert!(text.contains("# 保留界面设置"));
    f.ok("DeleteProfile", json!({"id":"primary","delete_files":true}));
    assert!(!f.root().join("data/firefox-profiles/primary").exists());
    assert!(f.settings().firefox.profiles.is_empty());
    assert!(f.settings().firefox.selected_profile.is_empty());
    f.ok("CreateProfile", json!({"id":"default","name":"重新创建"}));
    assert_eq!(f.settings().firefox.selected_profile, "default");
    assert_eq!(f.status()["firefox_selected_profile_valid"], true);
    assert_eq!(f.bytes(".local/runtime-settings.json"), snapshot);
}
#[test]
fn delete_record_only_falls_back_to_first_healthy_then_empty() {
    let f = Fixture::new();
    f.ok("CreateProfile", json!({"id":"healthy"}));
    let mut settings = f.settings();
    settings.firefox.profiles.insert(
        0,
        Profile {
            id: "missing".into(),
            name: "缺失目录".into(),
            path: "data/firefox-profiles/missing".into(),
        },
    );
    f.save(&settings);
    f.ok(
        "DeleteProfile",
        json!({"id":"default","delete_files":false}),
    );
    assert!(f.root().join("data/firefox-profiles/default").is_dir());
    assert_eq!(f.settings().firefox.selected_profile, "healthy");
    f.ok("DeleteProfile", json!({"id":"healthy","delete_files":true}));
    assert_eq!(f.settings().firefox.selected_profile, "missing");
    f.ok("DeleteProfile", json!({"id":"missing","delete_files":true}));
    assert!(f.settings().firefox.selected_profile.is_empty());
    assert_eq!(f.status()["settings_valid"], true);
}
#[test]
fn request_payloads_reject_extra_fields_wrong_types_and_unsafe_ids() {
    let f = Fixture::new();
    let before = f.bytes("config.toml");
    for (action, payload) in [
        (
            "RenameProfile",
            json!({"id":"default","new_name":"new","path":"data/firefox-profiles/new"}),
        ),
        (
            "DeleteProfile",
            json!({"id":"default","delete_files":"true"}),
        ),
        ("DeleteProfile", json!({"id":"default"})),
        (
            "RelocateProfile",
            json!({"id":"default","path":"data/firefox-profiles/new","other":0}),
        ),
        (
            "UpdateSettings",
            json!({"key":"proxy.app_port","value":7000,"arbitrary":true}),
        ),
        ("Status", json!({"unexpected":true})),
    ] {
        f.error(action, payload, "INPUT_JSON");
    }
    for name in ["CON", "com9", "LPT1", "../escape", "has space", "中文"] {
        f.error(
            "RenameProfile",
            json!({"id":"default","new_name":name}),
            "PROFILE_ID",
        );
    }
    f.error(
        "RenameProfile",
        json!({"id":"default","new_name":"DEFAULT"}),
        "PROFILE_UNCHANGED",
    );
    f.error("Unknown", json!({}), "ACTION_UNKNOWN");
    assert_eq!(f.bytes("config.toml"), before);
}
#[test]
fn control_lock_is_shared_and_readonly_actions_do_not_wait_for_it() {
    let f = Fixture::new();
    let before = f.bytes("config.toml");
    let lock = ag_settings::control_lock(f.root(), 100).unwrap();
    f.error(
        "UpdateSettings",
        json!({"key":"monitor.status_interval_ms","value":2000}),
        "CONTROL_BUSY",
    );
    f.ok("Status", json!({}));
    f.ok("ListProfiles", json!({}));
    assert_eq!(f.bytes("config.toml"), before);
    drop(lock);
    f.ok(
        "UpdateSettings",
        json!({"key":"monitor.status_interval_ms","value":2000}),
    );
}
#[test]
fn rename_and_delete_rollback_on_real_history_file_lock() {
    let f = Fixture::new();
    let config = f.bytes("config.toml");
    let marker = f.bytes("data/firefox-profiles/default/.ag-profile-owner.json");
    let history = f.bytes(".local/firefox-profiles.json");
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(f.root().join(".local/firefox-profiles.json"))
        .unwrap();
    f.error(
        "RenameProfile",
        json!({"id":"default","new_name":"renamed"}),
        "PROFILE_RENAME_FAILED",
    );
    assert_eq!(f.bytes("config.toml"), config);
    assert_eq!(f.bytes(".local/firefox-profiles.json"), history);
    assert_eq!(
        f.bytes("data/firefox-profiles/default/.ag-profile-owner.json"),
        marker
    );
    assert!(!f.root().join("data/firefox-profiles/renamed").exists());
    f.error(
        "DeleteProfile",
        json!({"id":"default","delete_files":true}),
        "PROFILE_UPDATE_FAILED",
    );
    assert!(f.root().join("data/firefox-profiles/default").is_dir());
    assert_eq!(f.bytes("config.toml"), config);
    drop(file);
}
#[test]
fn relocate_keeps_source_and_rejects_unowned_nonempty_and_junction() {
    let f = Fixture::new();
    fs::create_dir_all(f.root().join("data/firefox-profiles/empty")).unwrap();
    fs::write(
        f.root().join("data/firefox-profiles/default/source-cookie"),
        b"keep",
    )
    .unwrap();
    f.ok(
        "RelocateProfile",
        json!({"id":"default","path":"data/firefox-profiles/empty"}),
    );
    assert_eq!(
        f.settings().firefox.profiles[0].path.replace('\\', "/"),
        "data/firefox-profiles/empty"
    );
    assert_eq!(
        f.bytes("data/firefox-profiles/default/source-cookie"),
        b"keep"
    );
    assert_eq!(
        f.read("data/firefox-profiles/empty/.ag-profile-owner.json")["profile_id"],
        "default"
    );
    fs::create_dir_all(f.root().join("data/firefox-profiles/foreign")).unwrap();
    fs::write(
        f.root()
            .join("data/firefox-profiles/foreign/cookies.sqlite"),
        "ordinary profile",
    )
    .unwrap();
    f.error(
        "RelocateProfile",
        json!({"id":"default","path":"data/firefox-profiles/foreign"}),
        "PROFILE_OWNER_MISSING",
    );
    let target = tempfile::tempdir().unwrap();
    let link = f.root().join("data/firefox-profiles/junction");
    let output = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&link)
        .arg(target.path())
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(output.status.success(), "junction setup");
    f.error(
        "RelocateProfile",
        json!({"id":"default","path":"data/firefox-profiles/junction"}),
        "PROFILE_NOT_OWNED",
    );
    fs::remove_dir(&link).unwrap();
}
#[test]
fn pending_paths_and_bad_toml_preserve_snapshot_and_safe_stop() {
    let f = Fixture::new();
    f.ok("StartProxy", json!({}));
    let snapshot = f.bytes(".local/runtime-settings.json");
    let port = f.settings().proxy.app_port;
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let new_port = listener.local_addr().unwrap().port();
    drop(listener);
    let response = f.ok(
        "UpdateSettings",
        json!({"key":"proxy.app_port","value":new_port}),
    );
    assert_eq!(response.data.unwrap()["pending_restart"], true);
    let status = f.status();
    assert_eq!(status["proxy_ports"]["app_port"], port);
    assert_eq!(status["settings_pending_restart"], true);
    f.ok(
        "RenameProfile",
        json!({"id":"default","new_name":"updated"}),
    );
    assert_eq!(f.bytes(".local/runtime-settings.json"), snapshot);
    fs::write(f.root().join("config.toml"), b"[broken").unwrap();
    let broken = f.bytes("config.toml");
    assert_eq!(f.status()["settings_valid"], false);
    f.ok("StopProxy", json!({}));
    assert_eq!(f.bytes("config.toml"), broken);
    assert_eq!(f.status()["proxy_running"], false);
}
#[test]
fn listener_conflicts_and_identity_mismatches_are_never_taken_over() {
    let f = Fixture::new();
    let guard = TcpListener::bind(("127.0.0.1", f.settings().proxy.firefox_port)).unwrap();
    f.error("StartProxy", json!({}), "PORT_OCCUPIED");
    drop(guard);
    f.ok("StartProxy", json!({}));
    let identity = f.read("data/state/mihomo.identity.json");
    let mut wrong = identity.clone();
    let ticks = wrong["creation_ticks"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap()
        + 1;
    wrong["creation_ticks"] = json!(ticks.to_string());
    f.json("data/state/mihomo.identity.json", wrong);
    assert_eq!(f.status()["unrecorded_proxy"], true);
    f.error("StopProxy", json!({}), "CORE_UNMANAGED");
    f.json("data/state/mihomo.identity.json", identity);
    f.clean();
}
#[test]
fn route_failure_restores_only_original_verified_runtime() {
    let f = Fixture::new();
    f.ok("StartProxy", json!({}));
    let selection = f.bytes(".local/route-selection.json");
    fs::write(f.root().join("fixture-fail-second"), b"test").unwrap();
    let response = f.call(
        "SetRoute",
        json!({"first_hop":"xhttp-reality-vless","second_hop":"none"}),
    );
    assert!(!response.ok);
    assert_eq!(response.error.unwrap().code, "CORE_START");
    assert!(
        response.status.unwrap()["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["code"] == "ROUTE_ROLLED_BACK")
    );
    assert_eq!(f.bytes(".local/route-selection.json"), selection);
    let status = f.status();
    assert_eq!(status["proxy_running"], true);
    assert_eq!(status["active_route_label"], "家庭中文路线");
    f.clean();
}
#[test]
fn firefox_graceful_close_timeout_keeps_process_core_and_profile_guards() {
    let f = Fixture::new();
    f.ok("StartFirefox", json!({}));
    fs::write(f.root().join("fixture-ignore-close"), b"test").unwrap();
    let before = f.bytes("config.toml");
    f.error(
        "RenameProfile",
        json!({"id":"default","new_name":"new"}),
        "PROFILE_IN_USE",
    );
    f.error(
        "DeleteProfile",
        json!({"id":"default","delete_files":false}),
        "PROFILE_IN_USE",
    );
    f.error(
        "RelocateProfile",
        json!({"id":"default","path":"data/firefox-profiles/other"}),
        "PROFILE_IN_USE",
    );
    f.error("StopFirefox", json!({}), "FIREFOX_CLOSE_PENDING");
    let s = f.status();
    assert_eq!(s["proxy_running"], true);
    assert_eq!(s["firefox_running"], true);
    assert_eq!(f.bytes("config.toml"), before);
    f.error("StopProxy", json!({}), "FIREFOX_RUNNING");
    fs::remove_file(f.root().join("fixture-ignore-close")).unwrap();
    f.clean();
}
#[test]
fn legacy_dotnet_tick_string_identity_is_accepted_without_schema_version() {
    let f = Fixture::new();
    f.ok("StartProxy", json!({}));
    let mut identity = f.read("data/state/mihomo.identity.json");
    let pid = identity["pid"].as_u64().unwrap();
    let native = identity["creation_ticks"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    // Interoperability oracle only: production control never launches PowerShell.
    let command = format!(
        "$p=Get-CimInstance Win32_Process -Filter 'ProcessId={pid}'; if(-not $p){{exit 2}}; [Console]::Write($p.CreationDate.ToUniversalTime().Ticks)"
    );
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &command])
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(output.status.success(), "CIM fixture query failed");
    let ticks = String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse::<u64>()
        .unwrap();
    assert!(
        native >= ticks && native - ticks < 10,
        "native={native}, CIM={ticks}"
    );
    identity.as_object_mut().unwrap().remove("schema_version");
    identity
        .as_object_mut()
        .unwrap()
        .remove("creation_ticks_precision");
    identity["creation_ticks"] = json!(ticks.to_string());
    f.json("data/state/mihomo.identity.json", identity);
    assert_eq!(
        f.status()["proxy_running"],
        true,
        "legacy CIM identity must remain stoppable"
    );
    f.clean();
}
#[test]
fn broken_settings_keep_full_graceful_shutdown_available() {
    let f = Fixture::new();
    f.ok("StartApp", json!({}));
    f.ok("StartFirefox", json!({}));
    let snapshot = f.bytes(".local/runtime-settings.json");
    fs::write(f.root().join("config.toml"), "[损坏配置").unwrap();
    let broken = f.bytes("config.toml");
    assert_eq!(f.status()["settings_valid"], false);
    f.clean();
    assert_eq!(f.bytes("config.toml"), broken);
    assert_eq!(f.bytes(".local/runtime-settings.json"), snapshot);
}
#[test]
fn structural_anti_leak_guards_remain_active_when_hash_checks_are_off() {
    let f = Fixture::new();
    let mut settings = f.settings();
    settings.integrity.routes = ag_settings::IntegrityMode::Off;
    settings.integrity.components = ag_settings::IntegrityMode::Off;
    f.save(&settings);
    let mut policy = f.read("runtime/firefox/distribution/policies.json");
    policy["policies"]["Preferences"]["media.peerconnection.enabled"]["Value"] = json!(true);
    f.json("runtime/firefox/distribution/policies.json", policy);
    f.error("StartFirefox", json!({}), "FIREFOX_POLICY");
    assert_eq!(f.status()["proxy_running"], false);
    let mut config = f.read("runtime/app/config.json");
    config["proxy_rules"]["udp_fallback"] = json!("direct");
    f.json("runtime/app/config.json", config);
    f.error("StartApp", json!({}), "APP_CONFIG_UNSAFE");
    assert_eq!(f.status()["proxy_running"], false);
}

#[test]
fn r03_multi_window_firefox_and_app_close_without_stale_handle_errors() {
    let f = Fixture::new();
    fs::write(f.root().join("fixture-multi-window"), b"64 hidden windows").unwrap();
    for _ in 0..3 {
        f.ok("StartFirefox", json!({}));
        f.wait_file("fixture-firefox-window-count");
        assert_eq!(f.bytes("fixture-firefox-window-count"), b"64");
        f.ok("StopFirefox", json!({}));
        assert_eq!(f.bytes("fixture-firefox-closed-windows"), b"64");
        fs::remove_file(f.root().join("fixture-firefox-window-count")).unwrap();
    }
    f.ok("StartApp", json!({}));
    f.wait_file("fixture-app-window-count");
    assert_eq!(f.bytes("fixture-app-window-count"), b"64");
    f.ok("StopApp", json!({}));
    assert_eq!(f.bytes("fixture-app-closed-windows"), b"64");
    f.clean();
}

#[test]
fn r03_trust_allows_pending_settings_but_start_requires_restart() {
    let f = Fixture::new();
    f.ok("StartProxy", json!({}));
    let snapshot = f.bytes(".local/runtime-settings.json");
    let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    f.ok(
        "UpdateSettings",
        json!({"key":"proxy.app_port","value":socket.local_addr().unwrap().port()}),
    );
    f.ok("TrustFiles", json!({"scope":"all"}));
    assert!(f.root().join(".local/file-trust.json").is_file());
    f.error("StartApp", json!({}), "SETTINGS_RESTART_REQUIRED");
    f.error("StartFirefox", json!({}), "SETTINGS_RESTART_REQUIRED");
    assert_eq!(f.bytes(".local/runtime-settings.json"), snapshot);
    f.clean();
}

#[test]
fn r03_relocate_absolute_mixed_case_root_keeps_relative_forward_slashes() {
    let f = Fixture::new();
    fs::create_dir_all(f.root().join("data/firefox-profiles/moved")).unwrap();
    let target = format!(
        "{}/data/firefox-profiles/moved",
        f.root().to_string_lossy().to_uppercase().replace('\\', "/")
    );
    f.ok("RelocateProfile", json!({"id":"default","path":target}));
    assert_eq!(
        f.settings().firefox.profiles[0].path,
        "data/firefox-profiles/moved"
    );
    assert!(f.root().join("data/firefox-profiles/default").is_dir());
    f.ok(
        "RenameProfile",
        json!({"id":"default","new_name":"renamed"}),
    );
    assert_eq!(
        f.settings().firefox.profiles[0].path,
        "data/firefox-profiles/renamed"
    );
}

#[test]
fn r03_create_profile_uses_forward_slashes_and_removes_only_new_dirs_on_failure() {
    let f = Fixture::new();
    f.ok("CreateProfile", json!({"id":"success"}));
    assert_eq!(
        f.settings().firefox.profiles[1].path,
        "data/firefox-profiles/success"
    );
    let absolute = format!(
        "{}/data/firefox-profiles/absolute",
        f.root().to_string_lossy().to_uppercase().replace('\\', "/")
    );
    f.ok("CreateProfile", json!({"id":"absolute","path":absolute}));
    assert_eq!(
        f.settings().firefox.profiles[2].path,
        "data/firefox-profiles/absolute"
    );
    let mut absolute_settings = f.settings();
    absolute_settings.firefox.new_profiles_dir = f
        .root()
        .join("data/firefox-profiles")
        .to_string_lossy()
        .into_owned();
    f.save(&absolute_settings);
    f.ok("CreateProfile", json!({"id":"from-root"}));
    assert_eq!(
        f.settings().firefox.profiles[3].path,
        "data/firefox-profiles/from-root"
    );
    let mut settings = f.settings();
    settings.firefox.new_profiles_dir = "data/firefox-profiles/new/nested".into();
    f.save(&settings);
    let config = f.bytes("config.toml");
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(f.root().join(".local/firefox-profiles.json"))
        .unwrap();
    f.error(
        "CreateProfile",
        json!({"id":"failed"}),
        "PROFILE_UPDATE_FAILED",
    );
    assert_eq!(f.bytes("config.toml"), config);
    assert!(!f.root().join("data/firefox-profiles/new").exists());
    assert!(f.root().join("data/firefox-profiles/default").is_dir());
    assert!(f.root().join("data/firefox-profiles/success").is_dir());
    drop(lock);
}

#[test]
fn r03_stop_all_attempts_firefox_even_when_app_close_is_pending() {
    let f = Fixture::new();
    f.ok("StartApp", json!({}));
    f.ok("StartFirefox", json!({}));
    fs::write(f.root().join("fixture-ignore-app-close"), b"test").unwrap();
    let response = f.call("StopAll", json!({}));
    assert!(!response.ok);
    assert_eq!(response.error.unwrap().code, "APP_CLOSE_PENDING");
    let status = response.status.unwrap();
    assert_eq!(status["firefox_running"], false);
    assert_eq!(status["app_running"], true);
    assert_eq!(status["proxy_running"], true);
    assert!(status["warnings"].as_array().unwrap().iter().any(|row| row["code"] == "STOP_COMPONENT_FAILED" && row["error_code"] == "APP_RUNNING"));
    fs::remove_file(f.root().join("fixture-ignore-app-close")).unwrap();
    f.clean();
}

#[test]
fn r03_identity_write_failure_cleans_new_children_and_preserves_primary_error() {
    for (action, stem) in [
        ("StartProxy", "mihomo"),
        ("StartApp", "antigravity"),
        ("StartApp", "langpack"),
    ] {
        let f = Fixture::new();
        if action == "StartApp" {
            f.ok("StartProxy", json!({}));
        }
        let path = f.root().join(format!("data/state/{stem}.pid"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"0").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&path)
            .unwrap();
        let response = f.call(action, json!({}));
        assert!(!response.ok, "{action}");
        let error = response.error.unwrap();
        assert_eq!(error.code, "FILE_WRITE", "{action}");
        assert!(
            error.message.contains("原子替换失败"),
            "primary error changed: {error:?}"
        );
        let identity = f.read(&format!("data/state/{stem}.identity.json"));
        f.assert_exited(identity["pid"].as_u64().unwrap() as u32);
        assert!(
            response.status.unwrap()["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["code"] == "IDENTITY_ROLLBACK_FAILED"
                    || row["code"] == "CORE_ROLLBACK_FAILED")
        );
        drop(lock);
        f.clean();
    }
}

#[test]
fn r04_pending_restart_includes_routes_and_all_langpack_fields() {
    let f = Fixture::new();
    f.ok("StartProxy", json!({}));
    let original = f.settings();
    let config = f.bytes("config.toml");
    let snapshot = f.bytes(".local/runtime-settings.json");
    let settings = serde_json::to_value(&original).unwrap();
    let mut cases = Vec::new();
    let mut routes = settings["routes"].clone();
    routes[0]["label"] = json!("changed route");
    cases.push(("routes".to_string(), routes));
    for (key, value) in settings["langpack"].as_object().unwrap() {
        let changed = match value {
            serde_json::Value::Bool(value) => json!(!value),
            serde_json::Value::Number(value) => json!(value.as_u64().unwrap() + 1),
            serde_json::Value::String(value) => json!(format!("{value}-changed")),
            _ => panic!("unexpected langpack field type: {key}"),
        };
        cases.push((format!("langpack.{key}"), changed));
    }
    for (key, value) in cases {
        fs::write(f.root().join("config.toml"), &config).unwrap();
        assert_eq!(f.status()["settings_pending_restart"], false);
        let response = f.ok("UpdateSettings", json!({"key":key,"value":value}));
        assert_eq!(response.data.unwrap()["pending_restart"], true, "{key}");
        assert_eq!(
            response.status.unwrap()["settings_pending_restart"],
            true,
            "{key}"
        );
        assert_eq!(f.bytes(".local/runtime-settings.json"), snapshot);
    }
    fs::write(f.root().join("config.toml"), &config).unwrap();
    assert_eq!(f.status()["settings_pending_restart"], false);
    f.clean();
}

#[test]
fn v060_proxy_actions_preserve_comments_preview_and_live_names() {
    let f = Fixture::new();
    let original = fs::read_to_string(f.root().join("config.toml")).unwrap();
    fs::write(
        f.root().join("config.toml"),
        original
            .replace("[gui]", "[gui]\ncustom = 'unchanged'")
            .replace(
                "name = \"家庭中文路线\"",
                "name = \"家庭中文路线\" # 显示名旁注",
            ),
    )
    .unwrap();
    let source = f.bytes("proxy/config.yaml");
    let unregistered = f.root().join("data/proxy/unregistered.yaml");
    fs::create_dir_all(unregistered.parent().unwrap()).unwrap();
    fs::write(&unregistered, &source).unwrap();
    let list = f.ok("ListProxyProfiles", json!({})).data.unwrap();
    assert_eq!(list["profiles"].as_array().unwrap().len(), 2);
    assert!(
        list["unregistered_files"]
            .as_array()
            .unwrap()
            .contains(&json!("data/proxy/unregistered.yaml"))
    );
    f.ok(
        "RegisterProxyProfile",
        json!({"id":"extra","name":"扩展","config":"data/proxy/unregistered.yaml"}),
    );
    f.error(
        "RegisterProxyProfile",
        json!({"id":"EXTRA","name":"重复","config":"data/proxy/unregistered.yaml"}),
        "PROXY_PROFILE_DUPLICATE",
    );
    let preview = f
        .ok("InspectProxyProfile", json!({"id":"extra"}))
        .data
        .unwrap();
    assert_eq!(preview["bytes"], source.len());
    assert_eq!(preview["sha256"], ag_settings::hash_bytes(&source));
    f.ok("StartProxy", json!({}));
    let pid = f.status()["proxy_pid"].clone();
    assert!(pid.is_u64());
    f.ok("RenameProxyProfile", json!({"id":"home","name":"家庭新名"}));
    assert_eq!(f.status()["settings_pending_restart"], false);
    assert_eq!(f.status()["proxy_pid"], pid);
    let saved = fs::read_to_string(f.root().join("config.toml")).unwrap();
    assert!(saved.contains("# 显示名旁注"));
    assert!(saved.contains("custom = 'unchanged'"));
    f.error(
        "DeleteProxyProfile",
        json!({"id":"home","delete_file":true}),
        "PROXY_PROFILE_IN_USE",
    );
    f.ok(
        "DeleteProxyProfile",
        json!({"id":"extra","delete_file":true}),
    );
    assert!(!f.root().join("data/proxy/unregistered.yaml").exists());
    assert_eq!(f.bytes("proxy/config.yaml"), source);
    f.clean();
}

#[test]
fn v060_proxy_selector_switches_and_restores_failed_live_switch() {
    let f = Fixture::new();
    f.ok("StartProxy", json!({}));
    f.ok("SelectProxyProfile", json!({"id":"direct-demo"}));
    assert_eq!(f.status()["active_proxy_profile_id"], "direct-demo");
    assert_eq!(f.status()["saved_proxy_profile_id"], "direct-demo");
    f.ok("SelectProxyProfile", json!({"id":"home"}));
    let before = f.bytes("config.toml");
    let snapshot = f.bytes(".local/runtime-settings.json");
    fs::write(f.root().join("fixture-fail-second"), "test").unwrap();
    let failed = f.call("SelectProxyProfile", json!({"id":"direct-demo"}));
    assert!(!failed.ok);
    assert_eq!(failed.error.as_ref().unwrap().code, "CORE_START");
    let warnings = &failed.status.as_ref().unwrap()["warnings"];
    assert!(
        warnings
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "ROUTE_ROLLED_BACK"),
        "rollback warnings: {warnings}"
    );
    assert_eq!(f.bytes("config.toml"), before);
    assert_eq!(f.bytes(".local/runtime-settings.json"), snapshot);
    f.wait_status("active_proxy_profile_id", json!("home"));
    f.ok("StartFirefox", json!({}));
    f.error(
        "SelectProxyProfile",
        json!({"id":"direct-demo"}),
        "APPLICATIONS_RUNNING",
    );
    f.clean();
}

#[test]
fn v060_proxy_missing_sources_are_health_only_and_selected_delete_falls_back() {
    let f = Fixture::new();
    fs::remove_file(f.root().join("proxy/config.yaml")).unwrap();
    assert_eq!(f.status()["settings_valid"], true);
    assert_eq!(f.status()["proxy_profile_valid"], false);
    f.ok(
        "DeleteProxyProfile",
        json!({"id":"home","delete_file":false}),
    );
    assert_eq!(f.settings().proxy.selected_profile, "direct-demo");
    f.ok(
        "DeleteProxyProfile",
        json!({"id":"direct-demo","delete_file":false}),
    );
    assert!(f.settings().proxy.profiles.is_empty());
    assert!(f.settings().proxy.selected_profile.is_empty());
    assert_eq!(f.status()["settings_valid"], true);
    assert!(f.root().join("proxy/demo-direct.yaml").exists());
    f.clean();
}

#[test]
fn v060_delete_proxy_fails_closed_when_controller_is_unavailable() {
    let f = Fixture::new();
    f.ok("StartProxy", json!({}));
    let token = f.bytes("data/state/controller.secret");
    let config = f.bytes("config.toml");
    let source = f.bytes("proxy/config.yaml");
    fs::write(
        f.root().join("data/state/controller.secret"),
        "0".repeat(64),
    )
    .unwrap();
    f.error(
        "DeleteProxyProfile",
        json!({"id":"home","delete_file":true}),
        "PROXY_PROFILE_IN_USE",
    );
    f.error(
        "DeleteProxyProfile",
        json!({"id":"direct-demo","delete_file":false}),
        "ROUTE_UNKNOWN",
    );
    assert_eq!(f.bytes("config.toml"), config);
    assert_eq!(f.bytes("proxy/config.yaml"), source);
    fs::write(f.root().join("data/state/controller.secret"), token).unwrap();
    f.clean();
}

#[test]
fn r05_hotspot_sidecar_pid_is_excluded_from_unrecorded_proxy() {
    let f = Fixture::new();
    let exe = f.root().join("runtime/bin/mihomo.exe");
    let config = f.root().join("data/state/hotspot/sidecar.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, b"{}").unwrap();
    let mut sidecar = Command::new(&exe)
        .arg("--identity-hold")
        .arg("-f")
        .arg(&config)
        .creation_flags(0x08000000)
        .spawn()
        .unwrap();
    let pid = sidecar.id();
    let process_path = format!("fixture-process-{pid}.json");
    f.wait_file(&process_path);
    let process = f.read(&process_path);
    let creation_ticks = process["creation_ticks"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let mut options = f.settings().hotspot;
    options.mode = "normal".into();
    let config_bytes = fs::read(&config).unwrap();
    f.json(
        ".local/state/hotspot-core.identity.json",
        json!({
            "pid":pid,
            "exe":exe,
            "creation_ticks":creation_ticks,
            "config_path":config,
            "config_sha256":ag_settings::hash_bytes(&config_bytes),
            "source_guid":"",
            "mode":"normal",
            "root":ag_settings::absolute(f.root(), ".").unwrap(),
            "options":options,
            "environment":null
        }),
    );

    let status = f.status();
    assert_eq!(status["hotspot_core_pid"], pid);
    assert_eq!(status["hotspot_session_active"], true);
    assert_eq!(status["unrecorded_proxy"], false);

    fs::write(f.root().join("fixture.shutdown"), "stop fixture child").unwrap();
    sidecar.wait().unwrap();
    fs::remove_file(f.root().join(".local/state/hotspot-core.identity.json")).unwrap();
}

#[test]
fn r05_legacy_active_profile_fallback_and_online_rename_update_status() {
    let f = Fixture::new();
    f.ok("StartProxy", json!({}));
    let legacy_yaml = f.bytes("proxy/config.yaml");
    fs::write(f.root().join("proxy/legacy.yaml"), legacy_yaml).unwrap();
    let mut settings = f.settings();
    settings.proxy.profiles.push(ag_settings::ProxyProfile {
        id: "legacy".into(),
        name: "旧版兼容名称".into(),
        config: "proxy/legacy.yaml".into(),
        target_group: "PROXY".into(),
    });
    f.save(&settings);

    let mut identity = f.read("data/state/mihomo.identity.json");
    let old_route = identity["route"].clone();
    identity.as_object_mut().unwrap().remove("route");
    identity["route_id"] = json!("legacy");
    identity["label"] = json!("过期身份标签");
    f.json("data/state/mihomo.identity.json", identity.clone());
    assert_eq!(f.status()["active_proxy_profile_id"], "legacy");
    assert_eq!(f.status()["active_proxy_profile_name"], "旧版兼容名称");

    f.ok(
        "RenameProxyProfile",
        json!({"id":"legacy","name":"在线新名称"}),
    );
    assert_eq!(f.status()["active_proxy_profile_name"], "在线新名称");

    let mut old_route = old_route;
    old_route["id"] = json!("retired");
    old_route["label"] = json!("v0.5.0 仅标签身份");
    old_route.as_object_mut().unwrap().remove("name");
    identity["route"] = old_route;
    f.json("data/state/mihomo.identity.json", identity);
    let status = f.status();
    assert_eq!(status["active_proxy_profile_id"], "retired");
    assert_eq!(status["active_proxy_profile_name"], "v0.5.0 仅标签身份");
    f.clean();
}

#[test]
fn r05_proxy_profile_dot_path_is_not_reported_as_unregistered() {
    let f = Fixture::new();
    let mut settings = f.settings();
    settings.proxy.profiles[0].config = "./proxy/config.yaml".into();
    f.save(&settings);
    let list = f.ok("ListProxyProfiles", json!({})).data.unwrap();
    assert_eq!(list["unregistered_files"], json!([]));
}

#[test]
fn r05_failed_new_core_is_reaped_even_with_unrecorded_firefox() {
    let f = Fixture::new();
    fs::write(
        f.root().join("fixture-no-listeners"),
        "hold startup unready",
    )
    .unwrap();
    let mut settings = f.settings();
    settings.lifecycle.start_timeout_ms = 1000;
    settings.lifecycle.retry_interval_ms = 50;
    f.save(&settings);
    let profile = f.root().join("data/firefox-profiles/default");
    let mut browser = Command::new(f.root().join("runtime/firefox/firefox.exe"))
        .arg("--identity-hold")
        .arg("-profile")
        .arg(&profile)
        .creation_flags(0x08000000)
        .spawn()
        .unwrap();
    let browser_pid = browser.id();
    f.wait_file(&format!("fixture-process-{browser_pid}.json"));

    let failed = f.call("StartProxy", json!({}));
    assert!(!failed.ok);
    assert_eq!(failed.error.as_ref().unwrap().code, "CORE_START_TIMEOUT");
    let status = f.status();
    assert_eq!(status["proxy_running"], false);
    assert_eq!(status["unrecorded_firefox"], true);
    let core_pid = f.read("fixture-unready-core.json")["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .expect("failed core fixture process record");
    f.assert_exited(core_pid);

    fs::write(f.root().join("fixture.shutdown"), "stop fixture child").unwrap();
    browser.wait().unwrap();
    f.clean();
}
#[test]
fn native_hotspot_status_and_get_hotspot_repeat_on_worker_thread_with_virtual_guid() {
    let fixture = Fixture::new();
    let exe = fixture.root().join("runtime/bin/mihomo.exe");
    let config = fixture.root().join("data/state/hotspot/sidecar.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, b"synthetic hotspot sidecar config").unwrap();
    let config_bytes = fs::read(&config).unwrap();
    let mut options = fixture.settings().hotspot;
    options.mode = "normal".into();
    options.passphrase.clear();
    fixture.json(
        ".local/state/hotspot-core.identity.json",
        json!({
            "pid":4_000_000_001u32,
            "exe":exe,
            "creation_ticks":7u64,
            "config_path":config,
            "config_sha256":ag_settings::hash_bytes(&config_bytes),
            "source_guid":"00000000-0000-0000-0000-000000000001",
            "mode":"normal",
            "root":ag_settings::absolute(fixture.root(), ".").unwrap(),
            "options":options,
            "environment":null
        }),
    );
    let root = fixture.root().to_path_buf();
    thread::spawn(move || {
        for _ in 0..3 {
            let hotspot = ag_settings::control::execute_action(&root, "GetHotspot", json!({}));
            assert!(hotspot.ok, "{:?}", hotspot.error);
            assert_eq!(hotspot.data.unwrap()["hotspot_session_active"], true);
            let status = ag_settings::control::execute_action(&root, "Status", json!({}));
            assert!(status.ok, "{:?}", status.error);
            assert_eq!(status.status.unwrap()["hotspot_session_active"], true);
        }
    })
    .join()
    .expect("worker-thread WinRT queries");
    fixture.clean();
}

#[test]
fn b01_modules_disabled_fail_closed_and_stop_all_succeeds() {
    let f = Fixture::new();
    let mut s = f.settings();
    s.modules.firefox = false;
    s.modules.hotspot = false;
    s.modules.usage = false;
    s.modules.langpack = false;
    f.save(&s);
    f.error("StartFirefox", json!({}), "MODULE_DISABLED");
    f.error("StopFirefox", json!({}), "MODULE_DISABLED");
    assert_eq!(f.status()["proxy_running"], false);
    f.error("StartHotspot", json!({}), "MODULE_DISABLED");
    f.error("StopHotspot", json!({}), "MODULE_DISABLED");
    f.error("ResetHotspot", json!({}), "MODULE_DISABLED");
    f.error(
        "SetHotspotMode",
        json!({"mode":"normal"}),
        "MODULE_DISABLED",
    );
    f.error("RestartLangpack", json!({}), "MODULE_DISABLED");
    f.error("GetUsageLedger", json!({}), "MODULE_DISABLED");
    f.ok("StopAll", json!({}));
}

#[test]
fn b01_firefox_auto_injects_embedded_policies_and_validates_socks5() {
    let f = Fixture::new();
    let policy_path = f.root().join("runtime/firefox/distribution/policies.json");
    fs::remove_dir_all(policy_path.parent().unwrap()).unwrap();
    assert!(!policy_path.exists());
    f.ok("StartFirefox", json!({}));
    assert!(policy_path.is_file());
    let policy: serde_json::Value =
        serde_json::from_slice(&fs::read(&policy_path).unwrap()).unwrap();
    let expected_socks = format!("127.0.0.1:{}", f.settings().proxy.firefox_port);
    assert_eq!(policy["policies"]["Proxy"]["Mode"], "manual");
    assert_eq!(policy["policies"]["Proxy"]["SOCKSVersion"], 5);
    assert_eq!(policy["policies"]["Proxy"]["SOCKSProxy"], expected_socks);
    assert_eq!(policy["policies"]["Proxy"]["UseProxyForDNS"], true);
    assert_eq!(
        policy["policies"]["Preferences"]["network.proxy.failover_direct"]["Value"],
        false
    );
    assert_eq!(
        policy["policies"]["Preferences"]["media.peerconnection.enabled"]["Value"],
        false
    );
    assert_eq!(
        policy["policies"]["Preferences"]["network.dns.disableIPv6"]["Value"],
        true
    );
    f.clean();
}

#[test]
fn b01_portable_app_creates_dirs_records_user_data_dir_and_verifies_identity() {
    let f = Fixture::new();
    let mut s = f.settings();
    s.portable.enabled = true;
    s.portable.home_dir = "data/antigravity-home".into();
    f.save(&s);
    f.ok("StartProxy", json!({}));
    f.ok("StartApp", json!({}));
    let home = f.root().join("data/antigravity-home");
    for rel in [
        "AppData/Roaming/Antigravity",
        "AppData/Local",
        ".gemini/antigravity",
        ".agy-desktop-host",
    ] {
        assert!(home.join(rel).is_dir(), "missing portable dir: {rel}");
    }
    let identity = f.read("data/state/antigravity.identity.json");
    assert_eq!(identity["portable"], true);
    let recorded_dir = identity["user_data_dir"].as_str().unwrap();
    assert!(
        recorded_dir
            .replace('/', "\\")
            .to_ascii_lowercase()
            .ends_with(r"data\antigravity-home\appdata\roaming\antigravity")
    );
    assert_eq!(f.status()["app_running"], true);
    assert_eq!(f.status()["unrecorded_app"], false);

    // Mutating recorded user_data_dir MUST invalidate Kind::App identity matching.
    let mut tampered = identity.clone();
    tampered["user_data_dir"] = json!(f.root().join("data/other-home"));
    f.json("data/state/antigravity.identity.json", tampered);
    assert_eq!(f.status()["unrecorded_app"], true);
    f.json("data/state/antigravity.identity.json", identity);
    assert_eq!(f.status()["unrecorded_app"], false);
    f.clean();
}
