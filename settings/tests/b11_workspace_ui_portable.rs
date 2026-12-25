//! B11 integration tests: `[ui]` preference persistence + legacy `panel-theme.json` migration,
//! empty-folder cold-start `--init` / `InitializeWorkspace` + embedded script SHA-256 verification,
//! and portable host-shell home restoration + allowlist/denylist junction safety.

use ag_settings::{
    Settings,
    control::{ACTIONS, execute_action},
    hash_bytes, hash_file, load,
    portable_shell::{
        HostEnvSnapshot, SHELL_SENTINEL_END, SHELL_SENTINEL_START,
        build_portable_env_vars_with_host, sync_host_dir_links, sync_shell_host_home_profiles,
        validate_host_dir_links,
    },
    ui_prefs::DEFAULT_CONTEXT_CHART_CAP_TOKENS,
    workspace_init::{
        EMBEDDED_MANIFEST_REL, EMBEDDED_RUNTIME_SCRIPTS, InitWorkspaceOptions,
        check_init_target_safety, initialize_workspace,
    },
};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[test]
fn b11_ui_prefs_comment_preserving_save_partial_patch_and_legacy_theme_migration() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("proxy/runtime/state")).unwrap();
    fs::write(
        root.join("proxy/runtime/state/panel-theme.json"),
        r#"{"mode":"light"}"#,
    )
    .unwrap();

    // Legacy config.toml with no [ui] section, custom comments, and [gui] owned section.
    let initial_toml = "\
# top-level user comment
schema_version = 1

[paths]
mihomo = \"runtime/bin/mihomo.exe\"
firefox = \"runtime/firefox/firefox.exe\"
app = \"runtime/app/Antigravity.exe\"
cli = \"runtime/cli/agy.exe\"
node = \"runtime/bin/node.exe\"
runtime = \"data/state/proxy\"
state = \"data/state\"
logs = \"logs\"

[gui]
# gui comment must stay intact
custom_gui_key = \"keep-me\"
";
    fs::write(root.join("config.toml"), initial_toml).unwrap();

    // Legacy one-time read fallback migrates theme = "light".
    let loaded = load(root).unwrap();
    assert_eq!(loaded.settings.ui.theme, "light");
    assert_eq!(
        loaded.settings.ui.context_chart_cap_tokens,
        DEFAULT_CONTEXT_CHART_CAP_TOKENS
    );
    assert_eq!(loaded.settings.ui.sessions_range, "all");

    // Partial SaveUiPreferences must preserve comments, [gui], and trigger pending_restart = false.
    let res = execute_action(
        root,
        "SaveUiPreferences",
        json!({
            "theme": "dark",
            "protocol_filter": "udp",
            "window_width": 1280,
            "window_height": 800,
            "usage_range": "30d",
            "usage_account_id": "deleted-acct-ok",
            "sessions_detail_tab": "lifecycle",
            "collapsed_projects": ["proj-a", "proj-a", "proj-b"],
            "selected_calibration_formula": {
                "acc-1": "solo_window_calibrated",
                "stale-acc": "manual_reference"
            },
            "accounts_expand_snapshots": true
        }),
    );
    assert!(res.ok, "SaveUiPreferences failed: {:?}", res.error);
    let data = res.data.unwrap();
    assert_eq!(data["pending_restart"], false);
    assert_eq!(data["ui"]["theme"], "dark");
    assert_eq!(
        data["ui"]["collapsed_projects"],
        json!(["proj-a", "proj-b"])
    );

    let after_toml = fs::read_to_string(root.join("config.toml")).unwrap();
    assert!(after_toml.contains("# top-level user comment"));
    assert!(after_toml.contains("# gui comment must stay intact"));
    assert!(after_toml.contains("custom_gui_key = \"keep-me\""));

    // Explicit [ui].theme = "dark" overrides legacy panel-theme.json ("light").
    let reloaded = load(root).unwrap();
    assert_eq!(reloaded.settings.ui.theme, "dark");
    assert_eq!(reloaded.settings.ui.window_width, Some(1280));
    assert_eq!(reloaded.settings.ui.window_height, Some(800));
    assert_eq!(reloaded.settings.ui.usage_account_id, "deleted-acct-ok");

    // Second partial patch clearing window_width via null keeps window_height intact.
    let res2 = execute_action(
        root,
        "SaveUiPreferences",
        json!({ "window_width": null, "overview_expand_cache": true }),
    );
    assert!(res2.ok);
    let reloaded2 = load(root).unwrap();
    assert_eq!(reloaded2.settings.ui.window_width, None);
    assert_eq!(reloaded2.settings.ui.window_height, Some(800));
    assert!(reloaded2.settings.ui.overview_expand_cache);

    // Invalid enum or out-of-range value rejected cleanly.
    let bad = execute_action(root, "SaveUiPreferences", json!({ "theme": "neon" }));
    assert!(!bad.ok);
    assert_eq!(bad.error.unwrap().code, "CONFIG_INVALID");

    let bad_cap = execute_action(
        root,
        "SaveUiPreferences",
        json!({ "context_chart_cap_tokens": 100 }),
    );
    assert!(!bad_cap.ok);

    // Stale ref sanitizer drops deleted accounts gracefully.
    let mut ui = reloaded2.settings.ui.clone();
    let valid = HashSet::from(["acc-1".to_string()]);
    ui.sanitize_stale_refs(&valid);
    assert_eq!(ui.usage_account_id, "");
    assert_eq!(
        ui.selected_calibration_formula,
        BTreeMap::from([("acc-1".to_string(), "solo_window_calibrated".to_string())])
    );

    assert_eq!(ACTIONS.len(), 67);
    assert_eq!(ACTIONS[65], "SaveUiPreferences");
    assert_eq!(ACTIONS[66], "InitializeWorkspace");
}

#[test]
fn b11_empty_folder_cold_start_init_and_embedded_script_sha256_verification() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("fresh-launcher");
    fs::create_dir_all(&root).unwrap();

    // Execute via control Action BEFORE any config.toml exists.
    let init_res = execute_action(&root, "InitializeWorkspace", json!({}));
    assert!(
        init_res.ok,
        "InitializeWorkspace failed: {:?}",
        init_res.error
    );
    let data = init_res.data.unwrap();
    assert_eq!(data["created_config"], true);
    assert_eq!(data["verified_count"], EMBEDDED_RUNTIME_SCRIPTS.len());
    assert_eq!(data["extracted_scripts"].as_array().unwrap().len(), 17);

    // Verify every embedded script exists and matches SHA-256 verbatim.
    for script in EMBEDDED_RUNTIME_SCRIPTS {
        let dest = root.join(script.rel_path);
        assert!(dest.is_file(), "missing script: {}", script.rel_path);
        assert_eq!(
            hash_file(&dest).unwrap(),
            hash_bytes(script.bytes),
            "hash mismatch for {}",
            script.rel_path
        );
    }

    // Verify manifest file exists and load() succeeds.
    let loaded = load(&root).unwrap();
    assert!(loaded.settings.portable.enabled);
    assert!(loaded.settings.portable.restore_shell_host_home);
    assert!(
        root.join(&loaded.settings.paths.state)
            .join(EMBEDDED_MANIFEST_REL)
            .is_file()
    );

    // Existing user-modified script must be preserved on re-run when overwrite_scripts=false.
    let custom_target = root.join("script/firewall.ps1");
    fs::write(&custom_target, "# user custom edit\n").unwrap();
    let rerun = initialize_workspace(&root, InitWorkspaceOptions::default()).unwrap();
    assert!(!rerun.created_config);
    assert!(
        rerun
            .skipped_scripts
            .contains(&"script/firewall.ps1".to_string())
    );
    assert_eq!(
        fs::read_to_string(&custom_target).unwrap(),
        "# user custom edit\n"
    );

    // Standard read-only actions succeed cleanly on freshly initialized empty workspace.
    assert!(execute_action(&root, "GetRuntimeComponents", json!({})).ok);
    assert!(execute_action(&root, "GetCliIntegration", json!({})).ok);
    assert!(execute_action(&root, "Status", json!({})).ok);
}

#[test]
fn b11_ag_cli_init_flag_works_on_empty_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("cli-init-empty");
    fs::create_dir_all(&root).unwrap();

    let exe = env!("CARGO_BIN_EXE_ag-cli");
    let out = Command::new(exe)
        .args(["--init", "--ag-root", &root.to_string_lossy()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ag-cli --init failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["created_config"], true);
    assert_eq!(parsed["verified_count"], EMBEDDED_RUNTIME_SCRIPTS.len());
    assert!(root.join("config.toml").is_file());
    assert!(root.join("script/langpack-host.mjs").is_file());
}

#[test]
fn b11_init_rejects_protected_and_non_empty_dirs() {
    assert_eq!(
        check_init_target_safety(Path::new(r"C:\"))
            .unwrap_err()
            .code,
        "INIT_UNSAFE_DIR"
    );
    for env_key in ["SystemRoot", "ProgramFiles", "USERPROFILE"] {
        if let Some(val) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
            let err = check_init_target_safety(Path::new(&val)).unwrap_err();
            assert_eq!(err.code, "INIT_UNSAFE_DIR", "env_key={env_key}");
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        for sub in ["Desktop", "Documents", "Downloads"] {
            let err = check_init_target_safety(&Path::new(&home).join(sub)).unwrap_err();
            assert_eq!(err.code, "INIT_UNSAFE_DIR", "sub={sub}");
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("unrelated-user-file.txt"), "hi").unwrap();
    let err = check_init_target_safety(tmp.path()).unwrap_err();
    assert_eq!(err.code, "INIT_DIR_NOT_EMPTY");
}

#[test]
fn b11_portable_env_vars_and_shell_sentinel_add_preserve_remove() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("portable-home");
    fs::create_dir_all(&home).unwrap();

    let mut settings = Settings::default();
    settings.portable.enabled = true;
    settings.portable.preserve_dev_toolchains = true;
    settings.portable.inherit_git_config = true;
    settings.portable.force_file_token_storage = true;

    let host = HostEnvSnapshot {
        userprofile: Some(PathBuf::from(r"C:\Users\DemoHost")),
        appdata: Some(PathBuf::from(r"C:\Users\DemoHost\AppData\Roaming")),
        localappdata: Some(PathBuf::from(r"C:\Users\DemoHost\AppData\Local")),
        cargo_home: Some(r"D:\Tools\.cargo".into()),
        rustup_home: None,
        npm_config_userconfig: None,
        npm_config_prefix: Some(r"D:\Tools\npm-global".into()),
        git_config_global: None,
    };
    let vars: BTreeMap<String, String> = build_portable_env_vars_with_host(&home, &settings, &host)
        .into_iter()
        .collect();
    assert_eq!(
        vars.get("AG_HOST_USERPROFILE").unwrap(),
        r"C:\Users\DemoHost"
    );
    assert_eq!(
        vars.get("AG_HOST_APPDATA").unwrap(),
        r"C:\Users\DemoHost\AppData\Roaming"
    );
    assert_eq!(
        vars.get("AG_HOST_LOCALAPPDATA").unwrap(),
        r"C:\Users\DemoHost\AppData\Local"
    );
    assert_eq!(
        vars.get("AG_PORTABLE_HOME").unwrap(),
        &home.to_string_lossy().into_owned()
    );
    assert_eq!(vars.get("CARGO_HOME").unwrap(), r"D:\Tools\.cargo");
    assert_eq!(
        vars.get("RUSTUP_HOME").unwrap(),
        r"C:\Users\DemoHost\.rustup"
    );
    assert_eq!(
        vars.get("NPM_CONFIG_USERCONFIG").unwrap(),
        r"C:\Users\DemoHost\.npmrc"
    );
    assert_eq!(
        vars.get("NPM_CONFIG_PREFIX").unwrap(),
        r"D:\Tools\npm-global"
    );
    assert_eq!(
        vars.get("GIT_CONFIG_GLOBAL").unwrap(),
        r"C:\Users\DemoHost\.gitconfig"
    );

    // Seed user content in PS7 profile and .bashrc.
    let ps7 = home.join("Documents/PowerShell/profile.ps1");
    fs::create_dir_all(ps7.parent().unwrap()).unwrap();
    fs::write(&ps7, "# my custom ps7 line\nSet-Alias ll Get-ChildItem\n").unwrap();
    let bashrc = home.join(".bashrc");
    fs::write(&bashrc, "# my bash alias\nalias gs='git status'\n").unwrap();

    // Enable twice -> idempotent sentinel blocks, user content intact.
    sync_shell_host_home_profiles(None, &home, true).unwrap();
    sync_shell_host_home_profiles(None, &home, true).unwrap();
    for rel in [
        "Documents/PowerShell/profile.ps1",
        "Documents/WindowsPowerShell/profile.ps1",
        ".bashrc",
        ".bash_profile",
    ] {
        let text = fs::read_to_string(home.join(rel)).unwrap();
        assert_eq!(text.matches(SHELL_SENTINEL_START).count(), 1, "{rel}");
        assert_eq!(text.matches(SHELL_SENTINEL_END).count(), 1, "{rel}");
    }
    let ps7_on = fs::read_to_string(&ps7).unwrap();
    assert!(ps7_on.contains("Set-Alias ll Get-ChildItem"));
    assert!(ps7_on.contains("(Get-PSProvider FileSystem).Home"));

    // Disable -> removes ONLY sentinel blocks; launcher-only files deleted; user lines preserved.
    sync_shell_host_home_profiles(None, &home, false).unwrap();
    let ps7_off = fs::read_to_string(&ps7).unwrap();
    assert!(!ps7_off.contains(SHELL_SENTINEL_START));
    assert!(ps7_off.contains("Set-Alias ll Get-ChildItem"));
    let bashrc_off = fs::read_to_string(&bashrc).unwrap();
    assert!(!bashrc_off.contains(SHELL_SENTINEL_START));
    assert!(bashrc_off.contains("alias gs='git status'"));
    assert!(
        !home
            .join("Documents/WindowsPowerShell/profile.ps1")
            .exists()
    );
    assert!(!home.join(".bash_profile").exists());
}

#[test]
fn b11_host_dir_links_denylist_and_unlink_only_cleanup() {
    for bad in [
        ".gemini",
        "AppData",
        "appdata",
        ".agy-desktop-host",
        "Desktop",
        "Documents",
        "Downloads",
        ".ssh",
        "../escape",
        "a/b",
        r"a\b",
        "C:foo",
        "..",
        ".",
        "CON",
        "",
    ] {
        assert!(
            validate_host_dir_links(&[bad.to_string()]).is_err(),
            "should reject {bad:?}"
        );
    }
    assert!(validate_host_dir_links(&[".my-tool".into()]).is_ok());

    #[cfg(windows)]
    {
        let tmp = tempfile::tempdir().unwrap();
        let host_profile = tmp.path().join("host-profile");
        let tool_dir = host_profile.join(".my-tool");
        fs::create_dir_all(&tool_dir).unwrap();
        let sentinel_file = tool_dir.join("keep-me.txt");
        fs::write(&sentinel_file, "host-data").unwrap();

        let home = tmp.path().join("portable-home");
        fs::create_dir_all(&home).unwrap();

        let warns =
            sync_host_dir_links(None, &home, &[".my-tool".into()], Some(&host_profile)).unwrap();
        assert!(warns.is_empty(), "unexpected warnings: {warns:?}");
        let link = home.join(".my-tool");
        assert!(link.join("keep-me.txt").is_file());

        // Removing ".my-tool" unlinks ONLY the junction; host target data must remain untouched!
        sync_host_dir_links(None, &home, &[], Some(&host_profile)).unwrap();
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read_to_string(&sentinel_file).unwrap(), "host-data");
    }
}
