use crate::{
    panel::{ControlPanelView, PanelBtnStyle},
    settings_state::{SettingsErrorDetail, SettingsModal, short_hash},
    state::SemanticTone,
    theme::PanelPalette,
    update_window::validate_official_component_url,
};
use gpui_kit::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName as LucideIcon,
    base::Button as BaseButton,
    component::{ActiveTheme as _, Icon, h_flex, v_flex},
    div,
    prelude::FluentBuilder as _,
    px,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct RuntimeComponentRow {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub pinned_version: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub gated_by_module: Option<String>,
    #[serde(default)]
    pub module_enabled: bool,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub target_slot: String,
    #[serde(default)]
    pub entry_rel: String,
    #[serde(default)]
    pub official_page: String,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub can_download: Option<bool>,
    #[serde(default)]
    pub archive_sha256: Option<String>,
    #[serde(default)]
    pub checksum_url: Option<String>,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub installed_path: Option<String>,
    #[serde(default)]
    pub actual_sha256: Option<String>,
    #[serde(default)]
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub checksum_matched: Option<bool>,
    #[serde(default)]
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ComponentIssue {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ComponentWarning {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct RuntimeComponentsState {
    pub loaded: bool,
    pub loading: bool,
    pub verifying: bool,
    pub busy_component_id: Option<String>,
    pub busy_op: Option<&'static str>,
    pub components: Vec<RuntimeComponentRow>,
    pub ready_for_launch: bool,
    pub missing_required: Vec<String>,
    pub issues: Vec<ComponentIssue>,
    pub last_warnings: Vec<ComponentWarning>,
    pub banner: Option<(SemanticTone, String)>,
}

impl RuntimeComponentsState {
    pub fn is_busy(&self) -> bool {
        self.loading || self.verifying || self.busy_component_id.is_some()
    }

    pub fn is_mutating(&self) -> bool {
        self.busy_component_id.is_some()
    }

    pub fn apply_components_reply(&mut self, reply: Result<Value, String>) -> Result<(), String> {
        self.loading = false;
        let val = reply?;
        if val["ok"].as_bool() != Some(true) {
            let msg = val["error"]["message"]
                .as_str()
                .or_else(|| val["message"].as_str())
                .unwrap_or("读取运行组件状态失败。")
                .to_string();
            return Err(msg);
        }
        let data = &val["data"];
        let rows: Vec<RuntimeComponentRow> = data["components"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| serde_json::from_value(v.clone()).ok())
                    .collect()
            })
            .unwrap_or_default();
        self.missing_required = data["missing_required"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        self.ready_for_launch = data["ready_for_launch"].as_bool().unwrap_or(false);
        self.components = rows;
        self.loaded = true;
        Ok(())
    }

    pub fn apply_verify_reply(&mut self, reply: Result<Value, String>) -> Result<bool, String> {
        self.verifying = false;
        let val = reply?;
        if val["ok"].as_bool() != Some(true) {
            let msg = val["error"]["message"]
                .as_str()
                .or_else(|| val["message"].as_str())
                .unwrap_or("运行组件核验失败。")
                .to_string();
            return Err(msg);
        }
        let data = &val["data"];
        if let Some(items) = data["components"].as_array() {
            let rows: Vec<RuntimeComponentRow> = items
                .iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect();
            if !rows.is_empty() {
                self.missing_required = rows
                    .iter()
                    .filter(|r| r.required && !r.installed)
                    .map(|r| r.id.clone())
                    .collect();
                self.components = rows;
                self.loaded = true;
            }
        }
        self.issues = data["issues"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| serde_json::from_value(v.clone()).ok())
                    .collect()
            })
            .unwrap_or_default();
        let all_ready = data["all_required_ready"].as_bool().unwrap_or(false);
        self.ready_for_launch = all_ready;
        Ok(all_ready)
    }
}

pub fn component_status_badge(row: &RuntimeComponentRow) -> (SemanticTone, &'static str) {
    match row.status.as_str() {
        "installed" => (SemanticTone::Success, "已就绪"),
        "disabled_by_module" => (SemanticTone::Neutral, "模块未启用"),
        "missing" => (
            if row.required {
                SemanticTone::Danger
            } else {
                SemanticTone::Neutral
            },
            "缺失",
        ),
        "checksum_mismatch" => (SemanticTone::Warning, "校验不一致"),
        "policy_missing" | "policy_invalid" => (SemanticTone::Warning, "策略未就绪"),
        "hook_not_staged" | "hook_config_mismatch" => (SemanticTone::Warning, "挂钩未就绪"),
        "fence_violation" => (SemanticTone::Danger, "目录越界"),
        _ => (SemanticTone::Warning, "状态异常"),
    }
}

pub fn component_policy_readiness(
    row: &RuntimeComponentRow,
) -> Option<(SemanticTone, &'static str)> {
    match row.id.as_str() {
        "firefox" => {
            if !row.module_enabled || !row.installed {
                None
            } else if row.status == "installed" {
                Some((SemanticTone::Success, "防泄露策略已就绪"))
            } else {
                Some((SemanticTone::Warning, "策略待修复"))
            }
        }
        "proxy-hook" => {
            if !row.installed {
                None
            } else if row.status == "installed" {
                Some((SemanticTone::Success, "挂钩已部署至 App 目录"))
            } else {
                Some((SemanticTone::Warning, "挂钩未就绪"))
            }
        }
        _ => None,
    }
}

fn has_non_empty(opt: &Option<String>) -> bool {
    opt.as_deref().is_some_and(|s| !s.trim().is_empty())
}

pub fn can_download_component(row: &RuntimeComponentRow) -> bool {
    if !row.module_enabled {
        return false;
    }
    if let Some(flag) = row.can_download {
        return flag;
    }
    row.mode != "guided_import_only"
        && has_non_empty(&row.download_url)
        && (has_non_empty(&row.archive_sha256) || has_non_empty(&row.checksum_url))
}

fn component_mode_label(mode: &str) -> &'static str {
    match mode {
        "download_or_import" => "支持官方下载或离线导入",
        "guided_import_or_download" => "建议离线导入（支持官方下载）",
        "guided_import_only" => "专有组件（仅限官方下载后离线导入）",
        _ => "受控导入",
    }
}

impl ControlPanelView {
    pub fn components_state(&self) -> &RuntimeComponentsState {
        &self.components
    }

    pub fn reload_runtime_components(&mut self, cx: &mut Context<Self>) {
        if self.components.loading {
            return;
        }
        self.components.loading = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("GetRuntimeComponents", json!({}))
            })
            .await;

            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    if let Err(err) = panel.components.apply_components_reply(res) {
                        panel.components.banner = Some((SemanticTone::Danger, err));
                    }
                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn verify_runtime_components(&mut self, cx: &mut Context<Self>) {
        if self.components.is_busy() {
            return;
        }
        self.components.verifying = true;
        self.components.banner = Some((
            SemanticTone::Info,
            "正在核验已安装组件 SHA-256 与策略…".into(),
        ));
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || { dispatcher("VerifyRuntimeComponents", json!({})) })
                .await;

            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    match panel.components.apply_verify_reply(res) {
                        Ok(all_ready) => {
                            let issue_count = panel.components.issues.len();
                            panel.components.banner = Some(if all_ready && issue_count == 0 {
                                (
                                    SemanticTone::Success,
                                    "全部必需组件已通过 SHA-256 与策略就绪核验。".into(),
                                )
                            } else {
                                (
                                    SemanticTone::Warning,
                                    format!("核验完成：发现 {issue_count} 项待处理问题，请查看下方提示。"),
                                )
                            });
                        }
                        Err(err) => {
                            panel.components.banner = Some((SemanticTone::Danger, err));
                        }
                    }
                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn install_runtime_component(&mut self, id: String, cx: &mut Context<Self>) {
        if self.components.is_busy() {
            return;
        }
        let has_unsaved_net = self.settings.is_field_dirty("bootstrap.network_mode")
            || self.settings.is_field_dirty("bootstrap.proxy_url");
        if has_unsaved_net {
            self.components.banner = Some((
                SemanticTone::Warning,
                "组件下载网络设置存在未保存草稿，本次将按已保存配置执行；如需使用新代理请先点击「保存更改」。".into(),
            ));
        } else {
            self.components.banner = Some((
                SemanticTone::Info,
                format!("正在从官方 HTTPS 源下载并校验组件 {id}，请勿关闭控制台…"),
            ));
        }
        self.components.busy_component_id = Some(id.clone());
        self.components.busy_op = Some("下载校验中…");
        self.components.last_warnings.clear();
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = id.clone();
        cx.spawn(async move |this, cx| {
            let disp_refresh = dispatcher.clone();
            let (install_res, list_res) =
                crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let r = dispatcher("InstallRuntimeComponent", json!({ "id": req_id }));
                    let l = disp_refresh("GetRuntimeComponents", json!({}));
                    (r, l)
                })
                .await;

            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    panel.components.busy_component_id = None;
                    panel.components.busy_op = None;
                    let _ = panel.components.apply_components_reply(list_res);
                    match install_res {
                        Ok(val) if val["ok"].as_bool() == Some(true) => {
                            let warnings: Vec<ComponentWarning> = val["data"]["warnings"]
                                .as_array()
                                .map(|items| {
                                    items
                                        .iter()
                                        .filter_map(|w| serde_json::from_value(w.clone()).ok())
                                        .collect()
                                })
                                .unwrap_or_default();
                            panel.components.last_warnings = warnings;
                            panel.components.issues.retain(|issue| issue.id != id);
                            let msg = format!("组件 {id} 已通过官方 SHA-256 校验并安装。");
                            panel.components.banner = Some((
                                if panel.components.last_warnings.is_empty() {
                                    SemanticTone::Success
                                } else {
                                    SemanticTone::Warning
                                },
                                msg.clone(),
                            ));
                            panel
                                .state
                                .push_activity("安装组件", SemanticTone::Success, msg);
                        }
                        Ok(val) => {
                            let code = val["error"]["code"].as_str().unwrap_or("BOOTSTRAP_ERROR");
                            let msg = val["error"]["message"]
                                .as_str()
                                .or_else(|| val["message"].as_str())
                                .unwrap_or("组件下载或校验失败。")
                                .to_string();
                            let detail = format!("安装 {id} 失败（{code}）：{msg}");
                            panel.components.banner = Some((SemanticTone::Danger, detail.clone()));
                            panel
                                .state
                                .push_activity("安装组件失败", SemanticTone::Danger, detail);
                        }
                        Err(msg) => {
                            let detail = format!("安装 {id} 请求异常：{msg}");
                            panel.components.banner = Some((SemanticTone::Danger, detail.clone()));
                            panel
                                .state
                                .push_activity("安装组件失败", SemanticTone::Danger, detail);
                        }
                    }
                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn open_import_component_modal(
        &mut self,
        row: &RuntimeComponentRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_inputs.clear_modal_inputs(window, cx);
        self.settings.modal = Some(SettingsModal::ImportComponent {
            component_id: row.id.clone(),
            display_name: row.display_name.clone(),
            target_slot: row.target_slot.clone(),
            entry_rel: row.entry_rel.clone(),
            official_page: row.official_page.clone(),
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn pick_component_import_path(
        &mut self,
        directories: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = if directories {
            "选择要导入的组件文件夹（源目录只读）"
        } else {
            "选择要导入的 .zip / .exe 组件文件（源文件只读）"
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: false,
            prompt: Some(SharedString::from(prompt)),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(first) = paths.into_iter().next()
            {
                let text = first.to_string_lossy().into_owned();
                let _ = this.update_in(cx, |panel, window, cx| {
                    panel
                        .settings_inputs
                        .modal_component_import_path
                        .update(cx, |input, cx| input.set_value(text, window, cx));
                    if let Some(SettingsModal::ImportComponent { error, .. }) =
                        panel.settings.modal.as_mut()
                    {
                        *error = None;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn submit_import_runtime_component(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SettingsModal::ImportComponent {
            component_id,
            submitting,
            ..
        }) = self.settings.modal.as_ref()
        else {
            return;
        };
        if *submitting || self.components.is_busy() {
            return;
        }
        let id = component_id.clone();
        let source_path = self
            .settings_inputs
            .modal_component_import_path
            .read(cx)
            .value()
            .trim()
            .to_string();
        if source_path.is_empty() {
            if let Some(SettingsModal::ImportComponent { error, .. }) = self.settings.modal.as_mut()
            {
                *error = Some(SettingsErrorDetail {
                    code: "IMPORT_SOURCE_INVALID".into(),
                    field: "source_path".into(),
                    message: "请先输入或选择本地 .zip、.exe 或目录路径。".into(),
                    suggestion: "源路径将以只读方式导入，不会被修改或删除。".into(),
                    is_transport: false,
                });
            }
            cx.notify();
            return;
        }

        if let Some(SettingsModal::ImportComponent {
            submitting, error, ..
        }) = self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        self.components.busy_component_id = Some(id.clone());
        self.components.busy_op = Some("离线导入中…");
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let req_id = id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let disp_refresh = dispatcher.clone();
            let (import_res, list_res) = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let r = dispatcher(
                        "ImportRuntimeComponent",
                        json!({
                            "id": req_id,
                            "source_path": source_path,
                        }),
                    );
                    let l = disp_refresh("GetRuntimeComponents", json!({}));
                    (r, l)
                })
                .await;

            let _ = this.update_in(cx, |panel, _window, cx| {
                panel.components.busy_component_id = None;
                panel.components.busy_op = None;
                let _ = panel.components.apply_components_reply(list_res);
                match import_res {
                    Ok(val) if val["ok"].as_bool() == Some(true) => {
                        let warnings: Vec<ComponentWarning> = val["data"]["warnings"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|w| serde_json::from_value(w.clone()).ok())
                                    .collect()
                            })
                            .unwrap_or_default();
                        let matched = val["data"]["checksum_matched"].as_bool();
                        panel.components.last_warnings = warnings;
                        panel.components.issues.retain(|issue| issue.id != id);
                        panel.settings.modal = None;
                        let summary = if matched == Some(false) {
                            format!("组件 {id} 已离线导入（提示：校验和与清单固定版本不同，请确认来源）。")
                        } else {
                            format!("组件 {id} 已安全离线导入。")
                        };
                        panel.components.banner = Some((
                            if matched == Some(false) || !panel.components.last_warnings.is_empty() {
                                SemanticTone::Warning
                            } else {
                                SemanticTone::Success
                            },
                            summary.clone(),
                        ));
                        panel.state.push_activity("离线导入组件", SemanticTone::Success, summary);
                    }
                    Ok(val) => {
                        let err = SettingsErrorDetail {
                            code: val["error"]["code"]
                                .as_str()
                                .unwrap_or("IMPORT_FAILED")
                                .to_string(),
                            field: val["error"]["field"]
                                .as_str()
                                .unwrap_or("source_path")
                                .to_string(),
                            message: val["error"]["message"]
                                .as_str()
                                .or_else(|| val["message"].as_str())
                                .unwrap_or("离线导入组件失败。")
                                .to_string(),
                            suggestion: val["error"]["suggestion"]
                                .as_str()
                                .unwrap_or("")
                                .to_string(),
                            is_transport: false,
                        };
                        if let Some(SettingsModal::ImportComponent {
                            submitting, error, ..
                        }) = panel.settings.modal.as_mut()
                        {
                            *submitting = false;
                            *error = Some(err);
                        }
                    }
                    Err(msg) => {
                        if let Some(SettingsModal::ImportComponent {
                            submitting, error, ..
                        }) = panel.settings.modal.as_mut()
                        {
                            *submitting = false;
                            *error = Some(SettingsErrorDetail::transport(msg));
                        }
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_component_official_page(&mut self, url: String, cx: &mut Context<Self>) {
        match validate_official_component_url(&url) {
            Ok(safe_url) => match (self.url_open_handler)(&safe_url) {
                Ok(()) => {}
                Err(msg) => {
                    self.components.banner = Some((SemanticTone::Warning, msg));
                }
            },
            Err(msg) => {
                self.components.banner = Some((SemanticTone::Warning, msg));
            }
        }
        cx.notify();
    }

    pub(crate) fn render_cli_integration_card(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let app_enabled = self.active_modules().app;
        let cli_info = self.cli_integration.as_ref();
        let (auth_tone, auth_label) = cli_info
            .map(crate::model::CliIntegrationInfo::cli_auth_badge)
            .unwrap_or((SemanticTone::Neutral, "正在读取"));
        let cli_path_display = cli_info
            .map(|c| {
                if !c.shim_path.is_empty() {
                    c.shim_path.clone()
                } else {
                    c.cli_path.clone()
                }
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "ag-cli.exe".to_string());
        let pebrel_cmd = cli_info
            .map(|c| c.pebrel_command.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("\"{cli_path_display}\""));
        let login_cmd = cli_info
            .map(|c| c.login_command.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "ag-cli.exe --ag-no-server login --no-browser".to_string());
        let pebrel_copy = pebrel_cmd.clone();
        let login_copy = login_cmd.clone();
        let portable_desc = cli_info
            .map(|c| {
                if c.portable_enabled {
                    if c.force_file_token_storage {
                        "便携模式 · 文件令牌存储（CLI 与桌面端凭据相互独立，首次需单独授权）"
                    } else {
                        "便携模式 · 沿用系统凭据库"
                    }
                } else {
                    "标准模式 · 沿用系统用户目录与凭据库"
                }
            })
            .unwrap_or("正在读取 CLI 集成与授权状态…");

        v_flex()
            .id("card-cli-integration")
            .role(Role::Region)
            .aria_label("命令行与外部终端集成")
            .test_support()
            .w_full()
            .p(px(16.))
            .gap(px(10.))
            .rounded(px(8.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.text_primary)
                                            .child("命令行与外部终端（Pebrel）集成"),
                                    )
                                    .when(!app_enabled, |this| {
                                        this.child(Self::render_status_badge(
                                            "cli-pure-mode-pill",
                                            SemanticTone::Info,
                                            "纯 CLI 模式",
                                            palette,
                                        ))
                                    })
                                    .child(Self::render_status_badge(
                                        "cli-auth-status-badge",
                                        auth_tone,
                                        auth_label,
                                        palette,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child(portable_desc),
                            ),
                    )
                    .child(
                        Self::build_button(
                            "btn-cli-refresh",
                            if self.cli_integration_loading {
                                "刷新中…"
                            } else {
                                "刷新 CLI 状态"
                            },
                            PanelBtnStyle::Secondary,
                            !self.cli_integration_loading,
                            palette,
                            cx,
                            cx.listener(|this, _, _, cx| this.reload_cli_integration(cx)),
                        )
                        .accessibility_id("settings.components.cli_refresh"),
                    ),
            )
            .child(div().w_full().h(px(1.)).bg(palette.hairline))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_muted)
                                    .child("外部终端 / Pebrel 入口路径"),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_primary)
                                    .child(cli_path_display),
                            ),
                    )
                    .child(
                        Self::build_button(
                            "btn-cli-copy-pebrel",
                            "复制 Pebrel 入口",
                            PanelBtnStyle::Secondary,
                            true,
                            palette,
                            cx,
                            cx.listener(move |this, _, _, cx| {
                                this.copy_cli_snippet(pebrel_copy.clone(), "Pebrel 入口命令", cx);
                            }),
                        )
                        .accessibility_id("settings.components.cli_copy_pebrel"),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_muted)
                                    .child("受控代理下首次 CLI 授权命令"),
                            )
                            .child(
                                div()
                                    .font_family(mono)
                                    .text_size(px(11.))
                                    .text_color(palette.text_primary)
                                    .child(login_cmd),
                            ),
                    )
                    .child(
                        Self::build_button(
                            "btn-cli-copy-login",
                            "复制登录命令",
                            PanelBtnStyle::Secondary,
                            true,
                            palette,
                            cx,
                            cx.listener(move |this, _, _, cx| {
                                this.copy_cli_snippet(login_copy.clone(), "CLI 登录命令", cx);
                            }),
                        )
                        .accessibility_id("settings.components.cli_copy_login"),
                    ),
            )
            .when_some(self.cli_copied_notice.as_ref(), |this, notice| {
                this.child(
                    div()
                        .id("cli-copied-notice")
                        .role(Role::Status)
                        .aria_label(notice.clone())
                        .test_support()
                        .text_size(px(11.))
                        .text_color(palette.success_fg)
                        .child(notice.clone()),
                )
            })
    }

    pub(crate) fn render_tab_components(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let net_mode = self.settings.draft.bootstrap_network_mode.as_str();
        let locked = self.settings.is_busy() || self.settings.is_corrupted();
        let comp_busy = self.components.is_busy();
        let app_enabled = self.active_modules().app;

        let mut component_rows = Vec::with_capacity(self.components.components.len());
        for (idx, row) in self.components.components.iter().enumerate() {
            component_rows.push(self.render_component_row(idx, row, &mono, palette, cx));
        }

        v_flex()
            .id("settings-tab-content-components")
            .test_support()
            .w_full()
            .gap(px(12.))
            .child(self.render_cli_integration_card(palette, cx))
            .child(
                v_flex()
                    .id("card-bootstrap-network")
                    .w_full()
                    .p(px(16.))
                    .gap(px(12.))
                    .rounded(px(8.))
                    .bg(palette.surface)
                    .border_1()
                    .border_color(palette.border_default)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.text_primary)
                                            .child("组件下载网络与核验"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(palette.text_secondary)
                                            .child("仅允许官方 HTTPS 源白名单，安装前强制 SHA-256 校验；下载前读取已保存的代理配置。"),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .flex_shrink_0()
                                    .child(
                                        Self::build_button(
                                            "btn-components-refresh",
                                            "刷新列表",
                                            PanelBtnStyle::Secondary,
                                            !comp_busy,
                                            palette,
                                            cx,
                                            cx.listener(|this, _, _, cx| {
                                                this.reload_runtime_components(cx)
                                            }),
                                        )
                                        .accessibility_id("settings.components.refresh"),
                                    )
                                    .child(
                                        Self::build_button(
                                            "btn-components-verify",
                                            if self.components.verifying {
                                                "核验中…"
                                            } else {
                                                "全量核验"
                                            },
                                            PanelBtnStyle::Primary,
                                            !comp_busy,
                                            palette,
                                            cx,
                                            cx.listener(|this, _, _, cx| {
                                                this.verify_runtime_components(cx)
                                            }),
                                        )
                                        .accessibility_id("settings.components.verify"),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(12.))
                            .items_end()
                            .child(
                                v_flex()
                                    .gap(px(6.))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child("拉取网络模式"),
                                    )
                                    .child(
                                        h_flex()
                                            .id("bootstrap-network-mode-group")
                                            .p(px(2.))
                                            .gap(px(2.))
                                            .rounded(px(6.))
                                            .bg(palette.surface_subtle)
                                            .border_1()
                                            .border_color(palette.hairline)
                                            .children(
                                                [
                                                    ("auto", "自动（优先核心）"),
                                                    ("proxy_only", "仅走代理"),
                                                    ("direct", "直连 HTTPS"),
                                                ]
                                                .into_iter()
                                                .map(|(mode_val, label)| {
                                                    let active = net_mode == mode_val;
                                                    let id = SharedString::from(format!(
                                                        "btn-bootstrap-mode-{mode_val}"
                                                    ));
                                                    let a11y_id = SharedString::from(format!(
                                                        "settings.bootstrap.mode.{mode_val}"
                                                    ));
                                                    BaseButton::new(id)
                                                        .accessibility_id(a11y_id)
                                                        .accessibility_label(format!(
                                                            "组件下载网络模式：{label}"
                                                        ))
                                                        .disabled(locked)
                                                        .px(px(10.))
                                                        .py(px(5.))
                                                        .rounded(px(4.))
                                                        .cursor_pointer()
                                                        .text_size(px(12.))
                                                        .bg(if active {
                                                            palette.accent_soft
                                                        } else {
                                                            gpui_kit::transparent_black()
                                                        })
                                                        .text_color(if active {
                                                            palette.accent_text
                                                        } else {
                                                            palette.text_secondary
                                                        })
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if this.settings.is_busy()
                                                                || this.settings.is_corrupted()
                                                            {
                                                                return;
                                                            }
                                                            this.settings.draft.bootstrap_network_mode =
                                                                mode_val.to_string();
                                                            this.settings
                                                                .field_errors
                                                                .remove("bootstrap.network_mode");
                                                            cx.notify();
                                                        }))
                                                        .child(label)
                                                }),
                                            ),
                                    ),
                            )
                            .child(self.render_text_field(
                                "备用下载代理地址（可选）",
                                "bootstrap.proxy_url",
                                if self
                                    .settings
                                    .has_redacted_proxy_credentials("bootstrap.proxy_url")
                                {
                                    "当前已保存含凭据代理（已脱敏为 ***@）；保留不变不会覆盖原凭据，修改请重填完整地址或清空"
                                } else {
                                    "核心未启动时用于拉取组件，支持 http/https/socks5/socks5h；含凭据将自动掩码"
                                },
                                palette,
                                cx,
                            )),
                    ),
            )
            .when_some(self.components.banner.clone(), |this, (tone, msg)| {
                let (bg, border, fg) = match tone {
                    SemanticTone::Success => (palette.success_bg, palette.success_border, palette.success_fg),
                    SemanticTone::Warning => (palette.warning_bg, palette.warning_border, palette.warning_fg),
                    SemanticTone::Danger => (palette.danger_bg, palette.danger_border, palette.danger_fg),
                    SemanticTone::Info => (palette.accent_soft, palette.info_border, palette.accent_text),
                    SemanticTone::Neutral => (palette.surface_subtle, palette.border_default, palette.text_secondary),
                };
                this.child(
                    h_flex()
                        .id("components-banner")
                        .role(Role::Alert)
                        .aria_label(msg.clone())
                        .test_support()
                        .w_full()
                        .px(px(12.))
                        .py(px(8.))
                        .gap(px(8.))
                        .rounded(px(6.))
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .items_center()
                        .child(
                            Icon::new(LucideIcon::Info)
                                .size(px(14.))
                                .text_color(fg)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(fg)
                                .child(msg),
                        ),
                )
            })
            .when(!self.components.last_warnings.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("components-warnings")
                        .role(Role::Alert)
                        .test_support()
                        .w_full()
                        .px(px(12.))
                        .py(px(8.))
                        .gap(px(4.))
                        .rounded(px(6.))
                        .bg(palette.warning_bg)
                        .border_1()
                        .border_color(palette.warning_border)
                        .children(self.components.last_warnings.iter().map(|w| {
                            div()
                                .text_size(px(12.))
                                .text_color(palette.warning_fg)
                                .child(format!("{}：{}", w.code, w.message))
                        })),
                )
            })
            .when(!self.components.issues.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("components-verify-issues")
                        .role(Role::Alert)
                        .test_support()
                        .w_full()
                        .px(px(12.))
                        .py(px(8.))
                        .gap(px(4.))
                        .rounded(px(6.))
                        .bg(palette.warning_bg)
                        .border_1()
                        .border_color(palette.warning_border)
                        .children(self.components.issues.iter().map(|issue| {
                            div()
                                .text_size(px(12.))
                                .text_color(palette.warning_fg)
                                .child(format!("{} · {}：{}", issue.id, issue.code, issue.message))
                        })),
                )
            })
            .child(
                v_flex()
                    .id("card-runtime-components")
                    .test_support()
                    .w_full()
                    .p(px(16.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .bg(palette.surface)
                    .border_1()
                    .border_color(palette.border_default)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("受管运行组件清单"),
                            )
                            .child(Self::render_status_badge(
                                "components-ready-badge",
                                if !self.components.loaded {
                                    SemanticTone::Neutral
                                } else if self.components.ready_for_launch {
                                    SemanticTone::Success
                                } else {
                                    SemanticTone::Warning
                                },
                                if !self.components.loaded {
                                    "正在加载"
                                } else if self.components.ready_for_launch {
                                    if app_enabled {
                                        "必需组件已就绪"
                                    } else {
                                        "纯 CLI 核心与命令行已就绪"
                                    }
                                } else if app_enabled {
                                    "缺少必需组件"
                                } else {
                                    "纯 CLI 模式缺少核心或命令行"
                                },
                                palette,
                            )),
                    )
                    .when(
                        self.components.loaded && self.components.components.is_empty(),
                        |this| {
                            this.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child("尚未读取到组件清单，请点击右上角「刷新列表」。"),
                            )
                        },
                    )
                    .children(component_rows),
            )
    }

    fn render_component_row(
        &self,
        idx: usize,
        row: &RuntimeComponentRow,
        mono: &SharedString,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (status_tone, status_label) = component_status_badge(row);
        let policy = component_policy_readiness(row);
        let can_download = can_download_component(row);
        let is_row_busy = self.components.busy_component_id.as_deref() == Some(row.id.as_str());
        let any_busy = self.components.is_busy();
        let sha_prefix = row
            .actual_sha256
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(short_hash)
            .unwrap_or_else(|| "—".to_string());
        let row_id = row.id.clone();
        let row_for_import = row.clone();
        let official_url = row.official_page.clone();

        v_flex()
            .id(SharedString::from(format!("component-row-{}", row.id)))
            .role(Role::Group)
            .aria_label(format!("{}，状态：{status_label}", row.display_name))
            .test_support()
            .w_full()
            .pt(if idx > 0 { px(10.) } else { px(2.) })
            .when(idx > 0, |this| {
                this.border_t_1().border_color(palette.hairline)
            })
            .gap(px(6.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(row.display_name.clone()),
                            )
                            .child(Self::render_status_badge(
                                SharedString::from(format!("component-badge-{}", row.id)),
                                status_tone,
                                status_label,
                                palette,
                            ))
                            .child(Self::render_status_badge(
                                SharedString::from(format!("component-req-{}", row.id)),
                                SemanticTone::Neutral,
                                if row.required { "必需" } else { "可选" },
                                palette,
                            ))
                            .when_some(policy, |this, (p_tone, p_label)| {
                                this.child(Self::render_status_badge(
                                    SharedString::from(format!("component-policy-{}", row.id)),
                                    p_tone,
                                    p_label,
                                    palette,
                                ))
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .flex_shrink_0()
                            .when(!official_url.is_empty(), |this| {
                                this.child(
                                    Self::build_button_dynamic_id(
                                        SharedString::from(format!(
                                            "btn-component-official-{}",
                                            row.id
                                        )),
                                        "官方页面",
                                        PanelBtnStyle::Ghost,
                                        true,
                                        palette,
                                        cx,
                                        cx.listener(move |this, _, _, cx| {
                                            this.open_component_official_page(
                                                official_url.clone(),
                                                cx,
                                            );
                                        }),
                                    )
                                    .accessibility_label(format!("官方页面 · {}", row.display_name))
                                    .accessibility_id(
                                        SharedString::from(format!(
                                            "settings.components.official.{}",
                                            row.id
                                        )),
                                    ),
                                )
                            })
                            .when(can_download, |this| {
                                this.child(
                                    Self::build_button_dynamic_id(
                                        SharedString::from(format!(
                                            "btn-component-install-{}",
                                            row.id
                                        )),
                                        if is_row_busy {
                                            self.components.busy_op.unwrap_or("处理中…")
                                        } else {
                                            "官方下载校验"
                                        },
                                        PanelBtnStyle::Secondary,
                                        !any_busy,
                                        palette,
                                        cx,
                                        cx.listener(move |this, _, _, cx| {
                                            this.install_runtime_component(row_id.clone(), cx);
                                        }),
                                    )
                                    .accessibility_label(format!(
                                        "官方下载校验 · {}",
                                        row.display_name
                                    ))
                                    .accessibility_id(
                                        SharedString::from(format!(
                                            "settings.components.install.{}",
                                            row.id
                                        )),
                                    ),
                                )
                            })
                            .child(
                                Self::build_button_dynamic_id(
                                    SharedString::from(format!("btn-component-import-{}", row.id)),
                                    "本地离线导入",
                                    PanelBtnStyle::Primary,
                                    !any_busy && row.module_enabled,
                                    palette,
                                    cx,
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_import_component_modal(
                                            &row_for_import,
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .accessibility_label(format!("本地离线导入 · {}", row.display_name))
                                .accessibility_id(
                                    SharedString::from(format!(
                                        "settings.components.import.{}",
                                        row.id
                                    )),
                                ),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_secondary)
                            .child(format!("版本：{}", row.pinned_version)),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_secondary)
                            .child(format!("协议：{}", row.license)),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(format!("目标槽位：{}/{}", row.target_slot, row.entry_rel)),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(format!("SHA-256：{sha_prefix}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(
                                if !can_download
                                    && row.module_enabled
                                    && row.mode != "guided_import_only"
                                {
                                    "缺少官方归档校验和，请使用「本地离线导入」"
                                } else {
                                    component_mode_label(&row.mode)
                                },
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_status_badges_policy_and_download_guards() {
        let mihomo_missing = RuntimeComponentRow {
            id: "mihomo".into(),
            required: true,
            module_enabled: true,
            mode: "download_or_import".into(),
            download_url: Some(
                "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.34/a.zip".into(),
            ),
            archive_sha256: Some(
                "5a0231811a80b27477ebdee15684b41946d01afbd2114534e9a4b256125ca147".into(),
            ),
            status: "missing".into(),
            ..Default::default()
        };
        assert_eq!(
            component_status_badge(&mihomo_missing),
            (SemanticTone::Danger, "缺失")
        );
        assert!(can_download_component(&mihomo_missing));

        // Missing both archive_sha256 and checksum_url must fail closed.
        let missing_checksum = RuntimeComponentRow {
            archive_sha256: None,
            checksum_url: None,
            can_download: None,
            ..mihomo_missing.clone()
        };
        assert!(!can_download_component(&missing_checksum));

        // checksum_url alone enables download when can_download is absent.
        let with_checksum_url = RuntimeComponentRow {
            archive_sha256: None,
            checksum_url: Some(
                "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.34/sums.txt".into(),
            ),
            can_download: None,
            ..mihomo_missing.clone()
        };
        assert!(can_download_component(&with_checksum_url));

        // Backend explicit can_download overrides fallback heuristics (except module_enabled == false).
        let explicit_false = RuntimeComponentRow {
            can_download: Some(false),
            ..mihomo_missing.clone()
        };
        assert!(!can_download_component(&explicit_false));

        let explicit_true_disabled_mod = RuntimeComponentRow {
            module_enabled: false,
            can_download: Some(true),
            ..mihomo_missing.clone()
        };
        assert!(!can_download_component(&explicit_true_disabled_mod));

        let explicit_true_no_local_hash = RuntimeComponentRow {
            archive_sha256: None,
            checksum_url: None,
            can_download: Some(true),
            ..mihomo_missing.clone()
        };
        assert!(can_download_component(&explicit_true_no_local_hash));

        let app_import_only = RuntimeComponentRow {
            id: "app".into(),
            required: true,
            module_enabled: true,
            mode: "guided_import_only".into(),
            download_url: None,
            status: "installed".into(),
            installed: true,
            ..Default::default()
        };
        assert_eq!(
            component_status_badge(&app_import_only),
            (SemanticTone::Success, "已就绪")
        );
        assert!(!can_download_component(&app_import_only));

        let ff_policy_missing = RuntimeComponentRow {
            id: "firefox".into(),
            module_enabled: true,
            installed: true,
            status: "policy_missing".into(),
            ..Default::default()
        };
        assert_eq!(
            component_policy_readiness(&ff_policy_missing),
            Some((SemanticTone::Warning, "策略待修复"))
        );

        let ff_disabled = RuntimeComponentRow {
            id: "firefox".into(),
            module_enabled: false,
            installed: false,
            status: "disabled_by_module".into(),
            ..Default::default()
        };
        assert_eq!(
            component_status_badge(&ff_disabled),
            (SemanticTone::Neutral, "模块未启用")
        );
        assert!(!can_download_component(&ff_disabled));
        assert_eq!(component_policy_readiness(&ff_disabled), None);

        let hook_staged = RuntimeComponentRow {
            id: "proxy-hook".into(),
            module_enabled: true,
            installed: true,
            status: "installed".into(),
            ..Default::default()
        };
        assert_eq!(
            component_policy_readiness(&hook_staged),
            Some((SemanticTone::Success, "挂钩已部署至 App 目录"))
        );

        // Missing ready_for_launch must fail closed to false even if missing_required is empty.
        let mut st = RuntimeComponentsState::default();
        st.apply_components_reply(Ok(json!({
            "ok": true,
            "data": {
                "components": [],
                "missing_required": []
            }
        })))
        .unwrap();
        assert!(!st.ready_for_launch);
    }

    #[test]
    fn retain_issue_clears_only_target_component_diagnostic() {
        let mut st = RuntimeComponentsState {
            issues: vec![
                ComponentIssue {
                    id: "mihomo".into(),
                    code: "MISSING".into(),
                    message: "mihomo missing".into(),
                },
                ComponentIssue {
                    id: "cli".into(),
                    code: "HASH_MISMATCH".into(),
                    message: "cli checksum mismatch".into(),
                },
            ],
            ..Default::default()
        };
        let installed_id = "mihomo";
        st.issues.retain(|issue| issue.id != installed_id);
        assert_eq!(st.issues.len(), 1);
        assert_eq!(st.issues[0].id, "cli");
    }
}
