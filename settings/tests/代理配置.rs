#[path = "fixtures/旧路由.rs"]
mod legacy;
use ag_settings::*;
use serde_json::json;
use std::fs;
fn fixture() -> (tempfile::TempDir, Settings, ProxyProfile) {
    let root = tempfile::tempdir().unwrap();
    let mut settings = Settings::default();
    let profile = ProxyProfile {
        id: "work".into(),
        name: "办公出口".into(),
        config: "proxy/work.yaml".into(),
        target_group: "PROXY".into(),
    };
    settings.proxy.profiles = vec![profile.clone()];
    settings.proxy.selected_profile = "work".into();
    fs::create_dir_all(root.path().join("proxy")).unwrap();
    fs::write(root.path().join(&profile.config), safe_yaml().to_string()).unwrap();
    (root, settings, profile)
}
fn safe_yaml() -> serde_json::Value {
    json!({"proxies":[{"name":"first","type":"vless","uuid":"synthetic-uuid","server":"192.0.2.10","network":"xhttp","tls":true},{"name":"second","type":"socks5","server":"127.0.0.1","port":12345,"dialer-proxy":"first","password":"synthetic-password"}],"proxy-groups":[{"name":"PROXY","type":"select","proxies":["first","second"]}],"rules":["MATCH,PROXY"]})
}
#[test]
fn proxy_multi_node_dialer_chain_and_recursive_redaction() {
    let (root, settings, profile) = fixture();
    let checked = checked_proxy(root.path(), &settings, &profile).unwrap();
    assert_eq!(checked.target_group, "PROXY");
    assert_eq!(checked.config["tun"]["enable"], false);
    let before = fs::read(root.path().join(&profile.config)).unwrap();
    let preview = inspect_proxy(root.path(), &profile).unwrap();
    let text = preview["redacted_content"].as_str().unwrap();
    for secret in ["synthetic-uuid", "synthetic-password", "192.0.2.10"] {
        assert!(!text.contains(secret));
    }
    assert!(text.contains("[REDACTED]"));
    assert_eq!(before, fs::read(root.path().join(&profile.config)).unwrap());
}
#[test]
fn proxy_rejects_unsafe_terminal_rules_fallbacks_and_network_settings() {
    let (root, settings, profile) = fixture();
    for key in [
        "allow-lan",
        "bind-address",
        "tun",
        "skip-cert-verify",
        "terminal-direct",
        "terminal-reject",
        "group-direct",
    ] {
        let mut value = safe_yaml();
        match key {
            "allow-lan" => value["allow-lan"] = json!(true),
            "bind-address" => value["bind-address"] = json!("0.0.0.0"),
            "tun" => value["tun"] = json!(true),
            "skip-cert-verify" => value["proxies"][0]["skip-cert-verify"] = json!(true),
            "terminal-direct" => value["rules"] = json!(["MATCH,DIRECT"]),
            "terminal-reject" => value["rules"] = json!(["MATCH,REJECT"]),
            _ => value["proxy-groups"][0]["proxies"] = json!(["first", "DIRECT"]),
        }
        fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
        assert!(
            checked_proxy(root.path(), &settings, &profile).is_err(),
            "{key}"
        );
    }
}
#[test]
fn proxy_strips_embedded_control_and_doh_listeners() {
    let (root, settings, profile) = fixture();
    let mut value = safe_yaml();
    for key in [
        "external-controller",
        "external-controller-tls",
        "external-controller-unix",
        "external-controller-pipe",
        "external-controller-cors",
        "external-controller-pipe-access-sid",
        "external-doh-server",
        "secret",
    ] {
        value[key] = json!("synthetic-secret");
    }
    fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
    let checked = checked_proxy(root.path(), &settings, &profile).unwrap();
    assert!(
        !serde_yaml_ng::to_string(&checked.config)
            .unwrap()
            .contains("synthetic-secret")
    );
}
#[test]
fn hotspot_defaults_validation_never_echoes_password() {
    let root = tempfile::tempdir().unwrap();
    let mut settings = Settings::default();
    assert_eq!(settings.hotspot.mode, "proxy");
    assert_eq!(settings.hotspot.tun_device, "HotspotTUN");
    settings.validate(root.path()).unwrap();
    settings.hotspot.passphrase = "too-short".into();
    settings.validate(root.path()).unwrap();
    for value in ["short", "中文口令不允许", "this\npassword"] {
        settings.hotspot.passphrase = value.into();
        let error = settings.validate(root.path()).unwrap_err();
        assert!(!error.to_string().contains(value));
    }
    settings.hotspot.passphrase = String::new();
    settings.hotspot.controller_port = settings.proxy.app_port;
    assert!(settings.validate(root.path()).is_err());
    settings.hotspot.controller_port = 17992;
    settings.hotspot.ssid = "中".repeat(11);
    assert!(settings.validate(root.path()).is_err());
}

#[test]
fn normal_dns_accepts_direct_resolvers_and_valid_uri_hosts() {
    let root = tempfile::tempdir().unwrap();
    let mut settings = Settings::default();
    for dns in [
        "system",
        " 223.5.5.5 ",
        "192.0.2.53:53",
        "192.0.2.53:1#DIRECT",
        "udp://192.0.2.53:65535",
        "tcp://dns-router:53",
        "tls://dns.example.org:853#DIRECT",
        "https://dns.example.org/dns-query",
        "quic://[2001:db8::53]:853",
        "198.19.0.1",
        "198.19.0.2",
    ] {
        settings.hotspot.normal_dns = dns.into();
        assert!(settings.validate(root.path()).is_ok(), "{dns:?}");
    }
    let prefix = "https://dns.example.org/";
    settings.hotspot.normal_dns = format!("{prefix}{}", "a".repeat(256 - prefix.len()));
    settings.validate(root.path()).unwrap();
    settings.hotspot.normal_dns.push('a');
    assert_eq!(
        settings.validate(root.path()).unwrap_err().field,
        "hotspot.normal_dns"
    );
}

#[test]
fn normal_dns_rejects_bad_hosts_fragments_credentials_and_tun_loops() {
    let root = tempfile::tempdir().unwrap();
    let mut settings = Settings::default();
    for dns in [
        "",
        " ",
        "192.0. 2.53",
        "192.0.2.53\n",
        "https://dns.example/a\u{7f}",
        "system#DIRECT",
        "system#RESI",
        "223.5.5.5#RESI",
        "223.5.5.5#direct",
        "223.5.5.5#DIRECT#DIRECT",
        "https://dns.example/#RESI#DIRECT",
        "dns.example",
        "999.1.1.1",
        "1.1.1.1:0",
        "1.1.1.1:65536",
        "1.1.1.1:+53",
        "http://dns.example",
        "file:///dns",
        "tls://",
        "https:///dns-query",
        "https://user:sentinel@dns.example/",
        "https://dns.example/path@host",
        "tcp://-dns.example",
        "udp://dns..example",
        "udp://999.1.1.1",
        "tcp://host:",
        "tls://host:65536",
        "https://host:0/path",
        "quic://[bad]:853",
        "198.18.0.1",
        "198.18.0.2",
        "198.18.0.1:53",
        "198.18.0.1:53#DIRECT",
        "udp://198.18.0.2:53",
        "https://198.18.0.1/dns-query",
        "tls://198.18.0.2.",
        "tcp://[::ffff:198.18.0.1]",
        "tcp://[::ffff:198.18.0.2]",
    ] {
        settings.hotspot.normal_dns = dns.into();
        let err = settings.validate(root.path()).expect_err(dns);
        assert_eq!(err.code, "CONFIG_INVALID", "{dns:?}");
        assert_eq!(err.field, "hotspot.normal_dns", "{dns:?}");
        assert!(!err.to_string().contains("sentinel"));
    }
}

#[test]
fn proxy_ids_paths_and_size_bounds() {
    let (root, mut settings, mut profile) = fixture();
    for id in ["CON", "com1", "LPT9", ".", "a/b", "中文"] {
        settings.proxy.profiles[0].id = id.into();
        assert!(settings.validate(root.path()).is_err());
    }
    settings.proxy.profiles[0] = profile.clone();
    for config in ["../work.yaml", "proxy/not.txt", "C:/external.yaml"] {
        settings.proxy.profiles[0].config = config.into();
        assert!(settings.validate(root.path()).is_err());
    }
    profile.config = "proxy/huge.yaml".into();
    fs::write(
        root.path().join(&profile.config),
        vec![b' '; 256 * 1024 + 1],
    )
    .unwrap();
    assert_eq!(
        inspect_proxy(root.path(), &profile).unwrap_err().code,
        "PROXY_PROFILE_TOO_LARGE"
    );
}
#[test]
fn legacy_migration_preserves_gui_comments_selection_and_source_bytes() {
    let root = tempfile::tempdir().unwrap();
    let settings = legacy::settings();
    let mut doc = toml::to_string_pretty(&settings).unwrap();
    doc = doc.replace("profiles = []\n", "");
    doc.push_str("\n# 留下 GUI 注释\n[gui]\ncustom = '保留'\n");
    fs::write(root.path().join("config.toml"), doc).unwrap();
    fs::create_dir_all(root.path().join(".local")).unwrap();
    fs::write(
        root.path().join(".local/route-selection.json"),
        json!({"schema_version":1,"first_hop":"xhttp-reality-vless","second_hop":"none"})
            .to_string(),
    )
    .unwrap();
    let value = initialize(root.path()).unwrap();
    assert_eq!(value.settings.proxy.profiles.len(), 2);
    assert_eq!(value.settings.proxy.selected_profile, "direct-demo");
    let migrated = fs::read_to_string(root.path().join("config.toml")).unwrap();
    assert!(migrated.contains("# 留下 GUI 注释"));
    assert!(migrated.contains("custom = '保留'"));
    assert_eq!(
        fs::read_to_string(root.path().join(".local/route-selection.json")).unwrap(),
        json!({"schema_version":1,"first_hop":"xhttp-reality-vless","second_hop":"none"})
            .to_string()
    );
}

#[test]
fn v060_fresh_defaults_have_no_hardcoded_proxy_catalog() {
    let root = tempfile::tempdir().unwrap();
    let defaults = Settings::default();
    assert!(defaults.routes.is_empty());
    assert!(defaults.proxy.profiles.is_empty());
    let created = initialize(root.path()).unwrap();
    assert!(created.settings.proxy.profiles.is_empty());
    assert!(created.settings.proxy.selected_profile.is_empty());
    assert!(
        !fs::read_to_string(root.path().join("config.toml"))
            .unwrap()
            .contains("DEMO-DIRECT")
    );
}

#[test]
fn v060_registered_proxy_rejects_junction_source_and_aliases() {
    use std::os::windows::process::CommandExt;
    let (root, mut settings, mut profile) = fixture();
    settings.proxy.profiles.push(ProxyProfile {
        id: "alias".into(),
        name: "alias".into(),
        config: "proxy/./work.yaml".into(),
        target_group: String::new(),
    });
    assert!(settings.validate(root.path()).is_err());
    let other = tempfile::tempdir().unwrap();
    fs::write(other.path().join("work.yaml"), safe_yaml().to_string()).unwrap();
    let link = root.path().join("linked");
    let result = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(&link)
        .arg(other.path())
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(result.status.success());
    profile.config = "linked/work.yaml".into();
    assert!(read_proxy_source(root.path(), &profile).is_err());
    fs::remove_dir(&link).unwrap();
}

#[test]
fn proxy_auto_inclusion_checks_every_possible_member() {
    let (root, settings, profile) = fixture();
    let mut value = safe_yaml();
    value["proxy-groups"][0]
        .as_object_mut()
        .unwrap()
        .remove("proxies");
    value["proxy-groups"][0]["include-all-proxies"] = json!(true);
    fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
    assert!(checked_proxy(root.path(), &settings, &profile).is_ok());
    for kind in ["direct", "reject"] {
        value["proxies"][0]["type"] = json!(kind);
        fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
        assert!(
            checked_proxy(root.path(), &settings, &profile).is_err(),
            "automatic member {kind}"
        );
    }
    let mut provider = safe_yaml();
    provider["proxy-groups"][0]["use"] = json!(["unverified-provider"]);
    fs::write(root.path().join(&profile.config), provider.to_string()).unwrap();
    assert!(checked_proxy(root.path(), &settings, &profile).is_err());
}

#[test]
fn proxy_match_is_unique_and_last() {
    let (root, settings, profile) = fixture();
    for target in ["DIRECT", "REJECT", "PROXY"] {
        let mut value = safe_yaml();
        value["rules"] = json!([format!("MATCH,{target}"), "MATCH,PROXY"]);
        fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
        assert!(
            checked_proxy(root.path(), &settings, &profile).is_err(),
            "earlier MATCH,{target}"
        );
    }
}

#[test]
fn proxy_preview_redacts_protocol_credentials_and_authentication_lists() {
    let (root, _settings, profile) = fixture();
    let mut value = safe_yaml();
    value["proxies"][0]["psk"] = json!("synthetic-snell-credential");
    value["proxies"][1]["auth-str"] = json!("synthetic-hysteria-credential");
    value["authentication"] = json!(["synthetic-user:synthetic-auth-list-credential"]);
    fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
    let preview = inspect_proxy(root.path(), &profile).unwrap();
    let text = preview["redacted_content"].as_str().unwrap();
    for secret in [
        "synthetic-snell-credential",
        "synthetic-hysteria-credential",
        "synthetic-auth-list-credential",
        "synthetic-user",
    ] {
        assert!(!text.contains(secret), "credential leaked in preview");
    }
}

#[test]
fn proxy_preview_redacts_protocol_fields_and_urls_everywhere() {
    let (root, _settings, profile) = fixture();
    let mut value = safe_yaml();
    let sentinels = [
        "passphrase-sentinel",
        "protocol-param-sentinel",
        "obfs-param-sentinel",
        "bare-key-sentinel",
        "ca-sentinel",
        "ca-str-sentinel",
        "ip-sentinel",
        "endpoint-sentinel",
        "reserved-sentinel",
        "url-field-sentinel",
        "userinfo-sentinel",
        "url-host-sentinel",
        "query-sentinel",
        "fallback-host-sentinel",
        "fallback-query-sentinel",
    ];
    for (key, sentinel) in [
        ("passphrase", sentinels[0]),
        ("private-key-passphrase", sentinels[0]),
        ("protocol-param", sentinels[1]),
        ("obfs-param", sentinels[2]),
        ("key", sentinels[3]),
        ("ca", sentinels[4]),
        ("ca-str", sentinels[5]),
        ("ip", sentinels[6]),
        ("endpoint", sentinels[7]),
        ("reserved", sentinels[8]),
        ("subscription-url", sentinels[9]),
        ("external-ui-url", sentinels[9]),
    ] {
        value["proxies"][0][key] = json!(sentinel);
    }
    value["dns"] = json!({
        "nameserver":["https://userinfo-sentinel:pw@url-host-sentinel/query?token=query-sentinel"],
        "fallback":["https://fallback-host-sentinel/dns?secret=fallback-query-sentinel"]
    });
    fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
    let preview = inspect_proxy(root.path(), &profile).unwrap();
    let text = preview["redacted_content"].as_str().unwrap();
    for sentinel in sentinels {
        assert!(!text.contains(sentinel), "{sentinel} leaked in preview");
    }
    assert!(text.contains("[REDACTED URL]"));
}
#[test]
fn proxy_leaf_type_is_required_and_reject_like_nodes_are_denied() {
    let (root, settings, profile) = fixture();
    for kind in ["reject-drop", "pass", "compatible", "REJECT_DROP"] {
        let mut value = safe_yaml();
        value["proxies"][0]["type"] = json!(kind);
        fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
        assert!(
            checked_proxy(root.path(), &settings, &profile).is_err(),
            "{kind}"
        );
    }
    let mut value = safe_yaml();
    value["proxies"][0].as_object_mut().unwrap().remove("type");
    fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
    assert!(checked_proxy(root.path(), &settings, &profile).is_err());
}

#[test]
fn checked_proxy_and_route_strip_dns_listener_but_keep_nameservers() {
    let (root, settings, profile) = fixture();
    let mut value = safe_yaml();
    value["dns"] = json!({
        "enable":true,
        "listen":"0.0.0.0:53",
        "nameserver":["https://192.0.2.53/dns-query"]
    });
    fs::write(root.path().join(&profile.config), value.to_string()).unwrap();

    let checked = checked_proxy(root.path(), &settings, &profile).unwrap();
    assert!(checked.config["dns"]["listen"].is_null());
    assert_eq!(
        checked.config["dns"]["nameserver"][0].as_str(),
        Some("https://192.0.2.53/dns-query")
    );
    let source: serde_json::Value =
        serde_yaml_ng::from_slice(&fs::read(root.path().join(&profile.config)).unwrap()).unwrap();
    assert_eq!(source["dns"]["listen"], "0.0.0.0:53");

    let route = RouteBinding {
        id: profile.id.clone(),
        first_hop: "synthetic-first".into(),
        second_hop: "synthetic-second".into(),
        label: "synthetic route".into(),
        config: profile.config.clone(),
        proxy_name: "PROXY".into(),
        expected_exit: String::new(),
    };
    let checked_route = checked_route(root.path(), &settings, &route).unwrap();
    assert!(checked_route.config["dns"]["listen"].is_null());
    assert_eq!(
        checked_route.config["dns"]["nameserver"],
        json!(["https://192.0.2.53/dns-query"])
    );
}

#[test]
fn proxy_group_diamond_reuses_memoized_validated_subgroups() {
    let (root, settings, mut profile) = fixture();
    profile.target_group = "TOP".into();
    let mut value = safe_yaml();
    value["proxy-groups"] = json!([
        {"name":"TOP","type":"select","proxies":["LEFT","RIGHT"]},
        {"name":"LEFT","type":"select","proxies":["SHARED"]},
        {"name":"RIGHT","type":"select","proxies":["SHARED"]},
        {"name":"SHARED","type":"select","proxies":["first"]}
    ]);
    value["rules"] = json!(["MATCH,TOP"]);
    fs::write(root.path().join(&profile.config), value.to_string()).unwrap();
    assert!(checked_proxy(root.path(), &settings, &profile).is_ok());
}
