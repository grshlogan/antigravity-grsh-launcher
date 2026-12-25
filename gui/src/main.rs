#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use ag_settings::ui_prefs::UiPreferences;
use antigravity_panel::{
    assets::PanelAssets,
    backend::{self, Action, Backend},
    elevation::InstanceLock,
    onboarding_view::{InitializedPanel, OnboardingView},
    panel::{ActionDispatcher, ControlPanelView},
    theme::install_panel_theme,
    ui_prefs_sync::{load_ui_preferences, theme_mode, window_sizes},
};
use gpui_kit::{
    App, AppContext as _, Bounds, Entity, Window, WindowBounds, WindowOptions, component::TitleBar,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

fn has_project_layout_dir(path: &Path) -> bool {
    path.join("runtime").is_dir()
        || path.join("data").is_dir()
        || path.join("script").is_dir()
        || path.join("proxy").is_dir()
        || path.join("bin").is_dir()
        || (path.join("config.toml").is_file() && path.join("config.example.toml").is_file())
}

fn is_configured_project_root(path: &Path) -> bool {
    let has_marker = path.join("config.toml").is_file() || path.join("proxy/config.yaml").is_file();
    has_marker && has_project_layout_dir(path)
}

fn is_skeleton_project_root(path: &Path) -> bool {
    path.join("config.example.toml").is_file() && has_project_layout_dir(path)
}

#[cfg(test)]
fn is_project_root(path: &Path) -> bool {
    is_configured_project_root(path) || is_skeleton_project_root(path)
}

fn select_project_root(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|path| is_configured_project_root(path))
        .or_else(|| {
            candidates
                .iter()
                .find(|path| is_skeleton_project_root(path))
        })
        .cloned()
}

fn find_root(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    let candidates: Vec<PathBuf> = if let Some(path) = explicit {
        vec![path]
    } else {
        let mut paths = Vec::new();
        if let Ok(executable) = std::env::current_exe() {
            paths.extend(executable.ancestors().skip(1).map(Path::to_path_buf));
        }
        if let Ok(cwd) = std::env::current_dir() {
            paths.push(cwd);
        }
        paths
    };
    select_project_root(&candidates)
        .ok_or_else(|| "未找到项目目录，请将控制台放在 Antigravity 项目根目录。".into())
}

fn panel_window_options(cx: &App, focus: bool, prefs: &UiPreferences) -> WindowOptions {
    let display = cx.primary_display();
    let screen = display
        .as_ref()
        .map(|display| display.visible_bounds().size);
    let (initial_size, min_size) = window_sizes(prefs, screen);
    let bounds = Bounds::centered(display.map(|display| display.id()), initial_size, cx);
    let mut options = TitleBar::window_options();
    options.focus = focus;
    options.window_bounds = Some(WindowBounds::Windowed(bounds));
    options.window_min_size = Some(min_size);
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some("Antigravity · 隔离网络控制台".into());
    }
    options
}

fn run_gui_with_startup_error(error_message: String) {
    gpui_kit::application()
        .with_assets(PanelAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            install_panel_theme(gpui_kit::component::ThemeMode::Dark, cx);
            let options = panel_window_options(cx, true, &UiPreferences::default());
            let message = error_message.clone();
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("Antigravity · 隔离网络控制台");
                cx.new(|cx| ControlPanelView::new_startup_error(message, window, cx))
            });
            cx.spawn(async move |cx| {
                if let Err(err) = opening.await {
                    eprintln!("无法打开控制面板窗口：{err}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
}

fn create_workspace_panel(
    workspace: InitializedPanel,
    mock_preview: bool,
    after_init: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ControlPanelView> {
    let InitializedPanel { root, lock, prefs } = workspace;
    if mock_preview {
        return cx.new(|cx| {
            let mut panel = ControlPanelView::new_mock_preview(root, window, cx);
            panel.set_instance_lock(lock);
            panel
        });
    }
    let (commands, events) = backend::spawn_worker(root.clone());
    let shutdown = commands.clone();
    let dispatcher: ActionDispatcher = Arc::new(move |action| {
        commands
            .send(action)
            .map_err(|_| "后台任务已结束，请重新打开面板。".into())
    });
    cx.on_app_quit(move |_| {
        let _ = shutdown.send(Action::Shutdown);
        async {}
    })
    .detach();
    cx.new(|cx| {
        let mut panel = ControlPanelView::new(Some(root), dispatcher, Some(events), window, cx);
        panel.set_instance_lock(lock);
        panel.initialize_ui_preferences(prefs, !after_init, window, cx);
        panel.start_background_tasks(window, cx);
        panel
    })
}

fn start_panel(root: PathBuf, focus: bool, mock_preview: bool) {
    // The view holds the file lock through normal close and the existing elevation flow.
    let lock = match InstanceLock::acquire(root.clone()) {
        Ok(lock) => lock,
        Err(error) => return run_gui_with_startup_error(error),
    };
    // Read before opening the window so saved size/theme are applied on the first frame.
    let prefs = if mock_preview {
        UiPreferences::default()
    } else {
        load_ui_preferences(&root)
    };
    let workspace = InitializedPanel {
        root,
        lock: Arc::clone(&lock),
        prefs,
    };
    gpui_kit::application()
        .with_assets(PanelAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            install_panel_theme(theme_mode(&workspace.prefs), cx);
            let options = panel_window_options(cx, focus, &workspace.prefs);
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                let view = create_workspace_panel(workspace, mock_preview, false, window, cx);
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |panel, cx| panel.handle_close_request(cx))
                        .unwrap_or(true)
                });
                view
            });
            cx.spawn(async move |cx| {
                if let Err(err) = opening.await {
                    eprintln!("无法打开控制面板窗口：{err}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    drop(lock);
}

fn onboarding_target(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    let target = explicit
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf))
        })
        .or_else(|| std::env::current_dir().ok())
        .ok_or("无法确定初始化的目标目录。")?;
    // Preserve the lexical path; do not resolve links before the backend safety check.
    std::path::absolute(target).map_err(|_| "无法确定初始化的目标目录。".into())
}

fn start_onboarding(target: PathBuf, focus: bool) {
    gpui_kit::application()
        .with_assets(PanelAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            install_panel_theme(gpui_kit::component::ThemeMode::Dark, cx);
            let options = panel_window_options(cx, focus, &UiPreferences::default());
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                let view = cx.new(|_| {
                    OnboardingView::new(target, |workspace, window, cx| {
                        create_workspace_panel(workspace, false, true, window, cx)
                    })
                });
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |view, cx| view.handle_close_request(cx))
                        .unwrap_or(true)
                });
                view
            });
            cx.spawn(async move |cx| {
                if let Err(err) = opening.await {
                    eprintln!("无法打开工作区初始化窗口：{err}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
}

enum CliOutcome {
    Ok,
    ActionFailed,
}

struct ParsedArgs {
    explicit_root: Option<PathBuf>,
    no_activate: bool,
    mock_preview: bool,
    rest: Vec<String>,
}

fn parse_cli_args(raw: Vec<std::ffi::OsString>) -> Result<ParsedArgs, String> {
    let mut explicit_root = None;
    let mut no_activate = false;
    let mut mock_preview = false;
    let mut rest = Vec::new();
    let mut idx = 0;
    while idx < raw.len() {
        if raw[idx] == "--root" {
            let Some(next) = raw.get(idx + 1) else {
                return Err("--root 缺少目录参数。".into());
            };
            explicit_root = Some(PathBuf::from(next));
            idx += 2;
        } else if raw[idx] == "--no-activate" {
            no_activate = true;
            idx += 1;
        } else if raw[idx] == "--mock-preview" {
            mock_preview = true;
            idx += 1;
        } else {
            rest.push(raw[idx].to_string_lossy().into_owned());
            idx += 1;
        }
    }
    Ok(ParsedArgs {
        explicit_root,
        no_activate,
        mock_preview,
        rest,
    })
}

fn run_native_cli_action(
    backend: &Backend,
    action: &str,
    payload: serde_json::Value,
) -> Result<CliOutcome, String> {
    let response = backend.execute_action(action, payload)?;
    let ok = response.ok;
    println!(
        "{}",
        serde_json::to_string_pretty(&response).map_err(|error| error.to_string())?
    );
    Ok(if ok {
        CliOutcome::Ok
    } else {
        CliOutcome::ActionFailed
    })
}

#[cfg(all(windows, not(debug_assertions)))]
#[allow(unsafe_code)]
mod console_attach {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const FILE_TYPE_UNKNOWN: u32 = 0;
    const INVALID_HANDLE_VALUE: isize = -1;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> isize;
        fn GetFileType(h_file: isize) -> u32;
    }

    fn has_valid_std_handle(kind: u32) -> bool {
        // SAFETY: Querying standard handle metadata with constant Win32 IDs only.
        unsafe {
            let handle = GetStdHandle(kind);
            handle != 0
                && handle != INVALID_HANDLE_VALUE
                && GetFileType(handle) != FILE_TYPE_UNKNOWN
        }
    }

    pub fn attach_parent_console_if_needed() {
        if !has_valid_std_handle(STD_OUTPUT_HANDLE) && !has_valid_std_handle(STD_ERROR_HANDLE) {
            // SAFETY: Best-effort attach to parent console; redirected handles are unaffected.
            let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
mod console_attach {
    pub fn attach_parent_console_if_needed() {}
}

fn cli_usage() -> &'static str {
    "用法：Antigravity-Control.exe [--root <目录>] [--status | --verify | --start-app | --start-firefox | --start-proxy | --start-hotspot | --stop-hotspot | --reset-hotspot | --stop-all | --action <Name> [JSON] | --help]"
}

fn execute() -> Result<CliOutcome, String> {
    let raw_args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let parsed = match parse_cli_args(raw_args) {
        Ok(parsed) => parsed,
        Err(err) => {
            console_attach::attach_parent_console_if_needed();
            return Err(err);
        }
    };
    let ParsedArgs {
        explicit_root,
        no_activate,
        mock_preview,
        rest: cmd_args,
    } = parsed;
    let Some(first) = cmd_args.first().map(String::as_str) else {
        match find_root(explicit_root.clone()) {
            Ok(root) => start_panel(root, !no_activate, mock_preview),
            Err(error) if mock_preview => return Err(error),
            Err(_) => start_onboarding(onboarding_target(explicit_root)?, !no_activate),
        }
        return Ok(CliOutcome::Ok);
    };

    console_attach::attach_parent_console_if_needed();
    if matches!(first, "--help" | "-h") {
        println!("{}", cli_usage());
        return Ok(CliOutcome::Ok);
    }

    let root = find_root(explicit_root)?;
    let backend = Backend::new(root)?;
    match first {
        "--status" | "--verify" => {
            let action = if first == "--verify" {
                Action::Verify
            } else {
                Action::Refresh
            };
            let status = backend.control(action.clone())?;
            let mut output = serde_json::json!({"status": status});
            if status.api_ready {
                let stats = backend.connections()?;
                output["monitor"] = serde_json::json!({
                    "upload_total": stats.upload_total,
                    "download_total": stats.download_total,
                    "connections": stats.connections.unwrap_or_default().len()
                });
            }
            if action == Action::Verify && status.listeners_ready {
                output["proxy_exit"] = backend.probe_exit()?.into();
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&output).map_err(|error| error.to_string())?
            );
            Ok(CliOutcome::Ok)
        }
        "--start-app" => run_native_cli_action(&backend, "StartApp", serde_json::json!({})),
        "--start-firefox" => run_native_cli_action(&backend, "StartFirefox", serde_json::json!({})),
        "--start-proxy" => run_native_cli_action(&backend, "StartProxy", serde_json::json!({})),
        "--start-hotspot" => run_native_cli_action(&backend, "StartHotspot", serde_json::json!({})),
        "--stop-hotspot" => run_native_cli_action(&backend, "StopHotspot", serde_json::json!({})),
        "--reset-hotspot" => run_native_cli_action(&backend, "ResetHotspot", serde_json::json!({})),
        "--stop-all" => run_native_cli_action(&backend, "StopAll", serde_json::json!({})),
        "--action" => {
            let Some(name) = cmd_args.get(1).map(String::as_str) else {
                return Err("--action 缺少动作名称，例如 --action Status。".into());
            };
            let payload = match cmd_args.get(2) {
                Some(raw_json) => serde_json::from_str::<serde_json::Value>(raw_json)
                    .map_err(|err| format!("--action JSON 参数无效：{err}"))?,
                None => serde_json::json!({}),
            };
            run_native_cli_action(&backend, name, payload)
        }
        other => Err(format!("未知命令行参数：{other}\n{}", cli_usage())),
    }
}

fn main() {
    match execute() {
        Ok(CliOutcome::Ok) => {}
        Ok(CliOutcome::ActionFailed) => std::process::exit(1),
        Err(error) => {
            eprintln!("{error}");
            if std::env::args_os().len() <= 1 {
                run_gui_with_startup_error(error);
            }
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_project_root_accepts_new_and_legacy_layouts_and_rejects_empty_dir() {
        let empty = tempfile::tempdir().unwrap();
        assert!(!is_project_root(empty.path()));

        let new_runtime = tempfile::tempdir().unwrap();
        std::fs::write(new_runtime.path().join("config.toml"), "").unwrap();
        std::fs::create_dir(new_runtime.path().join("runtime")).unwrap();
        assert!(is_project_root(new_runtime.path()));

        let new_example = tempfile::tempdir().unwrap();
        std::fs::write(new_example.path().join("config.example.toml"), "").unwrap();
        std::fs::create_dir(new_example.path().join("script")).unwrap();
        assert!(is_project_root(new_example.path()));

        let new_data = tempfile::tempdir().unwrap();
        std::fs::write(new_data.path().join("config.toml"), "").unwrap();
        std::fs::create_dir(new_data.path().join("data")).unwrap();
        assert!(is_project_root(new_data.path()));

        let legacy = tempfile::tempdir().unwrap();
        std::fs::create_dir(legacy.path().join("proxy")).unwrap();
        std::fs::write(legacy.path().join("proxy/config.yaml"), "").unwrap();
        assert!(is_project_root(legacy.path()));

        // Configured workspace (config.toml) must win over an earlier skeleton checkout.
        let candidates = vec![
            empty.path().to_path_buf(),
            new_example.path().to_path_buf(),
            new_data.path().to_path_buf(),
        ];
        assert_eq!(
            select_project_root(&candidates).as_deref(),
            Some(new_data.path())
        );
        // When only a skeleton exists, fallback still finds it.
        assert_eq!(
            select_project_root(&[new_example.path().to_path_buf()]).as_deref(),
            Some(new_example.path())
        );
    }
}
