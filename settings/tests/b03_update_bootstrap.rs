use ag_settings::{
    bootstrap::{
        MAX_ZIP_ENTRIES, MAX_ZIP_UNCOMPRESSED_BYTES, load_manifest, parse_checksum_for_asset,
        prevalidate_zip, resolve_expected_archive_sha256, validate_effective_download_url,
        validate_official_https_url, verify_part_sha256_or_delete,
    },
    control::execute_action,
    editing_document, hash_bytes, initialize, load, parse, redact_proxy_url,
    update::{current_app_version, is_newer_version, parse_github_release, parse_semver},
};
use serde_json::json;
use std::{fs, path::Path};

#[derive(Clone)]
struct ZipEntrySpec {
    name: String,
    data: Vec<u8>,
    external_attrs: u32,
    version_made_by: u16,
    declared_uncompressed_override: Option<u32>,
}

impl ZipEntrySpec {
    fn file(name: &str, data: &[u8]) -> Self {
        Self {
            name: name.to_string(),
            data: data.to_vec(),
            external_attrs: 0o100644 << 16,
            version_made_by: (3 << 8) | 20,
            declared_uncompressed_override: None,
        }
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn build_stored_zip(entries: &[ZipEntrySpec]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for e in entries {
        let offset = out.len() as u32;
        let name = e.name.as_bytes();
        let data = &e.data;
        let crc = crc32(data);
        let len = data.len() as u32;
        let uncomp = e.declared_uncompressed_override.unwrap_or(len);

        // Local file header (30 bytes + name + data)
        out.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0_u16.to_le_bytes()); // flags
        out.extend_from_slice(&0_u16.to_le_bytes()); // method: stored
        out.extend_from_slice(&0_u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0_u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&uncomp.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        out.extend_from_slice(name);
        out.extend_from_slice(data);

        // Central directory header (46 bytes + name)
        cd.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        cd.extend_from_slice(&e.version_made_by.to_le_bytes());
        cd.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0_u16.to_le_bytes()); // flags
        cd.extend_from_slice(&0_u16.to_le_bytes()); // method: stored
        cd.extend_from_slice(&0_u16.to_le_bytes()); // mod time
        cd.extend_from_slice(&0_u16.to_le_bytes()); // mod date
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&len.to_le_bytes());
        cd.extend_from_slice(&uncomp.to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        cd.extend_from_slice(&0_u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0_u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&e.external_attrs.to_le_bytes());
        cd.extend_from_slice(&offset.to_le_bytes());
        cd.extend_from_slice(name);
    }
    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);
    // EOCD (22 bytes)
    out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

fn init_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    initialize(dir.path()).unwrap();
    dir
}

fn write_zip(path: &Path, entries: &[ZipEntrySpec]) {
    fs::write(path, build_stored_zip(entries)).unwrap();
}

#[test]
fn config_legacy_omits_update_bootstrap_and_validates_new_sections() {
    let dir = init_project();
    let legacy = parse("schema_version = 1\n").unwrap();
    assert!(legacy.update.auto_check);
    assert_eq!(legacy.update.check_interval_hours, 6);
    assert_eq!(legacy.update.network_mode, "auto");
    assert_eq!(legacy.bootstrap.network_mode, "auto");

    for bad_toml in [
        "[update]\ncheck_interval_hours = 0\n",
        "[update]\ncheck_interval_hours = 169\n",
        "[update]\nnetwork_mode = \"invalid\"\n",
        "[update]\nproxy_url = \"ftp://127.0.0.1:8080\"\n",
        "[update]\nproxy_url = \"http://127.0.0.1:0\"\n",
        "[update]\ndismissed_version = \"v0.8.0;rm\"\n",
        "[bootstrap]\nnetwork_mode = \"bad\"\n",
        "[bootstrap]\nproxy_url = \"not-a-url\"\n",
    ] {
        let s = parse(bad_toml).unwrap();
        let err = s.validate(dir.path()).unwrap_err();
        assert_eq!(err.code, "CONFIG_INVALID", "for {bad_toml}");
    }

    assert_eq!(
        redact_proxy_url("http://user:secret-pass@127.0.0.1:7890"),
        "http://***@127.0.0.1:7890"
    );
    assert_eq!(
        redact_proxy_url("socks5h://127.0.0.1:7990"),
        "socks5h://127.0.0.1:7990"
    );

    // UpdateSettings preserves comments and GetSettings redacts credentials in proxy_url.
    let raw_cfg = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    fs::write(
        dir.path().join("config.toml"),
        format!("# keep-comment\n{raw_cfg}"),
    )
    .unwrap();
    let updated = editing_document(
        dir.path(),
        "update.proxy_url",
        &json!("http://alice:hunter2@127.0.0.1:8888"),
    )
    .unwrap();
    assert!(updated.contains("# keep-comment"));
    fs::write(dir.path().join("config.toml"), updated).unwrap();
    let boot_updated = editing_document(
        dir.path(),
        "bootstrap.proxy_url",
        &json!("socks5://bob:s3cr3t@127.0.0.1:8889"),
    )
    .unwrap();
    fs::write(dir.path().join("config.toml"), boot_updated).unwrap();

    let got = execute_action(dir.path(), "GetSettings", json!({}));
    assert!(got.ok, "{:?}", got.error);
    let dumped = serde_json::to_string(&got.data.unwrap()).unwrap();
    assert!(!dumped.contains("hunter2"), "secret leaked in GetSettings");
    assert!(!dumped.contains("s3cr3t"), "secret leaked in GetSettings");
    assert!(dumped.contains("http://***@127.0.0.1:8888"));
    assert!(dumped.contains("socks5://***@127.0.0.1:8889"));
}

#[test]
fn semver_parsing_and_comparison_follow_semver2() {
    assert!(parse_semver("v0.8.0").is_some());
    assert!(parse_semver("0.8.0-rc.1+build.42").is_some());
    assert!(parse_semver("v01.2.3").is_none());
    assert!(parse_semver("0.8").is_none());
    assert!(parse_semver("0.8.0-").is_none());
    assert!(parse_semver("not-semver").is_none());

    assert_eq!(is_newer_version("v0.8.0", "0.7.4"), Some(true));
    assert_eq!(is_newer_version("0.8.0", "v0.8.0"), Some(false));
    assert_eq!(is_newer_version("0.7.3", "0.7.4"), Some(false));
    assert_eq!(is_newer_version("0.8.0", "0.8.0-rc.1"), Some(true));
    assert_eq!(is_newer_version("0.8.0-rc.2", "0.8.0-rc.1"), Some(true));
    assert_eq!(is_newer_version("0.8.0-alpha.1", "0.8.0-alpha"), Some(true));
    assert_eq!(is_newer_version("0.8.0-1", "0.8.0-alpha"), Some(false));
    assert_eq!(
        is_newer_version("0.8.0+build.2", "0.8.0+build.1"),
        Some(false)
    );
    assert!(parse_semver(&current_app_version()).is_some());
}

#[test]
fn github_release_parser_guards_html_url_and_truncates_utf8_notes() {
    let valid_body = json!({
        "tag_name": "v0.8.0",
        "name": "Release v0.8.0",
        "html_url": "https://github.com/grshlogan/antigravity-grsh-launcher/releases/tag/v0.8.0",
        "published_at": "2026-12-22T00:00:00Z",
        "body": "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899  launcher.exe\n更新说明。",
        "assets": [
            {
                "name": "launcher.exe",
                "size": 1024,
                "browser_download_url": "https://github.com/grshlogan/antigravity-grsh-launcher/releases/download/v0.8.0/launcher.exe",
                "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            },
            {
                "name": "evil.exe",
                "size": 1024,
                "browser_download_url": "https://evil.example/evil.exe"
            }
        ]
    });
    let parsed =
        parse_github_release(&serde_json::to_vec(&valid_body).unwrap(), "0.7.4", "").unwrap();
    assert_eq!(parsed.latest_version, "0.8.0");
    assert!(parsed.update_available);
    assert!(!parsed.dismissed);
    assert_eq!(parsed.assets.len(), 1);
    assert_eq!(
        parsed.assets[0].sha256.as_deref(),
        Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
    );

    // Spoofed html_url must be rejected.
    for bad_url in [
        "https://evil.example/grshlogan/antigravity-grsh-launcher/releases/tag/v0.8.0",
        "http://github.com/grshlogan/antigravity-grsh-launcher/releases/tag/v0.8.0",
    ] {
        let mut spoofed = valid_body.clone();
        spoofed["html_url"] = json!(bad_url);
        let err =
            parse_github_release(&serde_json::to_vec(&spoofed).unwrap(), "0.7.4", "").unwrap_err();
        assert_eq!(err.code, "UPDATE_RESPONSE_INVALID");
    }

    // Release notes > 64 KiB with multi-byte UTF-8 characters truncate cleanly.
    let huge_notes = "中文说明".repeat(8000); // > 96 KiB
    let mut big = valid_body.clone();
    big["body"] = json!(huge_notes);
    let parsed_big =
        parse_github_release(&serde_json::to_vec(&big).unwrap(), "0.7.4", "v0.8.0").unwrap();
    assert!(parsed_big.release_notes_truncated);
    assert!(parsed_big.release_notes.len() <= 65_536);
    assert!(parsed_big.dismissed);
}

#[test]
fn update_state_and_dismiss_round_trip() {
    let dir = init_project();
    let initial = execute_action(dir.path(), "GetUpdateState", json!({}));
    assert!(initial.ok, "{:?}", initial.error);
    let init_data = initial.data.unwrap();
    assert_eq!(init_data["repo"], "grshlogan/antigravity-grsh-launcher");
    assert_eq!(init_data["update_available"], false);

    let dismissed = execute_action(
        dir.path(),
        "DismissUpdateVersion",
        json!({"version": "v0.8.0"}),
    );
    assert!(dismissed.ok, "{:?}", dismissed.error);
    assert_eq!(dismissed.data.unwrap()["dismissed_version"], "v0.8.0");
    assert_eq!(
        load(dir.path()).unwrap().settings.update.dismissed_version,
        "v0.8.0"
    );

    let after = execute_action(dir.path(), "GetUpdateState", json!({}));
    assert!(after.ok, "{:?}", after.error);
    assert_eq!(after.data.unwrap()["dismissed_version"], "v0.8.0");
}

#[test]
fn host_allowlist_blocks_mirrors_and_insecure_schemes() {
    for ok_url in [
        "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.34/mihomo-windows-amd64-v1.19.34.zip",
        "https://objects.githubusercontent.com/some/asset",
        "https://release-assets.githubusercontent.com/some/asset",
        "https://nodejs.org/dist/v24.22.0/win-x64/node.exe",
        "https://download.mozilla.org/?product=firefox-latest-ssl&os=win64&lang=en-US",
        "https://archive.mozilla.org/pub/firefox/releases/",
    ] {
        assert!(
            validate_official_https_url(ok_url).is_ok(),
            "should allow {ok_url}"
        );
    }
    for bad_url in [
        "https://ghfast.top/https://github.com/MetaCubeX/mihomo/releases/latest",
        "https://ghproxy.com/https://github.com/foo/bar",
        "http://nodejs.org/dist/v24.22.0/win-x64/node.exe",
        "https://evil-github.com/MetaCubeX/mihomo/releases",
        "https://github.com.evil.example/file.zip",
        "https://user:pass@github.com/file.zip",
        "https://github.com:8443/file.zip",
    ] {
        let err = validate_official_https_url(bad_url).unwrap_err();
        assert_eq!(err.code, "BOOTSTRAP_HOST_BLOCKED", "for {bad_url}");
    }
}

#[test]
fn zip_prevalidator_accepts_clean_and_blocks_all_attacks() {
    let dir = tempfile::tempdir().unwrap();

    let clean = dir.path().join("clean.zip");
    write_zip(&clean, &[ZipEntrySpec::file("version.dll", b"mock-dll")]);
    let info = prevalidate_zip(&clean).unwrap();
    assert_eq!(info.entry_count, 1);
    assert_eq!(info.entries, vec!["version.dll"]);

    // Zip-Slip, absolute POSIX/Windows, drive letter, ADS, trailing dot.
    for bad_name in [
        "../evil.txt",
        "sub/../../evil.txt",
        "/etc/passwd",
        "\\Windows\\System32\\evil.dll",
        "C:\\evil.exe",
        "file.txt:ads",
        "dir/bad./file",
    ] {
        let p = dir.path().join("bad.zip");
        write_zip(&p, &[ZipEntrySpec::file(bad_name, b"x")]);
        let err = prevalidate_zip(&p).unwrap_err();
        assert_eq!(err.code, "ARCHIVE_UNSAFE", "name={bad_name}");
    }

    // Unix symlink entry (S_IFLNK = 0o120000).
    let sym = dir.path().join("symlink.zip");
    write_zip(
        &sym,
        &[ZipEntrySpec {
            name: "link".into(),
            data: b"target".to_vec(),
            external_attrs: 0o120777 << 16,
            version_made_by: (3 << 8) | 20,
            declared_uncompressed_override: None,
        }],
    );
    assert_eq!(prevalidate_zip(&sym).unwrap_err().code, "ARCHIVE_UNSAFE");

    // Entry count limit (4097 entries).
    let many_entries: Vec<_> = (0..=MAX_ZIP_ENTRIES)
        .map(|i| ZipEntrySpec::file(&format!("f{i}.txt"), b""))
        .collect();
    let many = dir.path().join("many.zip");
    write_zip(&many, &many_entries);
    assert_eq!(prevalidate_zip(&many).unwrap_err().code, "ARCHIVE_UNSAFE");

    // Uncompressed size > 1 GiB.
    let huge = dir.path().join("huge.zip");
    write_zip(
        &huge,
        &[ZipEntrySpec {
            name: "bomb.bin".into(),
            data: b"tiny".to_vec(),
            external_attrs: 0,
            version_made_by: (3 << 8) | 20,
            declared_uncompressed_override: Some((MAX_ZIP_UNCOMPRESSED_BYTES + 1) as u32),
        }],
    );
    assert_eq!(prevalidate_zip(&huge).unwrap_err().code, "ARCHIVE_UNSAFE");
}

#[test]
fn checksum_verification_deletes_part_and_handles_unavailable() {
    let dir = init_project();
    let part = dir.path().join("data/state/downloads/node.part");
    fs::create_dir_all(part.parent().unwrap()).unwrap();
    fs::write(&part, b"corrupted-payload").unwrap();

    let wrong = "0".repeat(64);
    let err = verify_part_sha256_or_delete(&part, &wrong).unwrap_err();
    assert_eq!(err.code, "CHECKSUM_MISMATCH");
    assert!(!part.exists(), ".part file must be deleted on mismatch");

    let expected_hash = hash_bytes(b"good-payload");
    fs::write(&part, b"good-payload").unwrap();
    assert_eq!(
        verify_part_sha256_or_delete(&part, &expected_hash).unwrap(),
        expected_hash
    );

    let checksums = format!(
        "{expected_hash}  win-x64/node.exe\n{}  other.zip\n",
        "1".repeat(64)
    );
    assert_eq!(
        parse_checksum_for_asset(&checksums, "node.exe").as_deref(),
        Some(expected_hash.as_str())
    );

    let manifest = load_manifest(dir.path()).unwrap();
    let proxy_hook = manifest
        .components
        .iter()
        .find(|c| c.id == "proxy-hook")
        .unwrap();
    assert_eq!(
        resolve_expected_archive_sha256(proxy_hook, None)
            .unwrap_err()
            .code,
        "CHECKSUM_UNAVAILABLE"
    );
}

#[test]
fn import_get_and_verify_runtime_components_end_to_end() {
    let dir = init_project();
    let src_dir = tempfile::tempdir().unwrap();

    // 1. Fresh state lists all 7 components and not ready for launch.
    let initial = execute_action(dir.path(), "GetRuntimeComponents", json!({}));
    assert!(initial.ok, "{:?}", initial.error);
    let init_data = initial.data.unwrap();
    assert_eq!(init_data["components"].as_array().unwrap().len(), 7);
    assert_eq!(init_data["ready_for_launch"], false);

    // 2. Import mock node.exe (source file remains untouched).
    let mock_node = src_dir.path().join("node.exe");
    fs::write(&mock_node, b"mock-node-binary").unwrap();
    let imported_node = execute_action(
        dir.path(),
        "ImportRuntimeComponent",
        json!({"id": "node", "source_path": mock_node.to_string_lossy()}),
    );
    assert!(imported_node.ok, "{:?}", imported_node.error);
    let node_data = imported_node.data.unwrap();
    assert_eq!(node_data["installed"], true);
    assert_eq!(node_data["checksum_matched"], false);
    assert!(node_data["warnings"].as_array().unwrap().len() == 1);
    assert!(mock_node.is_file(), "external source must never be deleted");
    assert!(dir.path().join("runtime/bin/node.exe").is_file());

    // 3. Firefox import blocked while modules.firefox = false, succeeds once enabled and injects policies.json.
    let mock_ff_dir = src_dir.path().join("ff-bundle");
    fs::create_dir_all(&mock_ff_dir).unwrap();
    fs::write(mock_ff_dir.join("firefox.exe"), b"mock-firefox").unwrap();
    let ff_blocked = execute_action(
        dir.path(),
        "ImportRuntimeComponent",
        json!({"id": "firefox", "source_path": mock_ff_dir.to_string_lossy()}),
    );
    assert!(!ff_blocked.ok);
    assert_eq!(ff_blocked.error.unwrap().code, "MODULE_DISABLED");

    let en = execute_action(
        dir.path(),
        "UpdateSettings",
        json!({"key": "modules.firefox", "value": true}),
    );
    assert!(en.ok, "{:?}", en.error);
    let ff_ok = execute_action(
        dir.path(),
        "ImportRuntimeComponent",
        json!({"id": "firefox", "source_path": mock_ff_dir.to_string_lossy()}),
    );
    assert!(ff_ok.ok, "{:?}", ff_ok.error);
    let policy_path = dir
        .path()
        .join("runtime/firefox/distribution/policies.json");
    assert!(policy_path.is_file(), "policies.json must be auto-injected");
    let policy: serde_json::Value =
        serde_json::from_slice(&fs::read(&policy_path).unwrap()).unwrap();
    assert_eq!(policy["policies"]["Proxy"]["SOCKSProxy"], "127.0.0.1:7990");
    assert_eq!(
        policy["policies"]["Preferences"]["network.proxy.failover_direct"]["Value"],
        false
    );

    // 4. Import mock proxy-hook zip -> deploys version.dll + config.json + proxy-config.json with proxy.app_port (7991).
    let hook_zip = src_dir
        .path()
        .join("antigravity-proxy-ide-lite-v2.6.23.zip");
    write_zip(
        &hook_zip,
        &[ZipEntrySpec::file("version.dll", b"mock-version-dll")],
    );
    let hook_ok = execute_action(
        dir.path(),
        "ImportRuntimeComponent",
        json!({"id": "proxy-hook", "source_path": hook_zip.to_string_lossy()}),
    );
    assert!(hook_ok.ok, "{:?}", hook_ok.error);
    assert!(
        dir.path()
            .join("runtime/components/proxy/v2.6.23-ide-lite/version.dll")
            .is_file()
    );
    assert!(dir.path().join("runtime/app/version.dll").is_file());
    let app_cfg: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join("runtime/app/config.json")).unwrap())
            .unwrap();
    assert_eq!(app_cfg["proxy"]["port"], 7991);
    assert_eq!(app_cfg["proxy"]["type"], "socks5");
    let slot_cfg: serde_json::Value = serde_json::from_slice(
        &fs::read(
            dir.path()
                .join("runtime/components/proxy/v2.6.23-ide-lite/proxy-config.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(slot_cfg["proxy"]["port"], 7991);

    // 5. Importing app directory after proxy-hook preserves version.dll and config.json.
    let mock_app_dir = src_dir.path().join("antigravity-app");
    fs::create_dir_all(&mock_app_dir).unwrap();
    fs::write(mock_app_dir.join("Antigravity.exe"), b"mock-app").unwrap();
    let app_ok = execute_action(
        dir.path(),
        "ImportRuntimeComponent",
        json!({"id": "app", "source_path": mock_app_dir.to_string_lossy()}),
    );
    assert!(app_ok.ok, "{:?}", app_ok.error);
    assert!(dir.path().join("runtime/app/Antigravity.exe").is_file());
    assert!(dir.path().join("runtime/app/version.dll").is_file());
    assert!(dir.path().join("runtime/app/config.json").is_file());

    // 6. VerifyRuntimeComponents reports clean firefox & hook, and detects tampered policies.json.
    let verified = execute_action(
        dir.path(),
        "VerifyRuntimeComponents",
        json!({"id": "firefox"}),
    );
    assert!(verified.ok, "{:?}", verified.error);
    assert_eq!(
        verified.data.unwrap()["components"][0]["status"],
        "installed"
    );

    fs::write(&policy_path, b"{\"policies\":{}}").unwrap();
    let tampered = execute_action(
        dir.path(),
        "VerifyRuntimeComponents",
        json!({"id": "firefox"}),
    );
    assert!(tampered.ok, "{:?}", tampered.error);
    let t_data = tampered.data.unwrap();
    assert_eq!(t_data["components"][0]["status"], "policy_invalid");
    assert_eq!(t_data["issues"][0]["code"], "FIREFOX_POLICY");

    // 7. InstallRuntimeComponent rejects guided_import_only app.
    let import_only = execute_action(dir.path(), "InstallRuntimeComponent", json!({"id": "app"}));
    assert!(!import_only.ok);
    assert_eq!(import_only.error.unwrap().code, "BOOTSTRAP_IMPORT_ONLY");
}

#[test]
fn f01_self_import_guard_blocks_same_slot_nested_file_and_parent_root() {
    let dir = init_project();
    execute_action(
        dir.path(),
        "UpdateSettings",
        json!({"key": "modules.firefox", "value": true}),
    );
    let ff_dir = dir.path().join("runtime/firefox");
    fs::create_dir_all(&ff_dir).unwrap();
    let ff_exe = ff_dir.join("firefox.exe");
    fs::write(&ff_exe, b"live-firefox").unwrap();

    for src in [&ff_dir, &ff_exe, dir.path()] {
        let resp = execute_action(
            dir.path(),
            "ImportRuntimeComponent",
            json!({"id": "firefox", "source_path": src.to_string_lossy()}),
        );
        assert!(!resp.ok, "self-import should fail for {}", src.display());
        assert_eq!(
            resp.error.unwrap().code,
            "IMPORT_SOURCE_INVALID",
            "for {}",
            src.display()
        );
    }

    let bin_dir = dir.path().join("runtime/bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let node_exe = bin_dir.join("node.exe");
    fs::write(&node_exe, b"live-node").unwrap();
    let node_resp = execute_action(
        dir.path(),
        "ImportRuntimeComponent",
        json!({"id": "node", "source_path": node_exe.to_string_lossy()}),
    );
    assert!(!node_resp.ok);
    assert_eq!(node_resp.error.unwrap().code, "IMPORT_SOURCE_INVALID");
    assert_eq!(fs::read(&node_exe).unwrap(), b"live-node");
}

#[test]
fn f02_manifest_can_download_contract_matches_backend_for_all_7_items() {
    let dir = init_project();
    execute_action(
        dir.path(),
        "UpdateSettings",
        json!({"key": "modules.firefox", "value": true}),
    );
    let resp = execute_action(dir.path(), "GetRuntimeComponents", json!({}));
    assert!(resp.ok, "{:?}", resp.error);
    let components = resp.data.unwrap()["components"].as_array().unwrap().clone();
    assert_eq!(components.len(), 7);
    for comp in &components {
        let id = comp["id"].as_str().unwrap();
        let can_dl = comp["can_download"].as_bool().unwrap();
        match id {
            "mihomo" | "node" => assert!(can_dl, "{id} should be downloadable"),
            "proxy-hook" | "langpack" | "firefox" | "app" | "cli" => {
                assert!(!can_dl, "{id} should be guided_import_only");
                let r = execute_action(dir.path(), "InstallRuntimeComponent", json!({"id": id}));
                assert!(!r.ok, "{id} install should fail as import-only");
                assert_eq!(
                    r.error.unwrap().code,
                    "BOOTSTRAP_IMPORT_ONLY",
                    "{id} must not return CHECKSUM_UNAVAILABLE"
                );
            }
            other => panic!("unexpected component {other}"),
        }
    }
}

#[test]
fn f05_effective_redirect_url_validation_deletes_part_on_block() {
    let dir = init_project();
    let part = dir.path().join("data/state/downloads/mihomo.part");
    fs::create_dir_all(part.parent().unwrap()).unwrap();
    fs::write(&part, b"partial-bytes").unwrap();

    assert!(
        validate_effective_download_url("https://objects.githubusercontent.com/asset.zip", None)
            .is_ok()
    );
    let err = validate_effective_download_url("https://evil.example/payload.zip", Some(&part))
        .unwrap_err();
    assert_eq!(err.code, "BOOTSTRAP_HOST_BLOCKED");
    assert!(
        !part.exists(),
        ".part file must be deleted on blocked redirect"
    );

    fs::write(&part, b"partial-bytes").unwrap();
    let err_http =
        validate_effective_download_url("http://github.com/asset.zip", Some(&part)).unwrap_err();
    assert_eq!(err_http.code, "BOOTSTRAP_HOST_BLOCKED");
    assert!(!part.exists());
}

#[test]
fn f08_legacy_layout_paths_reported_as_ready_in_get_runtime_components() {
    let dir = init_project();
    let cfg_path = dir.path().join("config.toml");
    let updates = [
        ("paths.mihomo", "bin/mihomo.exe"),
        ("paths.node", "bin/node.exe"),
        ("paths.app", "app/Antigravity.exe"),
    ];
    for (k, v) in updates {
        let rel = dir.path().join(v);
        fs::create_dir_all(rel.parent().unwrap()).unwrap();
        fs::write(&rel, b"legacy-bin").unwrap();
        let next = editing_document(dir.path(), k, &json!(v)).unwrap();
        fs::write(&cfg_path, next).unwrap();
    }
    fs::write(dir.path().join("app/version.dll"), b"legacy-dll").unwrap();
    fs::write(
        dir.path().join("app/config.json"),
        serde_json::to_vec(&json!({"proxy":{"type":"socks5","host":"127.0.0.1","port":7991}}))
            .unwrap(),
    )
    .unwrap();

    let resp = execute_action(dir.path(), "GetRuntimeComponents", json!({}));
    assert!(resp.ok, "{:?}", resp.error);
    let data = resp.data.unwrap();
    assert_eq!(data["ready_for_launch"], true, "{data}");
    assert_eq!(data["missing_required"], json!([]));
}

#[test]
fn f10_cp437_zip_names_zip64_comp_size_and_proxy_password_with_at_redaction() {
    let dir = tempfile::tempdir().unwrap();

    // Build a raw non-UTF-8 CP437 entry ("caf\x82.txt" -> "café.txt").
    let build_raw_name_zip =
        |name: &[u8], gp_flags: u16, comp_size_override: Option<u32>, extra: &[u8]| -> Vec<u8> {
            let mut out = Vec::new();
            let mut cd = Vec::new();
            let data = b"ok";
            let crc = crc32(data);
            let comp_u32 = comp_size_override.unwrap_or(data.len() as u32);
            let uncomp_u32 = data.len() as u32;
            out.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
            out.extend_from_slice(&20_u16.to_le_bytes());
            out.extend_from_slice(&gp_flags.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&comp_u32.to_le_bytes());
            out.extend_from_slice(&uncomp_u32.to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(name);
            out.extend_from_slice(data);

            cd.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
            cd.extend_from_slice(&((3_u16 << 8) | 20).to_le_bytes());
            cd.extend_from_slice(&20_u16.to_le_bytes());
            cd.extend_from_slice(&gp_flags.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&comp_u32.to_le_bytes());
            cd.extend_from_slice(&uncomp_u32.to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&(0o100644_u32 << 16).to_le_bytes());
            cd.extend_from_slice(&0_u32.to_le_bytes());
            cd.extend_from_slice(name);
            cd.extend_from_slice(extra);

            let cd_offset = out.len() as u32;
            let cd_size = cd.len() as u32;
            out.extend_from_slice(&cd);
            out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&1_u16.to_le_bytes());
            out.extend_from_slice(&1_u16.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out
        };

    let cp437_zip = dir.path().join("cp437.zip");
    fs::write(&cp437_zip, build_raw_name_zip(b"caf\x82.txt", 0, None, &[])).unwrap();
    let inspected = prevalidate_zip(&cp437_zip).unwrap();
    assert_eq!(inspected.entries, vec!["café.txt"]);

    // UTF-8 flag set with invalid bytes must fail closed.
    let bad_utf8 = dir.path().join("bad-utf8.zip");
    fs::write(
        &bad_utf8,
        build_raw_name_zip(b"caf\x82.txt", 0x0800, None, &[]),
    )
    .unwrap();
    assert_eq!(
        prevalidate_zip(&bad_utf8).unwrap_err().code,
        "ARCHIVE_UNSAFE"
    );

    // Control char in CP437 entry must fail closed.
    let ctrl = dir.path().join("ctrl.zip");
    fs::write(&ctrl, build_raw_name_zip(b"bad\x07\x82.txt", 0, None, &[])).unwrap();
    assert_eq!(prevalidate_zip(&ctrl).unwrap_err().code, "ARCHIVE_UNSAFE");

    // comp_size_32 == u32::MAX without ZIP64 extra field must fail closed.
    let z64_missing = dir.path().join("z64-missing.zip");
    fs::write(
        &z64_missing,
        build_raw_name_zip(b"ok.bin", 0, Some(u32::MAX), &[]),
    )
    .unwrap();
    assert_eq!(
        prevalidate_zip(&z64_missing).unwrap_err().code,
        "ARCHIVE_UNSAFE"
    );

    // Redact passwords containing '@' and invalid/missing schemes.
    assert_eq!(
        redact_proxy_url("http://alice:p@ss@word@127.0.0.1:7890"),
        "http://***@127.0.0.1:7890"
    );
    assert_eq!(
        redact_proxy_url("socks4://alice:MySecret@127.0.0.1:7890"),
        "socks4://***@127.0.0.1:7890"
    );
    assert_eq!(
        redact_proxy_url("alice:MySecret@127.0.0.1:7890"),
        "***@127.0.0.1:7890"
    );
}

#[test]
fn check_app_update_action_enforces_proxy_only_without_proxy() {
    let dir = init_project();
    let cfg = editing_document(dir.path(), "update.network_mode", &json!("proxy_only")).unwrap();
    fs::write(dir.path().join("config.toml"), cfg).unwrap();
    let resp = execute_action(
        dir.path(),
        "CheckAppUpdate",
        json!({"force": true, "current_version": "0.7.4"}),
    );
    assert!(!resp.ok);
    assert_eq!(resp.error.unwrap().code, "UPDATE_PROXY_REQUIRED");
}

#[test]
fn b06_pure_cli_mode_requires_only_mihomo_and_cli_and_blocks_start_app() {
    let dir = init_project();
    for (k, v) in [
        ("modules.app", json!(false)),
        ("modules.langpack", json!(false)),
    ] {
        let next = editing_document(dir.path(), k, &v).unwrap();
        fs::write(dir.path().join("config.toml"), next).unwrap();
    }
    let mihomo = dir.path().join("runtime/bin/mihomo.exe");
    let cli = dir.path().join("runtime/cli/agy.exe");
    fs::create_dir_all(mihomo.parent().unwrap()).unwrap();
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::write(&mihomo, b"mihomo").unwrap();
    fs::write(&cli, b"agy").unwrap();

    let comps = execute_action(dir.path(), "GetRuntimeComponents", json!({}));
    assert!(comps.ok, "{:?}", comps.error);
    let data = comps.data.unwrap();
    assert_eq!(data["ready_for_launch"], true, "{data}");
    assert_eq!(data["missing_required"], json!([]));

    let status = execute_action(dir.path(), "Status", json!({}));
    assert!(status.ok, "{:?}", status.error);
    let st = status.status.unwrap();
    assert_eq!(st["app_module_enabled"], false);
    assert_eq!(st["cli_ready"], true);

    let validated = execute_action(dir.path(), "ValidateSettings", json!({}));
    assert!(
        validated.ok,
        "pure CLI ValidateSettings must pass without app: {:?}",
        validated.error
    );

    let start_app = execute_action(dir.path(), "StartApp", json!({}));
    assert!(!start_app.ok);
    assert_eq!(start_app.error.unwrap().code, "MODULE_DISABLED");
}

#[test]
fn r02_n03_n07_n08_lfh_mismatch_import_only_wording_and_unbracketed_ipv6() {
    // R02-N03: LFH/CD filename mismatch must fail closed with ARCHIVE_UNSAFE.
    let dir = tempfile::tempdir().unwrap();
    let lfh_name = b"harmless.txt";
    let cd_name = b"evil_mismatch.txt";
    let data = b"ok";
    let crc = crc32(data);
    let mut zip = Vec::new();
    zip.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
    zip.extend_from_slice(&20_u16.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(&crc.to_le_bytes());
    zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
    zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
    zip.extend_from_slice(&(lfh_name.len() as u16).to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(lfh_name);
    zip.extend_from_slice(data);
    let cd_offset = zip.len() as u32;
    let mut cd = Vec::new();
    cd.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
    cd.extend_from_slice(&((3_u16 << 8) | 20).to_le_bytes());
    cd.extend_from_slice(&20_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&crc.to_le_bytes());
    cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
    cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
    cd.extend_from_slice(&(cd_name.len() as u16).to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&(0o100644_u32 << 16).to_le_bytes());
    cd.extend_from_slice(&0_u32.to_le_bytes());
    cd.extend_from_slice(cd_name);
    let cd_size = cd.len() as u32;
    zip.extend_from_slice(&cd);
    zip.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    zip.extend_from_slice(&1_u16.to_le_bytes());
    zip.extend_from_slice(&1_u16.to_le_bytes());
    zip.extend_from_slice(&cd_size.to_le_bytes());
    zip.extend_from_slice(&cd_offset.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes());
    let bad_zip = dir.path().join("lfh-mismatch.zip");
    fs::write(&bad_zip, zip).unwrap();
    assert_eq!(
        prevalidate_zip(&bad_zip).unwrap_err().code,
        "ARCHIVE_UNSAFE"
    );

    // R02-N07: open-source import-only component (langpack) must NOT say "闭源专有软件".
    let proj = init_project();
    let r_lp = execute_action(
        proj.path(),
        "InstallRuntimeComponent",
        json!({"id": "langpack"}),
    );
    assert!(!r_lp.ok);
    let lp_err = r_lp.error.unwrap();
    assert_eq!(lp_err.code, "BOOTSTRAP_IMPORT_ONLY");
    assert!(
        !lp_err.message.contains("专有许可程序"),
        "unexpected wording: {}",
        lp_err.message
    );
    let r_app = execute_action(proj.path(), "InstallRuntimeComponent", json!({"id": "app"}));
    assert!(!r_app.ok);
    let app_err = r_app.error.unwrap();
    assert_eq!(app_err.code, "BOOTSTRAP_IMPORT_ONLY");
    assert!(
        app_err.message.contains("专有许可程序"),
        "expected proprietary wording: {}",
        app_err.message
    );

    // R02-N08: unbracketed IPv6 colons must be rejected by valid_proxy_url.
    assert!(!ag_settings::valid_proxy_url("socks5://::1"));
    assert!(!ag_settings::valid_proxy_url("http://2001:db8::1:8080"));
    assert!(ag_settings::valid_proxy_url("socks5://[::1]:7991"));
}
