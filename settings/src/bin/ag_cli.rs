//! Native transparent Windows console shim (`ag-cli.exe`).
//! Keeps standard CUI subsystem for full ConPTY / TTY / pipe / ACP compatibility.
//! 100% safe Rust; all Win32 console handling lives in `ag_settings::win32`.

use ag_settings::cli_shim;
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

    let plan = match cli_shim::prepare_cli_launch(
        &root,
        parsed.home_override.as_deref(),
        parsed.no_server,
        parsed.auto_start_proxy,
        &parsed.forward_args,
    ) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("[{}] {}", err.code, err.message);
            std::process::exit(2);
        }
    };

    if !cli_shim::ignore_console_ctrl_signals() {
        eprintln!("[CTRL_HANDLER_WARN] 无法注册控制台中断处理程序，Ctrl+C 行为可能受限。");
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
