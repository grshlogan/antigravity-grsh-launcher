//! Empty-folder startup. The backend owns all write and path-safety decisions.
use crate::{
    async_runtime::spawn_blocking, elevation::InstanceLock, panel::ControlPanelView,
    settings_state::SettingsTab, theme::PanelPalette, ui_prefs_sync::load_ui_preferences,
};
use ag_settings::ui_prefs::UiPreferences;
use gpui_kit::{
    App, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    component::{
        Disableable as _, TitleBar,
        button::{Button, ButtonVariants as _},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct InitializedPanel {
    pub root: PathBuf,
    pub lock: Arc<InstanceLock>,
    pub prefs: UiPreferences,
}

type OnReady = Box<dyn FnOnce(InitializedPanel, &mut Window, &mut App) -> Entity<ControlPanelView>>;

fn init_error_message(code: &str) -> &'static str {
    match code {
        "INIT_UNSAFE_DIR" => {
            "不能在磁盘根目录、系统目录或用户主目录等受保护位置初始化。请新建专用空文件夹，再将程序放入其中。"
        }
        "INIT_DIR_NOT_EMPTY" => {
            "目标目录包含其他文件。请将程序移到新的空文件夹后重试；不会覆盖已有脚本。"
        }
        "PATH_REPARSE" => "目标或上级目录经过符号链接或目录联接。请选择不经过链接的真实文件夹。",
        "CHECKSUM_MISMATCH" => "运行脚本完整性校验失败。请使用可信的发布包，并在专用空文件夹重试。",
        _ => "未能初始化工作区。请检查目录写入权限和可用空间后重试。",
    }
}

fn initialize(target: &Path) -> Result<InitializedPanel, String> {
    let reply = ag_settings::control::execute_action(
        target,
        "InitializeWorkspace",
        json!({"overwrite_scripts": false}),
    );
    if !reply.ok {
        return Err(init_error_message(reply.error.as_ref().map_or("", |err| &err.code)).into());
    }
    let root = target.to_path_buf();
    let lock = InstanceLock::acquire(root.clone())?;
    let prefs = load_ui_preferences(&root);
    Ok(InitializedPanel { root, lock, prefs })
}

pub struct OnboardingView {
    target: PathBuf,
    opening: bool,
    error: Option<String>,
    on_ready: Option<OnReady>,
    panel: Option<Entity<ControlPanelView>>,
}

impl OnboardingView {
    pub fn new(
        target: PathBuf,
        on_ready: impl FnOnce(InitializedPanel, &mut Window, &mut App) -> Entity<ControlPanelView>
        + 'static,
    ) -> Self {
        Self {
            target,
            opening: false,
            error: None,
            on_ready: Some(Box::new(on_ready)),
            panel: None,
        }
    }

    pub fn handle_close_request(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(panel) = &self.panel {
            panel.update(cx, |view, cx| view.handle_close_request(cx))
        } else {
            !self.opening
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening || self.on_ready.is_none() {
            return;
        }
        self.opening = true;
        self.error = None;
        cx.notify();
        let target = self.target.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result =
                spawn_blocking(cx.background_executor(), move || initialize(&target)).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.opening = false;
                match result {
                    Ok(workspace) => {
                        if let Some(on_ready) = view.on_ready.take() {
                            let panel = on_ready(workspace, window, cx);
                            panel.update(cx, |view, cx| {
                                view.goto_settings_tab(SettingsTab::Components, window, cx)
                            });
                            view.panel = Some(panel);
                        }
                    }
                    Err(error) => view.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{state::Page, theme::install_panel_theme};
    use gpui_kit::{
        AppContext as _, TestAppContext, WindowOptions, component::ThemeMode,
        test::TestWindowExt as _,
    };

    fn open(
        cx: &mut TestAppContext,
        target: PathBuf,
        on_ready: impl FnOnce(InitializedPanel, &mut Window, &mut App) -> Entity<ControlPanelView>
        + 'static,
    ) -> (gpui_kit::AnyWindowHandle, Entity<OnboardingView>) {
        let opening = cx.update(|cx| {
            gpui_kit::init(cx);
            install_panel_theme(ThemeMode::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| OnboardingView::new(target, on_ready))
            })
        });
        cx.run_until_parked();
        cx.foreground_executor.block_test(opening).unwrap()
    }

    #[gpui_kit::test]
    fn b12_onboarding_initializes_after_confirmation_and_opens_components(cx: &mut TestAppContext) {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().to_path_buf();
        let (handle, view) = open(cx, path.clone(), |workspace, window, cx| {
            cx.new(|cx| {
                let mut panel = ControlPanelView::new_with_settings(
                    None,
                    Arc::new(|_| Ok(())),
                    Arc::new(|_, _| Ok(json!({"ok": true, "data": {}}))),
                    None,
                    window,
                    cx,
                );
                panel.set_instance_lock(workspace.lock);
                panel
            })
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(!path.join("config.toml").exists());
            let target = window.find("workspace-onboarding-target");
            assert_eq!(target.role(), Some(Role::Status));
            assert!(
                target
                    .label()
                    .is_some_and(|text| text.contains(path.to_str().unwrap()))
            );
            window.click("btn-initialize-workspace", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let onboarding = view.read(cx);
            assert!(onboarding.error.is_none(), "{:?}", onboarding.error);
            assert!(!onboarding.opening);
            let panel = onboarding.panel.as_ref().unwrap().read(cx);
            assert_eq!(panel.panel_state().page, Page::Settings);
            assert_eq!(panel.settings_state().active_tab, SettingsTab::Components);
            assert!(window.try_find("workspace-onboarding").is_none());
        })
        .unwrap();
        assert!(path.join("config.toml").is_file());
        assert!(path.join("script/usage/index.mjs").is_file());
    }

    #[gpui_kit::test]
    fn b12_onboarding_unsafe_target_renders_localized_error_and_does_not_open(
        cx: &mut TestAppContext,
    ) {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("existing-file.txt");
        std::fs::write(&path, "leave unchanged").unwrap();
        let (handle, view) = open(cx, path.clone(), |_, _, _| {
            panic!("unsafe target cannot open a panel")
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("btn-initialize-workspace", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let error = window.find("workspace-onboarding-error");
            assert_eq!(error.role(), Some(Role::Alert));
            assert!(
                error
                    .label()
                    .is_some_and(|text| text == init_error_message("INIT_UNSAFE_DIR"))
            );
            assert!(!view.read(cx).opening && view.read(cx).panel.is_none());
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "leave unchanged");
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(panel) = &self.panel {
            return panel.clone().into_any_element();
        }
        let palette = PanelPalette::of(cx);
        let path = self.target.display().to_string();
        v_flex()
            .size_full().bg(palette.window_bg).text_color(palette.text_primary)
            .child(TitleBar::new().h(px(38.)).child(div().px(px(12.)).child("Antigravity")))
            .child(
                v_flex().flex_1().min_h_0().justify_center().items_center().p(px(24.))
                    .child(v_flex()
                        .id("workspace-onboarding").role(Role::Region).aria_label("初始化工作区")
                        .test_support().w_full().max_w(px(640.)).gap(px(16.)).p(px(24.))
                        .rounded(px(10.)).border_1().border_color(palette.hairline).bg(palette.surface)
                        .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child("初始化工作区"))
                        .child(div().text_color(palette.text_secondary).child(
                            "此目录未找到工作区。初始化会生成本地配置、数据目录和随程序附带的运行脚本，不会覆盖已有脚本。"))
                        .child(v_flex().gap(px(4.)).p(px(10.)).bg(palette.surface_subtle).rounded(px(6.))
                            .child(div().text_color(palette.text_muted).child("目标目录"))
                            .child(div().id("workspace-onboarding-target").role(Role::Status)
                                .aria_label(format!("目标目录：{path}")).test_support().child(path)))
                        .when_some(self.error.clone(), |card, message| card.child(
                            div().id("workspace-onboarding-error").role(Role::Alert)
                                .aria_label(message.clone()).test_support().text_color(palette.danger_fg).child(message)))
                        .child(div().text_color(palette.text_secondary)
                            .child("完成后将打开「设置 → 运行组件」。初始化不会下载组件或启动应用。"))
                        .child(Button::new("btn-initialize-workspace")
                            .accessibility_id("workspace.onboarding.initialize")
                            .accessibility_label("初始化此工作区")
                            .label(if self.opening { "正在初始化并校验…" } else { "初始化工作区" })
                            .primary().disabled(self.opening)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))))
            )
            .into_any_element()
    }
}
