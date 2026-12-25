#[path = "fixtures/旧路由.rs"]
mod legacy;
use ag_settings::*;
use serde_json::json;
use std::fs;
fn root() -> tempfile::TempDir {
    tempfile::tempdir().expect("test root")
}
fn fixture(root: &std::path::Path) {
    initialize(root).expect("initialize");
}
#[test]
fn defaults_and_invalid_toml() {
    let dir = root();
    let s = parse("").expect("defaults");
    s.validate(dir.path()).expect("valid defaults");
    assert!(parse("[proxy\n").is_err());
    assert!(parse("[proxy]\nfirefox_port = 'bad'\n").is_err());
    assert!(parse("[proxy]\nfirefox_por = 8000\n").is_err());
}
#[test]
fn validates_ranges_and_conflicts() {
    let dir = root();
    let mut s = Settings::default();
    s.proxy.app_port = s.proxy.firefox_port;
    assert!(s.validate(dir.path()).is_err());
    s = Settings::default();
    s.monitor.status_interval_ms = 0;
    assert!(s.validate(dir.path()).is_err());
    s = Settings::default();
    s.paths.firefox = "../outside/firefox.exe".into();
    assert!(s.validate(dir.path()).is_err());
}
#[test]
fn atomic_edits_preserve_comments_and_gui_sections() {
    let dir = root();
    fixture(dir.path());
    let p = dir.path().join("config.toml");
    let original = fs::read_to_string(&p).expect("read");
    fs::write(
        &p,
        format!("# keep this\n{original}\n[gui]\ntheme = 'dark' # keep too\n"),
    )
    .expect("write");
    let edited =
        editing_document(dir.path(), "monitor.status_interval_ms", &json!(2345)).expect("edit");
    assert!(edited.contains("# keep this"));
    assert!(edited.contains("# keep too"));
    assert!(edited.contains("theme = 'dark'"));
    assert_eq!(
        parse(&edited).expect("parse").monitor.status_interval_ms,
        2345
    );
    atomic_write(&p, edited.as_bytes()).expect("replace");
    assert_eq!(
        load(dir.path())
            .expect("load")
            .settings
            .monitor
            .status_interval_ms,
        2345
    );
}
#[test]
fn invalid_edit_does_not_write() {
    let dir = root();
    fixture(dir.path());
    let path = dir.path().join("config.toml");
    let before = fs::read(&path).expect("read");
    assert!(editing_document(dir.path(), "proxy.app_port", &json!(7990)).is_err());
    assert_eq!(fs::read(path).expect("read"), before);
}
#[test]
fn control_writers_are_serialized() {
    let dir = root();
    let lock = control_lock(dir.path(), 100).expect("lock");
    assert!(control_lock(dir.path(), 100).is_err());
    drop(lock);
    assert!(control_lock(dir.path(), 100).is_ok());
}
#[test]
fn profile_health_is_separate_from_structural_validation_and_no_aliases() {
    let dir = root();
    let mut s = Settings::default();
    s.firefox.profiles.push(Profile {
        id: "new".into(),
        name: "new".into(),
        path: "data/firefox-profiles/new".into(),
    });
    s.validate(dir.path())
        .expect("missing directory is nonblocking");
    assert_eq!(
        profile_health(dir.path(), &s.firefox.profiles[1]).issue_code,
        "PROFILE_DIR_MISSING"
    );
    let path = dir.path().join("data/firefox-profiles/new");
    fs::create_dir_all(&path).expect("mkdir");
    let resolved = absolute(dir.path(), ".").expect("root");
    fs::write(
        path.join(".ag-profile-owner.json"),
        json!({"project_root":resolved}).to_string(),
    )
    .expect("marker");
    s.validate(dir.path()).expect("registered");
    s.firefox.profiles.push(Profile {
        id: "alias".into(),
        name: "alias".into(),
        path: "data/firefox-profiles/new".into(),
    });
    assert!(s.validate(dir.path()).is_err());
}
#[test]
fn trust_is_not_network_acceptance() {
    let dir = root();
    fixture(dir.path());
    let mut s = legacy::settings();
    s.routes.truncate(1);
    let path = dir.path().join("proxy/config.yaml");
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, "sample").expect("write");
    let differences = scan_integrity(dir.path(), &s, "routes").expect("scan");
    assert!(differences[0].changed);
    let trust = prepared_trust(dir.path(), &differences).expect("trust");
    let key = absolute(dir.path(), "proxy/config.yaml")
        .expect("path")
        .to_string_lossy()
        .into_owned();
    assert_eq!(trust["files"][&key]["network_verified"], false);
    assert_eq!(trust["files"][&key]["evidence"], "static_checked");
}
fn source() -> serde_json::Value {
    json!({"ipv6":false,"tun":{"enable":false},"rules":["MATCH,PROXY"],"proxies":[{"name":"DEMO-HOME","type":"vless","network":"xhttp","tls":true}],"proxy-groups":[{"name":"PROXY","type":"select","proxies":["DEMO-HOME"]}],"listeners":[{"name":"old","type":"socks","listen":"127.0.0.1","port":7990}]})
}
#[test]
fn private_runtime_port_propagation_preserves_source() {
    let dir = root();
    let mut s = legacy::settings();
    s.proxy.firefox_port = 29001;
    s.proxy.app_port = 29002;
    s.paths.runtime = "runtime-test".into();
    let route = s.routes[0].clone();
    let path = dir.path().join(&route.config);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    let bytes = source().to_string();
    fs::write(&path, &bytes).expect("write");
    let result = build_route(dir.path(), &s, &route).expect("build");
    let runtime: serde_json::Value = serde_json::from_slice(
        &fs::read(result["config_path"].as_str().expect("path")).expect("read"),
    )
    .expect("json");
    assert_eq!(runtime["listeners"][0]["port"], 29001);
    assert_eq!(runtime["listeners"][1]["port"], 29002);
    assert_eq!(fs::read_to_string(&path).expect("read"), bytes);
}
#[test]
fn dangerous_route_rejected_independent_of_hash_mode() {
    let dir = root();
    let mut s = legacy::settings();
    s.integrity.routes = IntegrityMode::Off;
    let p = dir.path().join("proxy/config.yaml");
    fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    for field in ["direct", "mode", "global_target", "tun", "lan", "ipv6"] {
        let mut v = source();
        match field {
            "direct" => v["rules"] = json!(["MATCH,DIRECT"]),
            "mode" => v["mode"] = json!("direct"),
            "global_target" => v["rules"] = json!(["DOMAIN,example.org,GLOBAL", "MATCH,PROXY"]),
            "tun" => v["tun"]["enable"] = json!(true),
            "lan" => v["allow-lan"] = json!(true),
            _ => v["ipv6"] = json!(true),
        }
        fs::write(&p, v.to_string()).expect("write");
        assert!(checked_route(dir.path(), &s, &s.routes[0]).is_err());
    }
}

#[test]
fn legacy_migration_is_one_time_and_preserves_old_evidence() {
    let dir = root();
    fs::create_dir_all(dir.path().join(".local")).expect("mkdir");
    let routes = legacy::settings()
        .routes
        .into_iter()
        .map(|route| {
            let mut value = serde_json::to_value(route).expect("route");
            value["sha256"] = json!("a".repeat(64));
            value
        })
        .collect::<Vec<_>>();
    fs::write(
        dir.path().join(".local/route-catalog.json"),
        json!({"routes":routes}).to_string(),
    )
    .expect("catalog");
    fs::write(
        dir.path().join(".local/component-manifest.json"),
        json!({"files":[{"path":"app/version.dll","sha256":"b".repeat(64)}]}).to_string(),
    )
    .expect("manifest");
    let migrated = initialize(dir.path()).expect("migration");
    assert_eq!(migrated.settings.integrity.routes, IntegrityMode::Warn);
    let trust = read_trust(dir.path()).expect("trust");
    let key = absolute(dir.path(), "proxy/config.yaml")
        .expect("path")
        .to_string_lossy()
        .into_owned();
    assert_eq!(trust["files"][&key]["sha256"], "a".repeat(64));
    assert_eq!(trust["files"][&key]["network_verified"], false);
    let before = fs::read(dir.path().join("config.toml")).expect("config");
    fs::write(dir.path().join(".local/route-catalog.json"), "broken").expect("legacy changed");
    initialize(dir.path()).expect("existing TOML takes priority");
    assert_eq!(
        fs::read(dir.path().join("config.toml")).expect("config"),
        before
    );
}

#[test]
fn runtime_copies_are_immutable_and_accept_loopback_mixed_source() {
    let dir = root();
    let s = legacy::settings();
    let p = dir.path().join("proxy/config.yaml");
    fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    let mut value = source();
    value["listeners"][0]["type"] = json!("mixed");
    fs::write(&p, value.to_string()).expect("source");
    let first = build_route(dir.path(), &s, &s.routes[0]).expect("first");
    let first_path = std::path::PathBuf::from(first["config_path"].as_str().expect("path"));
    let before = fs::read(&first_path).expect("runtime");
    value["log-level"] = json!("error");
    fs::write(&p, value.to_string()).expect("source");
    let second = build_route(dir.path(), &s, &s.routes[0]).expect("second");
    assert_ne!(first["config_path"], second["config_path"]);
    assert_eq!(fs::read(&first_path).expect("old runtime"), before);
    let second_path = second["config_path"].as_str().expect("path");
    fs::write(second_path, "changed runtime").expect("tamper");
    assert_eq!(
        build_route(dir.path(), &s, &s.routes[0])
            .expect_err("must not overwrite")
            .code,
        "RUNTIME_CHANGED"
    );
    assert_eq!(
        fs::read_to_string(second_path).expect("read"),
        "changed runtime"
    );
}

#[test]
fn runtime_snapshot_survives_broken_toml_and_missing_profile_marker() {
    let dir = root();
    fixture(dir.path());
    let profile = dir.path().join("data/firefox-profiles/old");
    fs::create_dir_all(&profile).expect("profile");
    let canonical = absolute(dir.path(), ".").expect("root");
    fs::write(
        profile.join(".ag-profile-owner.json"),
        json!({"project_root":canonical}).to_string(),
    )
    .expect("marker");
    let mut s = Settings::default();
    s.firefox.profiles.push(Profile {
        id: "old".into(),
        name: "old".into(),
        path: profile.to_string_lossy().into_owned(),
    });
    s.firefox.selected_profile = "old".into();
    let resolved = ResolvedSettings {
        settings: s.resolved(dir.path()).expect("resolve"),
        revision: "old".into(),
        config_path: dir.path().join("config.toml"),
    };
    atomic_write(
        &dir.path().join(".local/runtime-settings.json"),
        &serde_json::to_vec(&resolved).expect("json"),
    )
    .expect("save");
    fs::remove_file(profile.join(".ag-profile-owner.json")).expect("remove marker");
    fs::write(dir.path().join("config.toml"), "[broken").expect("broken");
    assert!(load(dir.path()).is_err());
    assert_eq!(
        runtime_settings(dir.path())
            .expect("identity snapshot remains available")
            .settings
            .firefox
            .selected_profile,
        "old"
    );
}

#[test]
fn app_network_guards_do_not_depend_on_hash_policy() {
    let dir = root();
    let mut s = Settings::default();
    s.integrity.components = IntegrityMode::Off;
    fs::create_dir_all(dir.path().join("runtime/app")).expect("app");
    fs::write(dir.path().join("runtime/app/Antigravity.exe"), "fixture").expect("exe");
    fs::write(dir.path().join("runtime/app/version.dll"), "fixture").expect("dll");
    let mut value = json!({"proxy":{"type":"socks5","host":"127.0.0.1","port":7991},"proxy_rules":{"dns_mode":"proxy","ipv6_mode":"block","udp_fallback":"block","allowed_ports":[],"routing":{"enabled":true,"default_action":"proxy","use_default_private":false,"rules":[{"name":"loopback","action":"direct","ip_cidrs_v4":["127.0.0.0/8"]}]}},"ui":{"client_hook":false}});
    let config = dir.path().join("runtime/app/config.json");
    fs::write(&config, value.to_string()).expect("config");
    check_app(dir.path(), &s).expect("safe");
    value["proxy_rules"]["dns_mode"] = json!("direct");
    fs::write(&config, value.to_string()).expect("config");
    assert_eq!(
        check_app(dir.path(), &s).expect_err("unsafe").code,
        "APP_CONFIG_UNSAFE"
    );
}

#[test]
fn route_selection_migration_is_independent_of_runtime_directory() {
    let dir = root();
    let legacy = dir.path().join("data/state/route-selection.json");
    fs::create_dir_all(legacy.parent().expect("parent")).expect("mkdir");
    fs::write(
        &legacy,
        json!({"schema_version":1,"first_hop":"xhttp-reality-vless","second_hop":"none"})
            .to_string(),
    )
    .expect("old selection");
    let text = toml::to_string_pretty(&legacy::settings())
        .unwrap()
        .replace("profiles = []\n", "");
    fs::write(dir.path().join("config.toml"), text).unwrap();
    initialize(dir.path()).expect("migrate");
    let original = fs::read(&legacy).expect("old selection remains");
    assert!(!dir.path().join(".local/route-selection.json").exists());
    assert_eq!(
        load(dir.path()).unwrap().settings.proxy.selected_profile,
        "direct-demo"
    );
    let document = editing_document(dir.path(), "paths.state", &json!("alternate-state"))
        .expect("new directory");
    atomic_write(&dir.path().join("config.toml"), document.as_bytes()).expect("save");
    fs::write(
        &legacy,
        json!({"schema_version":1,"first_hop":"xhttp-reality-vless","second_hop":"ss2022"})
            .to_string(),
    )
    .expect("stale legacy changed");
    initialize(dir.path()).expect("existing selection remains authoritative");
    assert_eq!(
        fs::read(&legacy).expect("legacy bytes"),
        json!({"schema_version":1,"first_hop":"xhttp-reality-vless","second_hop":"ss2022"})
            .to_string()
            .into_bytes()
    );
    assert_eq!(
        load(dir.path()).unwrap().settings.proxy.selected_profile,
        "direct-demo"
    );
    assert!(!original.is_empty());
}

#[test]
fn shipped_example_matches_typed_defaults() {
    let raw = include_str!("../../config.example.toml");
    let settings =
        ag_settings::parse(raw).expect("the credential-free example must remain valid TOML");
    let example: toml::Table = toml::from_str(raw).unwrap();
    assert_eq!(example["hotspot"]["normal_dns"].as_str(), Some("223.5.5.5"));
    assert_eq!(settings.hotspot.normal_dns, "223.5.5.5");
    assert_eq!(settings.paths.cli, "runtime/cli/agy.exe");
    assert!(settings.portable.enabled);
    assert!(settings.portable.restore_shell_host_home);
    assert!(!settings.modules.hotspot);
    assert!(!settings.modules.firefox);
    assert!(settings.modules.langpack);
    assert!(settings.modules.usage);
    let mut expected = ag_settings::Settings::default();
    assert!(!expected.portable.enabled);
    assert!(!expected.portable.restore_shell_host_home);
    expected.portable.enabled = true;
    expected.portable.restore_shell_host_home = true;
    assert_eq!(settings, expected);
}

#[cfg(windows)]
#[test]
fn normal_dns_legacy_default_and_atomic_update_preserve_comments() {
    let dir = root();
    let path = dir.path().join("config.toml");
    let legacy = "[hotspot]\nmode = 'normal' # keep mode\n";
    fs::write(&path, legacy).unwrap();
    let hotspot = load(dir.path()).unwrap().settings.hotspot;
    assert_eq!(hotspot.public_value()["normal_dns"], "223.5.5.5");
    assert!(hotspot.public_value().get("passphrase").is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), legacy);
    let update = |dns: &str| {
        control::execute_action(
            dir.path(),
            "UpdateSettings",
            json!({"key":"hotspot.normal_dns", "value":dns}),
        )
    };
    let first = update("192.0.2.53:53");
    assert!(first.ok, "{:?}", first.error);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# keep mode"));
    assert!(text.contains("normal_dns = \"192.0.2.53:53\""));
    fs::write(&path, format!("{} # keep dns\n", text.trim_end())).unwrap();
    let next = update("192.0.2.54:53#DIRECT");
    assert!(next.ok, "{:?}", next.error);
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.contains("normal_dns = \"192.0.2.54:53#DIRECT\" # keep dns"));
    assert_eq!(
        load(dir.path()).unwrap().settings.hotspot.normal_dns,
        "192.0.2.54:53#DIRECT"
    );
    for bad in [
        "198.18.0.1:53",
        "udp://198.18.0.2:53",
        "tcp://[::ffff:198.18.0.1]",
    ] {
        let rejected = update(bad);
        assert!(!rejected.ok, "expected rejection for {bad}");
        assert_eq!(rejected.error.unwrap().field, "hotspot.normal_dns");
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    }
}

#[test]
fn profile_ids_reject_windows_device_names_case_insensitively() {
    for name in ["CON", "prn", "Aux", "nul"] {
        assert!(!id_valid(name), "reserved device name: {name}");
    }
    for prefix in ["COM", "lpt"] {
        for number in 1..=9 {
            let name = format!("{prefix}{number}");
            assert!(!id_valid(&name), "reserved device name: {name}");
        }
    }
    for name in ["work-a", "A_1", "COM0", "COM10", "LPT0", "con-backup"] {
        assert!(id_valid(name), "valid profile name: {name}");
    }
    for name in ["", "中文", "a.b", "../b", "a\\b", "a b", "work\n"] {
        assert!(!id_valid(name), "invalid profile name: {name:?}");
    }
    assert!(id_valid(&"a".repeat(64)));
    assert!(!id_valid(&"a".repeat(65)));
}

#[test]
fn profile_rename_prepares_selection_and_preserves_comments_without_writing() {
    let dir = root();
    let profile = dir.path().join("data/firefox-profiles/work-a");
    fs::create_dir_all(&profile).expect("profile directory");
    fs::write(
        profile.join(".ag-profile-owner.json"),
        json!({"project_root": absolute(dir.path(), ".").expect("root"), "profile_id":"work-a"})
            .to_string(),
    )
    .expect("owner marker");
    let original = "# keep root\n[firefox]\nselected_profile = 'work-a' # keep selection\nprofiles = [{id='default', name='Default', path='data/firefox-profiles/default'}, {id='work-a', name='Work', path='data/firefox-profiles/work-a'}] # keep list\n\n[gui]\ntheme = 'dark' # keep GUI\n";
    fs::write(dir.path().join("config.toml"), original).expect("config");
    let plan = prepare_profile_rename(dir.path(), "work-a", "work-b").expect("prepare rename");
    let settings = parse(&plan.document).expect("new config");
    assert_eq!(settings.firefox.selected_profile, "work-b");
    let renamed = &settings.firefox.profiles[1];
    assert_eq!(renamed.id, "work-b");
    assert_eq!(renamed.name, "work-b");
    assert_eq!(renamed.path, "data/firefox-profiles/work-b");
    for comment in [
        "# keep root",
        "# keep selection",
        "# keep list",
        "# keep GUI",
    ] {
        assert!(plan.document.contains(comment), "lost comment: {comment}");
    }
    assert!(plan.document.contains("theme = 'dark'"));
    assert_eq!(
        fs::read_to_string(dir.path().join("config.toml")).expect("original config"),
        original
    );
    assert!(profile.exists());
    assert!(!dir.path().join("data/firefox-profiles/work-b").exists());
}

#[test]
fn profile_rename_rejects_duplicate_missing_and_unowned_sources() {
    let dir = root();
    fixture(dir.path());
    let source = dir.path().join("data/firefox-profiles/work-a");
    let other = dir.path().join("data/firefox-profiles/other");
    for path in [&source, &other] {
        fs::create_dir_all(path).expect("mkdir");
        fs::write(
            path.join(".ag-profile-owner.json"),
            json!({"project_root":absolute(dir.path(), ".").expect("root")}).to_string(),
        )
        .expect("marker");
    }
    let profiles = json!([
        {"id":"default","name":"Default","path":"data/firefox-profiles/default"},
        {"id":"work-a","name":"Work","path":"data/firefox-profiles/work-a"},
        {"id":"other","name":"Other","path":"data/firefox-profiles/other"}
    ]);
    let document = editing_document(dir.path(), "firefox.profiles", &profiles).expect("profiles");
    atomic_write(&dir.path().join("config.toml"), document.as_bytes()).expect("config");
    for (id, name, code) in [
        ("default", "new", "PROFILE_DIR_MISSING"),
        ("missing", "new", "PROFILE_MISSING"),
        ("work-a", "WORK-A", "PROFILE_UNCHANGED"),
        ("work-a", "OTHER", "PROFILE_DUPLICATE"),
        ("work-a", "CON", "PROFILE_ID"),
    ] {
        assert_eq!(
            prepare_profile_rename(dir.path(), id, name)
                .expect_err("must reject")
                .code,
            code
        );
    }
    fs::write(
        source.join(".ag-profile-owner.json"),
        "{\"project_root\":\"different-root\"}",
    )
    .expect("wrong owner");
    assert_eq!(
        prepare_profile_rename(dir.path(), "work-a", "work-b")
            .expect_err("unowned")
            .code,
        "PROFILE_NOT_OWNED"
    );
    fs::remove_dir_all(source).expect("remove fixture source");
    assert_eq!(
        prepare_profile_rename(dir.path(), "work-a", "work-b")
            .expect_err("missing source")
            .code,
        "PROFILE_DIR_MISSING"
    );
}

#[test]
fn profile_rename_preserves_array_of_tables_absolute_paths_and_unselected_profile() {
    let dir = root();
    let source = dir.path().join("data/firefox-profiles/work-a");
    fs::create_dir_all(&source).expect("mkdir");
    fs::write(
        source.join(".ag-profile-owner.json"),
        json!({"project_root":absolute(dir.path(), ".").expect("root")}).to_string(),
    )
    .expect("marker");
    let path = source.to_string_lossy().replace('\\', "/");
    let original = format!(
        "[firefox]\nselected_profile = 'default' # keep selection\n[[firefox.profiles]]\nid = 'default'\nname = 'Default'\npath = 'data/firefox-profiles/default'\n[[firefox.profiles]]\nid = 'work-a' # keep ID\nname = 'Work'\npath = '{path}' # keep path\n"
    );
    fs::write(dir.path().join("config.toml"), original).expect("config");
    let plan = prepare_profile_rename(dir.path(), "work-a", "work-b").expect("plan");
    let settings = parse(&plan.document).expect("parse");
    assert_eq!(settings.firefox.selected_profile, "default");
    assert_eq!(
        settings.firefox.profiles[1].path,
        source
            .with_file_name("work-b")
            .to_string_lossy()
            .replace('\\', "/")
    );
    assert!(plan.document.contains("# keep ID"));
    assert!(plan.document.contains("# keep path"));
    assert!(plan.document.contains("# keep selection"));
}

#[test]
fn r03_owned_paths_reject_protected_roots_and_case_variants() {
    let dir = root();
    for name in ["sources", "ghost-test", "backups"] {
        for suffix in ["", "/child/config.json"] {
            for relative in [
                format!("{name}{suffix}"),
                format!("{}{suffix}", name.to_uppercase()),
            ] {
                assert_eq!(
                    owned_path(dir.path(), &relative).unwrap_err().code,
                    "PATH_OWNERSHIP"
                );
                assert_eq!(
                    lexical_owned_path(dir.path(), &relative).unwrap_err().code,
                    "PATH_OWNERSHIP"
                );
                #[cfg(windows)]
                {
                    let absolute = dir.path().join(&relative).to_string_lossy().to_uppercase();
                    assert_eq!(
                        owned_path(dir.path(), &absolute).unwrap_err().code,
                        "PATH_OWNERSHIP"
                    );
                }
            }
        }
    }
    assert!(owned_path(dir.path(), "sources-safe/child").is_ok());
}

#[test]
fn r03_bom_broken_chinese_toml_never_panics_and_keeps_line_numbers() {
    for clean in [
        "# 中文注释\n[proxy\n",
        "[gui]\ntheme='深色'\n[proxy]\nfirefox_port='坏值'\n",
        "# 中英 x\n[proxy]\nfirefox_port = @\n",
    ] {
        let plain = parse(clean).unwrap_err();
        let with_bom = std::panic::catch_unwind(|| parse(&format!("\u{feff}{clean}")))
            .expect("BOM parse must not panic")
            .unwrap_err();
        assert_eq!(with_bom.code, "CONFIG_PARSE");
        assert_eq!(with_bom.message, plain.message);
    }
}

#[test]
fn r03_route_rejects_non_object_tun_without_panicking() {
    let dir = root();
    let settings = legacy::settings();
    let file = dir.path().join(&settings.routes[0].config);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    for tun in [json!(false), json!("off"), json!([]), json!(null), json!(5)] {
        let mut route = source();
        route["tun"] = tun;
        fs::write(&file, route.to_string()).unwrap();
        let result =
            std::panic::catch_unwind(|| checked_route(dir.path(), &settings, &settings.routes[0]));
        assert!(result.expect("bad route must not panic").is_err());
    }
}

#[test]
fn r03_snapshot_read_errors_do_not_fall_back_to_requested_settings() {
    let dir = root();
    fixture(dir.path());
    let file = dir.path().join(".local/runtime-settings.json");
    assert!(
        runtime_settings(dir.path()).is_ok(),
        "only absence falls back"
    );
    fs::write(&file, [0xff, 0xfe]).unwrap();
    assert!(
        runtime_settings(dir.path()).is_err(),
        "invalid UTF-8 must not fall back"
    );
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(
        runtime_settings(dir.path()).is_err(),
        "directory/read errors must not fall back"
    );
}

#[test]
fn r03_checked_route_strips_all_control_endpoints_and_hashes_checked_bytes() {
    let dir = root();
    let settings = legacy::settings();
    let path = dir.path().join(&settings.routes[0].config);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut input = source();
    let keys = [
        "external-controller",
        "external-controller-pipe",
        "external-controller-unix",
        "external-controller-tls",
        "external-doh-server",
        "secret",
    ];
    for key in keys {
        input[key] = json!("synthetic-control-value");
    }
    let bytes = format!("# 原文件中文注释\n{}", input).into_bytes();
    fs::write(&path, &bytes).unwrap();
    let checked = checked_route(dir.path(), &settings, &settings.routes[0]).unwrap();
    assert_eq!(checked.source_sha256, hash_bytes(&bytes));
    assert_eq!(
        checked.source_path,
        owned_path(dir.path(), &settings.routes[0].config).unwrap()
    );
    for key in keys {
        assert!(checked.config.get(key).is_none());
    }
    let built = build_route(dir.path(), &settings, &settings.routes[0]).unwrap();
    assert_eq!(built["source_sha256"], checked.source_sha256);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn r04_setting_key_cannot_traverse_scalar_or_array() {
    let dir = root();
    fixture(dir.path());
    let path = dir.path().join("config.toml");
    let original = fs::read(&path).unwrap();
    for key in [
        "proxy.app_port.bad",
        "proxy.app_port.bad.deeper",
        "firefox.profiles.bad",
        "firefox.profiles.bad.deeper",
        "routes.bad",
        "routes.bad.deeper",
    ] {
        let error = editing_document(dir.path(), key, &json!(123)).unwrap_err();
        assert_eq!(error.code, "CONFIG_KEY", "{key}: {error:?}");
        assert_eq!(error.field, key);
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}

#[test]
fn r05_profile_path_comparison_folds_ascii_only() {
    let dir = root();
    let mut settings = Settings::default();
    settings.firefox.profiles.extend([
        Profile {
            id: "sigma_upper".into(),
            name: "Sigma upper".into(),
            path: "data/firefox-profiles/Σ".into(),
        },
        Profile {
            id: "sigma_lower".into(),
            name: "Sigma lower".into(),
            path: "data/firefox-profiles/σ".into(),
        },
    ]);
    settings.validate(dir.path()).unwrap();
}

#[cfg(windows)]
#[test]
fn r05_dangling_junction_is_not_treated_as_missing_ancestor() {
    use std::os::windows::process::CommandExt;
    let dir = root();
    let target = root();
    let junction = dir.path().join("dangling-junction");
    let result = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(&junction)
        .arg(target.path())
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(result.status.success());
    fs::remove_dir_all(target.path()).unwrap();
    assert_eq!(
        absolute(dir.path(), "dangling-junction/child")
            .unwrap_err()
            .code,
        "PATH_INVALID"
    );
    fs::remove_dir(&junction).unwrap();
}

#[test]
fn r05_legacy_route_ids_reject_ascii_case_aliases() {
    let dir = root();
    let mut settings = legacy::settings();
    settings.routes[1].id = settings.routes[0].id.to_ascii_uppercase();
    let error = settings.validate(dir.path()).unwrap_err();
    assert_eq!(error.code, "CONFIG_INVALID");
    assert_eq!(error.field, "routes");
}

#[test]
fn b01_legacy_config_compat_and_firefox_fence_rules() {
    let dir = root();
    // Legacy config omitting cli, [portable], and [modules] parses cleanly.
    let legacy_toml = r#"
schema_version = 1
[paths]
mihomo = "bin/mihomo.exe"
firefox = "firefox/app/firefox.exe"
app = "app/Antigravity.exe"
node = "bin/node.exe"
runtime = "proxy/runtime"
state = "proxy/runtime/state"
logs = "logs"
[firefox]
selected_profile = "default"
new_profiles_dir = "firefox/profiles"
[[firefox.profiles]]
id = "default"
name = "default"
path = "firefox/profiles/default"
[usage]
data_dir = "proxy/runtime/state/usage"
"#;
    let parsed = parse(legacy_toml).expect("legacy config parses");
    assert_eq!(parsed.paths.cli, "runtime/cli/agy.exe");
    assert!(!parsed.portable.enabled);
    assert!(!parsed.modules.hotspot);
    assert!(!parsed.modules.firefox);
    assert!(parsed.modules.langpack);
    assert!(parsed.modules.usage);

    // Without legacy directories on disk, fence MUST reject legacy firefox paths.
    let err_bin = parsed.validate(dir.path()).unwrap_err();
    assert_eq!(err_bin.code, "FIREFOX_PATH_OUTSIDE_FENCE");
    assert_eq!(err_bin.field, "paths.firefox");

    fs::create_dir_all(dir.path().join("firefox/app")).unwrap();
    fs::write(dir.path().join("firefox/app/firefox.exe"), b"fixture").unwrap();
    let err_prof = parsed.validate(dir.path()).unwrap_err();
    assert_eq!(err_prof.code, "FIREFOX_PATH_OUTSIDE_FENCE");
    assert_eq!(err_prof.field, "firefox.new_profiles_dir");

    // Creating legacy firefox/profiles allows backward-compatible validation.
    fs::create_dir_all(dir.path().join("firefox/profiles/default")).unwrap();
    parsed.validate(dir.path()).expect("legacy on-disk allowed");

    // External and non-fence Firefox paths MUST fail closed with FIREFOX_PATH_OUTSIDE_FENCE.
    for bad_bin in [
        "../external/firefox.exe",
        "other/firefox.exe",
        "runtime/app/firefox.exe",
    ] {
        let mut s = Settings::default();
        s.paths.firefox = bad_bin.into();
        let err = s.validate(dir.path()).unwrap_err();
        assert_eq!(err.code, "FIREFOX_PATH_OUTSIDE_FENCE", "{bad_bin}");
    }
    for bad_prof in [
        "../external/prof",
        "data/other/prof",
        "runtime/firefox/prof",
    ] {
        let mut s = Settings::default();
        s.firefox.profiles[0].path = bad_prof.into();
        let err = s.validate(dir.path()).unwrap_err();
        assert_eq!(err.code, "FIREFOX_PATH_OUTSIDE_FENCE", "{bad_prof}");
    }
}

#[test]
fn b01_portable_and_modules_editing_document_support() {
    let dir = root();
    fixture(dir.path());
    let edited = editing_document(dir.path(), "portable.enabled", &json!(true)).unwrap();
    assert!(parse(&edited).unwrap().portable.enabled);
    let edited_mod = editing_document(dir.path(), "modules.firefox", &json!(true)).unwrap();
    assert!(parse(&edited_mod).unwrap().modules.firefox);
    let mut bad = Settings::default();
    bad.portable.home_dir = "../outside-home".into();
    assert!(bad.validate(dir.path()).is_err());
}
