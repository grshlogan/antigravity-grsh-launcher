//! Native transparent Windows console shim (`ag-cli.exe`).
//! Keeps standard CUI subsystem for full ConPTY / TTY / pipe / ACP compatibility.
//! 100% safe Rust; all Win32 console handling lives in `ag_settings::win32`.

use ag_settings::cli_shim::{self, CliAuthAction};
use std::io::IsTerminal;
use std::process::{Command, Stdio};

fn main() {
    let parsed = match cli_shim::parse_shim_args(std::env::args().skip(1)) {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("[INPUT_INVALID] {msg}\n{}", cli_shim::shim_usage());
            std::process::exit(2);
        }
    };

    if parsed.help {
        println!("{}", cli_shim::shim_usage());
        return;
    }

    if parsed.init {
        let target = match parsed.root_override {
            Some(explicit) => explicit,
            None => match std::env::current_dir() {
                Ok(dir) => dir,
                Err(err) => {
                    eprintln!("[INIT_UNSAFE_DIR] 无法读取当前目录：{err}");
                    std::process::exit(2);
                }
            },
        };
        let opts = ag_settings::workspace_init::InitWorkspaceOptions::default();
        match ag_settings::workspace_init::initialize_workspace(&target, opts) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
                );
                return;
            }
            Err(err) => {
                eprintln!("[{}] {}", err.code, err.message);
                std::process::exit(2);
            }
        }
    }

    let root = match cli_shim::resolve_launcher_root(parsed.root_override.as_deref(), None) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("[{}] {}", err.code, err.message);
            std::process::exit(2);
        }
    };

    if parsed.check {
        let report = cli_shim::check_cli_environment(&root, parsed.home_override.as_deref());
        let ok = report["ok"].as_bool().unwrap_or(false);
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string())
        );
        std::process::exit(if ok { 0 } else { 2 });
    }

    let stdin_is_tty = std::io::stdin().is_terminal();
    let plan = match cli_shim::prepare_cli_launch_with_options(
        &root,
        parsed.home_override.as_deref(),
        parsed.no_server,
        parsed.auto_start_proxy,
        parsed.allow_browser,
        stdin_is_tty,
        &parsed.forward_args,
    ) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("[{}] {}", err.code, err.message);
            std::process::exit(2);
        }
    };

    for w in &plan.warnings {
        eprintln!("[PORTABLE_SYNC_WARN] {w}");
    }

    #[cfg(windows)]
    if !cli_shim::ignore_console_ctrl_signals() {
        eprintln!("[CTRL_HANDLER_WARN] 无法注册控制台中断处理程序，Ctrl+C 行为可能受限。");
    }

    if let CliAuthAction::PreLoginThenRun { login_args } = &plan.auth_action {
        eprintln!(
            "[CLI_AUTH_GUARD] 检测到便携模式 CLI 尚未登录，已按默认授权码拦截策略启动授权码登录（可在设置中关闭或使用 --ag-allow-browser）。"
        );
        let mut login_cmd = Command::new(&plan.cli_exe);
        login_cmd
            .args(login_args)
            .envs(plan.env_vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        let login_status = match login_cmd.status() {
            Ok(s) => s,
            Err(err) => {
                eprintln!("[CLI_SPAWN_FAILED] 无法启动 agy.exe 授权码登录：{err}");
                std::process::exit(127);
            }
        };
        if !login_status.success() {
            std::process::exit(login_status.code().unwrap_or(1));
        }
    }

    let mut cmd = Command::new(&plan.cli_exe);
    cmd.args(&plan.child_args)
        .envs(plan.env_vars)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    let status = match cmd.status() {
        Ok(s) => s,
        Err(err) => {
            eprintln!("[CLI_SPAWN_FAILED] 无法启动 agy.exe：{err}");
            std::process::exit(127);
        }
    };

    std::process::exit(status.code().unwrap_or(1));
}
