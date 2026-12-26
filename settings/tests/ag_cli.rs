//! Integration tests for the native Windows console shim `ag-cli.exe` (`B06`).
#[cfg(windows)]
#[allow(dead_code)]
mod support;

use ag_settings::{Settings, cli_shim};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::OnceLock,
};

fn shim_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ag-cli"))
}

fn init_pure_cli_root() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    ag_settings::initialize(dir.path()).unwrap();
    let mut s = Settings::default();
    s.modules.app = false;
    s.modules.langpack = false;
    s.portable.enabled = true;
    s.portable.home_dir = "data/antigravity-home".into();
    s.portable.force_file_token_storage = true;
    fs::write(
        dir.path().join("config.toml"),
        toml::to_string_pretty(&s).unwrap(),
    )
    .unwrap();
    let cli_exe = dir.path().join("runtime/cli/agy.exe");
    fs::create_dir_all(cli_exe.parent().unwrap()).unwrap();
    fs::write(&cli_exe, b"mock-agy-binary").unwrap();
    dir
}

#[test]
fn shim_arg_parser_handles_prefix_flags_separator_and_verbatim_passthrough() {
    let parsed = cli_shim::parse_shim_args([
        "--ag-no-server".into(),
        "--ag-root".into(),
        "C:\\example root".into(),
        "--ag-home=D:\\custom-home".into(),
        "--ag-auto-start-proxy".into(),
        "chat".into(),
        "--ag-not-a-wrapper-flag".into(),
        "hello world".into(),
    ])
    .unwrap();
    assert!(parsed.no_server);
    assert!(parsed.auto_start_proxy);
    assert_eq!(
        parsed.root_override,
        Some(PathBuf::from("C:\\example root"))
    );
    assert_eq!(parsed.home_override, Some(PathBuf::from("D:\\custom-home")));
    assert_eq!(
        parsed.forward_args,
        vec!["chat", "--ag-not-a-wrapper-flag", "hello world"]
    );

    let sep = cli_shim::parse_shim_args([
        "--ag-check".into(),
        "--".into(),
        "--ag-help".into(),
        "usage".into(),
    ])
    .unwrap();
    assert!(sep.check);
    assert!(!sep.help);
    assert_eq!(sep.forward_args, vec!["--ag-help", "usage"]);

    assert!(cli_shim::parse_shim_args(["--ag-unknown".into()]).is_err());
    assert!(cli_shim::parse_shim_args(["--ag-root".into()]).is_err());
}

#[test]
fn shim_resolve_root_prefers_override_and_parent_of_bin() {
    let dir = init_pure_cli_root();
    let bin_exe = dir.path().join("bin/ag-cli.exe");
    fs::create_dir_all(bin_exe.parent().unwrap()).unwrap();
    let resolved = cli_shim::resolve_launcher_root(None, Some(&bin_exe)).unwrap();
    assert_eq!(
        ag_settings::absolute(&resolved, ".").unwrap(),
        ag_settings::absolute(dir.path(), ".").unwrap()
    );
}

#[test]
fn ag_cli_binary_help_check_and_fail_closed_when_proxy_down() {
    // 1. --ag-help exits 0 and prints usage.
    let help = Command::new(shim_bin())
        .arg("--ag-help")
        .output()
        .expect("run ag-cli --ag-help");
    assert_eq!(help.status.code(), Some(0));
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("--ag-no-server"));
    assert!(help_text.contains("--ag-auto-start-proxy"));

    // 2. --ag-check outputs sanitized JSON (never leaks token bytes) and exits non-zero when proxy is down.
    let dir = init_pure_cli_root();
    let token_path = dir
        .path()
        .join("data/antigravity-home/.gemini/antigravity-oauth-token-unified");
    fs::create_dir_all(token_path.parent().unwrap()).unwrap();
    fs::write(&token_path, b"TOKEN_SECRET_SENTINEL_MUST_NOT_LEAK").unwrap();

    let check = Command::new(shim_bin())
        .args(["--ag-root", &dir.path().to_string_lossy(), "--ag-check"])
        .output()
        .expect("run ag-cli --ag-check");
    assert_ne!(
        check.status.code(),
        Some(0),
        "--ag-check must exit non-zero when proxy core is stopped"
    );
    let check_stdout = String::from_utf8_lossy(&check.stdout);
    assert!(!check_stdout.contains("TOKEN_SECRET_SENTINEL_MUST_NOT_LEAK"));
    let parsed: Value =
        serde_json::from_str(check_stdout.trim()).expect("valid JSON from --ag-check");
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["settings_valid"], true);
    assert_eq!(parsed["cli_present"], true);
    assert_eq!(parsed["proxy_running"], false);
    assert_eq!(parsed["portable_enabled"], true);
    assert_eq!(parsed["cli_token_file_present"], true);
    assert_eq!(parsed["app_module_enabled"], false);
    assert_eq!(parsed["error_code"], "PROXY_REQUIRED");

    // 3. Normal launch MUST fail closed when managed proxy core is not running.
    let launch = Command::new(shim_bin())
        .args([
            "--ag-root",
            &dir.path().to_string_lossy(),
            "usage",
            "--json",
        ])
        .output()
        .expect("run ag-cli without proxy");
    assert_ne!(launch.status.code(), Some(0));
    let stderr_text = String::from_utf8_lossy(&launch.stderr);
    assert!(
        stderr_text.contains("PROXY_REQUIRED"),
        "stderr={stderr_text}"
    );
}

#[cfg(windows)]
fn fake_agy_exe() -> &'static PathBuf {
    static BIN: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    &BIN.get_or_init(|| {
        use std::os::windows::process::CommandExt;
        let dir = tempfile::Builder::new()
            .prefix("ag-cli-fake-agy-")
            .tempdir()
            .unwrap();
        let src = dir.path().join("fake_agy.rs");
        let exe = dir.path().join("fake_agy.exe");
        let code = r##"
use std::{env, io::Read};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let cwd = env::current_dir().unwrap().to_string_lossy().into_owned();
    let mut stdin_buf = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin_buf);
    let get = |k: &str| env::var(k).unwrap_or_default();
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r");
    let args_json = args.iter().map(|a| format!("\"{}\"", esc(a))).collect::<Vec<_>>().join(",");
    println!(
        "{{\"cwd\":\"{}\",\"args\":[{}],\"stdin\":\"{}\",\"http_proxy\":\"{}\",\"https_proxy\":\"{}\",\"all_proxy\":\"{}\",\"no_proxy\":\"{}\",\"disable_auto_update\":\"{}\",\"userprofile\":\"{}\",\"home\":\"{}\",\"appdata\":\"{}\",\"localappdata\":\"{}\",\"host_dir\":\"{}\",\"force_file\":\"{}\"}}",
        esc(&cwd),
        args_json,
        esc(&stdin_buf),
        esc(&get("HTTP_PROXY")),
        esc(&get("HTTPS_PROXY")),
        esc(&get("ALL_PROXY")),
        esc(&get("NO_PROXY")),
        esc(&get("AGY_CLI_DISABLE_AUTO_UPDATE")),
        esc(&get("USERPROFILE")),
        esc(&get("HOME")),
        esc(&get("APPDATA")),
        esc(&get("LOCALAPPDATA")),
        esc(&get("AGY_DESKTOP_HOST_DIR")),
        esc(&get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")),
    );
    std::process::exit(42);
}
"##;
        fs::write(&src, code).unwrap();
        let out = Command::new("rustc")
            .args(["--edition=2024"])
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .creation_flags(0x08000000)
            .output()
            .expect("compile fake_agy.exe");
        assert!(
            out.status.success(),
            "rustc fake_agy failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        (dir, exe)
    })
    .1
}

#[cfg(windows)]
fn norm_cmp_path(s: &str) -> String {
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    s.replace('/', "\\").to_ascii_lowercase()
}

#[cfg(windows)]
#[test]
fn ag_cli_live_proxy_forwards_cwd_stdin_args_env_and_exact_exit_code() {
    let f = support::Fixture::new();
    let root = f.root();
    f.ok(
        "UpdateSettings",
        json!({"key": "modules.app", "value": false}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "modules.langpack", "value": false}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "portable.enabled", "value": true}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "portable.home_dir", "value": "data/antigravity-home"}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "portable.force_file_token_storage", "value": true}),
    );

    let agy_dest = root.join("runtime/cli/agy.exe");
    fs::create_dir_all(agy_dest.parent().unwrap()).unwrap();
    fs::copy(fake_agy_exe(), &agy_dest).unwrap();

    f.ok("StartProxy", json!({}));
    let st = f.status();
    let app_port = st["proxy_ports"]["app_port"].as_u64().unwrap();
    let expected_proxy = format!("socks5://127.0.0.1:{app_port}");

    // 1. --ag-check must succeed with ok=true and proxy_running=true.
    let check = Command::new(shim_bin())
        .args(["--ag-root", &root.to_string_lossy(), "--ag-check"])
        .output()
        .expect("run ag-cli --ag-check with live proxy");
    assert_eq!(
        check.status.code(),
        Some(0),
        "stdout={}",
        String::from_utf8_lossy(&check.stdout)
    );
    let check_json: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check_json["ok"], true);
    assert_eq!(check_json["proxy_running"], true);
    assert_eq!(check_json["app_module_enabled"], false);

    // 2. Launch from an independent caller CWD with piped stdin and verbatim args after '--'.
    let caller_cwd = tempfile::tempdir().unwrap();
    let mut child = Command::new(shim_bin())
        .current_dir(caller_cwd.path())
        .args([
            "--ag-root",
            &root.to_string_lossy(),
            "--ag-no-server",
            "--",
            "--ag-literal",
            "arg space",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ag-cli with live proxy");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"pipe-payload\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    f.ok("StopProxy", json!({}));
    f.clean();

    assert_eq!(
        out.status.code(),
        Some(42),
        "must pass through child exit code 42; stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let captured: Value = serde_json::from_slice(&out.stdout).expect("captured JSON from fake_agy");
    assert_eq!(
        norm_cmp_path(captured["cwd"].as_str().unwrap()),
        norm_cmp_path(&caller_cwd.path().to_string_lossy())
    );
    assert_eq!(
        captured["args"],
        json!(["--no-server", "--ag-literal", "arg space"])
    );
    assert_eq!(captured["stdin"], "pipe-payload\n");
    assert_eq!(captured["http_proxy"], expected_proxy);
    assert_eq!(captured["https_proxy"], expected_proxy);
    assert_eq!(captured["all_proxy"], expected_proxy);
    assert_eq!(captured["no_proxy"], "");
    assert_eq!(captured["disable_auto_update"], "true");
    assert_eq!(captured["force_file"], "true");
    let expected_home = norm_cmp_path(
        &ag_settings::absolute(root, "data/antigravity-home")
            .unwrap()
            .to_string_lossy(),
    );
    assert_eq!(
        norm_cmp_path(captured["userprofile"].as_str().unwrap()),
        expected_home
    );
    assert_eq!(
        norm_cmp_path(captured["home"].as_str().unwrap()),
        expected_home
    );
    assert!(
        norm_cmp_path(captured["appdata"].as_str().unwrap())
            .ends_with(r"data\antigravity-home\appdata\roaming")
    );
    assert!(
        norm_cmp_path(captured["localappdata"].as_str().unwrap())
            .ends_with(r"data\antigravity-home\appdata\local")
    );
    assert!(
        norm_cmp_path(captured["host_dir"].as_str().unwrap())
            .ends_with(r"data\antigravity-home\.agy-desktop-host")
    );
}

#[cfg(windows)]
#[test]
fn ag_cli_rejects_ntfs_junction_ag_home_in_check_and_live_launch() {
    use std::os::windows::process::CommandExt;

    let f = support::Fixture::new();
    let root = f.root();
    f.ok(
        "UpdateSettings",
        json!({"key": "modules.app", "value": false}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "modules.langpack", "value": false}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "portable.enabled", "value": true}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "portable.home_dir", "value": "data/antigravity-home"}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "portable.force_file_token_storage", "value": true}),
    );

    let agy_dest = root.join("runtime/cli/agy.exe");
    fs::create_dir_all(agy_dest.parent().unwrap()).unwrap();
    fs::copy(fake_agy_exe(), &agy_dest).unwrap();

    let junc_base = tempfile::tempdir().unwrap();
    let junc_target = junc_base.path().join("junc-target");
    let junc_link = junc_base.path().join("junc-link");
    fs::create_dir_all(&junc_target).unwrap();

    let mklink = Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&junc_link)
        .arg(&junc_target)
        .creation_flags(0x08000000)
        .output()
        .expect("run cmd mklink /J");
    assert!(
        mklink.status.success(),
        "mklink /J failed: stdout={} stderr={}",
        String::from_utf8_lossy(&mklink.stdout),
        String::from_utf8_lossy(&mklink.stderr)
    );

    let nested_home = junc_link.join("nested-home");
    f.ok("StartProxy", json!({}));

    let run_check = |home_arg: &str, cwd: Option<&std::path::Path>| {
        let mut cmd = Command::new(shim_bin());
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        let out = cmd
            .args([
                "--ag-root",
                &root.to_string_lossy(),
                "--ag-home",
                home_arg,
                "--ag-check",
            ])
            .output()
            .expect("run ag-cli --ag-check with junction home");
        assert_ne!(
            out.status.code(),
            Some(0),
            "--ag-check must fail closed for junction home {home_arg}"
        );
        let parsed: Value =
            serde_json::from_slice(&out.stdout).expect("valid JSON from --ag-check");
        assert_eq!(parsed["ok"], false, "parsed={parsed}");
        assert_eq!(parsed["error_code"], "PATH_REPARSE", "parsed={parsed}");
    };

    run_check(&junc_link.to_string_lossy(), None);
    run_check(&nested_home.to_string_lossy(), None);
    run_check(r".\junc-link", Some(junc_base.path()));
    run_check(r".\junc-link\nested-home", Some(junc_base.path()));

    let run_launch = |home_arg: &str, cwd: Option<&std::path::Path>| {
        let mut cmd = Command::new(shim_bin());
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        let out = cmd
            .args([
                "--ag-root",
                &root.to_string_lossy(),
                "--ag-home",
                home_arg,
                "usage",
            ])
            .output()
            .expect("run ag-cli with junction home");
        assert_ne!(
            out.status.code(),
            Some(0),
            "launch must fail closed for junction home {home_arg}"
        );
        assert_ne!(
            out.status.code(),
            Some(42),
            "mock agy.exe must NOT be spawned for junction home {home_arg}"
        );
        let stderr_text = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr_text.contains("PATH_REPARSE"),
            "expected PATH_REPARSE in stderr for {home_arg}, got: {stderr_text}"
        );
    };

    run_launch(&junc_link.to_string_lossy(), None);
    run_launch(&nested_home.to_string_lossy(), None);
    run_launch(r".\junc-link", Some(junc_base.path()));

    f.ok("StopProxy", json!({}));
    f.clean();

    let entries: Vec<_> = fs::read_dir(&junc_target).unwrap().collect();
    assert!(
        entries.is_empty(),
        "junction target must remain completely empty, found: {entries:?}"
    );
}

#[test]
fn cli_auth_code_guard_rules_and_live_login_injection() {
    use ag_settings::cli_shim::{CliAuthAction, apply_auth_code_guard, parse_shim_args};

    // 1. Parser recognizes --ag-allow-browser prefix flag.
    let parsed = parse_shim_args(
        ["--ag-allow-browser", "login"]
            .into_iter()
            .map(String::from),
    )
    .unwrap();
    assert!(parsed.allow_browser);
    assert_eq!(parsed.forward_args, vec!["login"]);

    // 2. Default ON: `login` gets `--no-browser`, while `--status` / `--help` do not.
    let mut args = vec!["--no-server".into(), "login".into()];
    assert_eq!(
        apply_auth_code_guard(&mut args, true, false, true, false, false),
        CliAuthAction::RunDirect
    );
    assert_eq!(args, vec!["--no-server", "login", "--no-browser"]);

    let mut status_args = vec!["login".into(), "--status".into()];
    assert_eq!(
        apply_auth_code_guard(&mut status_args, true, false, true, false, false),
        CliAuthAction::RunDirect
    );
    assert_eq!(status_args, vec!["login", "--status"]);

    let mut help_args = vec!["login".into(), "--help".into()];
    assert_eq!(
        apply_auth_code_guard(&mut help_args, true, false, true, false, false),
        CliAuthAction::RunDirect
    );
    assert_eq!(help_args, vec!["login", "--help"]);

    // 3. Interactive portable unauthenticated launch triggers PreLoginThenRun.
    let mut interactive_args: Vec<String> = Vec::new();
    assert_eq!(
        apply_auth_code_guard(&mut interactive_args, true, false, true, false, true),
        CliAuthAction::PreLoginThenRun {
            login_args: vec!["--no-server".into(), "login".into(), "--no-browser".into(),],
        }
    );

    // 4. Signed-in or non-TTY or non-interactive (`usage --json` / `-p`) or disabled toggle runs directly.
    let mut signed_args: Vec<String> = Vec::new();
    assert_eq!(
        apply_auth_code_guard(&mut signed_args, true, false, true, true, true),
        CliAuthAction::RunDirect
    );
    let mut usage_args = vec!["usage".into(), "--json".into()];
    assert_eq!(
        apply_auth_code_guard(&mut usage_args, true, false, true, false, true),
        CliAuthAction::RunDirect
    );
    let mut disabled_login = vec!["login".into()];
    assert_eq!(
        apply_auth_code_guard(&mut disabled_login, false, false, true, false, true),
        CliAuthAction::RunDirect
    );
    assert_eq!(disabled_login, vec!["login"]);
    let mut allow_browser_login = vec!["login".into()];
    assert_eq!(
        apply_auth_code_guard(&mut allow_browser_login, true, true, true, false, true),
        CliAuthAction::RunDirect
    );
    assert_eq!(allow_browser_login, vec!["login"]);

    // 5. Live ag-cli.exe end-to-end check: default ON injects --no-browser; toggling setting OFF hot-applies.
    let f = support::Fixture::new();
    let root = f.root();
    f.ok(
        "UpdateSettings",
        json!({"key": "modules.app", "value": false}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "modules.langpack", "value": false}),
    );
    f.ok(
        "UpdateSettings",
        json!({"key": "portable.enabled", "value": true}),
    );
    let agy_dest = root.join("runtime/cli/agy.exe");
    fs::create_dir_all(agy_dest.parent().unwrap()).unwrap();
    fs::copy(fake_agy_exe(), &agy_dest).unwrap();
    f.ok("StartProxy", json!({}));

    let out_default = Command::new(shim_bin())
        .args(["--ag-root", &root.to_string_lossy(), "login"])
        .output()
        .expect("run ag-cli login default");
    assert_eq!(out_default.status.code(), Some(42));
    let cap_default: Value = serde_json::from_slice(&out_default.stdout).unwrap();
    assert_eq!(cap_default["args"], json!(["login", "--no-browser"]));

    let out_override = Command::new(shim_bin())
        .args([
            "--ag-root",
            &root.to_string_lossy(),
            "--ag-allow-browser",
            "login",
        ])
        .output()
        .expect("run ag-cli --ag-allow-browser login");
    assert_eq!(out_override.status.code(), Some(42));
    let cap_override: Value = serde_json::from_slice(&out_override.stdout).unwrap();
    assert_eq!(cap_override["args"], json!(["login"]));

    // Toggle portable.cli_force_auth_code = false while proxy stays running -> immediate effect.
    f.ok(
        "UpdateSettings",
        json!({"key": "portable.cli_force_auth_code", "value": false}),
    );
    let cli_info = f.ok("GetCliIntegration", json!({})).data.unwrap();
    assert_eq!(cli_info["cli_force_auth_code"], false);
    assert!(
        !cli_info["login_command"]
            .as_str()
            .unwrap()
            .contains("--no-browser")
    );

    let out_off = Command::new(shim_bin())
        .args(["--ag-root", &root.to_string_lossy(), "login"])
        .output()
        .expect("run ag-cli login when disabled");
    assert_eq!(out_off.status.code(), Some(42));
    let cap_off: Value = serde_json::from_slice(&out_off.stdout).unwrap();
    assert_eq!(cap_off["args"], json!(["login"]));

    f.ok("StopProxy", json!({}));
    f.clean();

    // 6. Verify portable_cli_token_file_present recognizes primary .gemini/antigravity-cli/antigravity-oauth-token-unified.
    let tmp_home = tempfile::tempdir().unwrap();
    assert!(!ag_settings::cli_shim::portable_cli_token_file_present(
        tmp_home.path()
    ));
    let cli_tok = tmp_home
        .path()
        .join(".gemini/antigravity-cli/antigravity-oauth-token-unified");
    fs::create_dir_all(cli_tok.parent().unwrap()).unwrap();
    fs::write(&cli_tok, b"{}").unwrap();
    assert!(ag_settings::cli_shim::portable_cli_token_file_present(
        tmp_home.path()
    ));
}

#[test]
fn r04_n03_check_cli_environment_preserves_distinct_path_invalid_reasons() {
    let dir = init_pure_cli_root();
    let empty = cli_shim::check_cli_environment(dir.path(), Some(std::path::Path::new("   ")));
    assert_eq!(empty["ok"], false);
    assert_eq!(empty["error_code"], "PATH_INVALID");
    let empty_msg = empty["error_message"].as_str().unwrap();

    let ctrl = cli_shim::check_cli_environment(dir.path(), Some(std::path::Path::new("bad\nhome")));
    assert_eq!(ctrl["ok"], false);
    assert_eq!(ctrl["error_code"], "PATH_INVALID");
    let ctrl_msg = ctrl["error_message"].as_str().unwrap();

    assert_ne!(
        empty_msg, ctrl_msg,
        "distinct PATH_INVALID causes must surface distinct messages"
    );
    assert!(empty_msg.contains("不能为空"), "empty_msg={empty_msg}");
    assert!(ctrl_msg.contains("控制字符"), "ctrl_msg={ctrl_msg}");
}
