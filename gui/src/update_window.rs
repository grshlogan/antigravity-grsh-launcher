use crate::{
    elevation::{UrlOpenHandler, default_url_open_handler},
    model::format_bytes,
    panel::{ControlPanelView, PanelBtnStyle},
    settings_state::{SettingsDispatcher, SettingsErrorDetail, short_hash},
    state::SemanticTone,
    theme::PanelPalette,
};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ClipboardItem, Context, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity, Window,
    WindowBounds, WindowOptions,
    assets::IconName as LucideIcon,
    component::{ActiveTheme as _, Icon, h_flex, scroll::ScrollableElement as _, v_flex},
    div,
    prelude::FluentBuilder as _,
    px, size,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const TRUSTED_UPDATE_URL_PREFIX: &str =
    "https://github.com/grshlogan/antigravity-grsh-launcher/";
pub const TRUSTED_RELEASES_FALLBACK_URL: &str =
    "https://github.com/grshlogan/antigravity-grsh-launcher/releases";
pub const UPDATE_REPO_DISPLAY: &str = "grshlogan/antigravity-grsh-launcher";

const ALLOWED_OFFICIAL_COMPONENT_HOSTS: &[&str] = &[
    "github.com",
    "nodejs.org",
    "www.mozilla.org",
    "antigravity.google",
];

pub const UPDATE_WINDOW_WIDTH: f32 = 580.0;
pub const UPDATE_WINDOW_HEIGHT: f32 = 640.0;
pub const UPDATE_WINDOW_MIN_WIDTH: f32 = 480.0;
pub const UPDATE_WINDOW_MIN_HEIGHT: f32 = 480.0;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UpdateReleaseAsset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub browser_download_url: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UpdateErrorInfo {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UpdateStatus {
    #[serde(default)]
    pub current_version: String,
    #[serde(default)]
    pub latest_version: Option<String>,
    #[serde(default)]
    pub latest_tag: Option<String>,
    #[serde(default)]
    pub release_name: Option<String>,
    #[serde(default, alias = "release_url")]
    pub html_url: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub release_notes: String,
    #[serde(default)]
    pub release_notes_truncated: bool,
    #[serde(default)]
    pub assets: Vec<UpdateReleaseAsset>,
    #[serde(default)]
    pub assets_sha256: BTreeMap<String, String>,
    #[serde(default, alias = "has_update")]
    pub update_available: bool,
    #[serde(default)]
    pub dismissed_version: String,
    #[serde(default, alias = "is_dismissed")]
    pub dismissed: bool,
    #[serde(default)]
    pub checked_at_ms: Option<u64>,
    #[serde(default)]
    pub network_route: Option<String>,
    #[serde(default)]
    pub last_error: Option<UpdateErrorInfo>,
    #[serde(default)]
    pub cached: bool,
}

impl UpdateStatus {
    pub fn should_show_pill(&self) -> bool {
        self.update_available
            && !self.dismissed
            && self
                .latest_version
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty())
    }

    pub fn display_latest_tag(&self) -> String {
        if let Some(tag) = self.latest_tag.as_deref().filter(|s| !s.trim().is_empty()) {
            let t = tag.trim();
            if t.starts_with('v') || t.starts_with('V') {
                return t.to_string();
            }
            return format!("v{t}");
        }
        if let Some(ver) = self
            .latest_version
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let v = ver.trim();
            if v.starts_with('v') || v.starts_with('V') {
                return v.to_string();
            }
            return format!("v{v}");
        }
        "—".to_string()
    }

    pub fn parse_from_envelope(reply: Result<Value, String>) -> Result<Self, SettingsErrorDetail> {
        let val = reply.map_err(SettingsErrorDetail::transport)?;
        if val["ok"].as_bool() != Some(true) {
            let err_obj = &val["error"];
            let code = err_obj["code"]
                .as_str()
                .unwrap_or("UPDATE_CHECK_FAILED")
                .to_string();
            let field = err_obj["field"].as_str().unwrap_or("update").to_string();
            let message = err_obj["message"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| val["message"].as_str().filter(|s| !s.is_empty()))
                .unwrap_or("检查上游更新失败。")
                .to_string();
            let suggestion = err_obj["suggestion"].as_str().unwrap_or("").to_string();
            return Err(SettingsErrorDetail {
                code,
                field,
                message,
                suggestion,
                is_transport: false,
            });
        }
        serde_json::from_value::<Self>(val["data"].clone()).map_err(|_| SettingsErrorDetail {
            code: "UPDATE_PARSE".into(),
            field: "data".into(),
            message: "无法解析更新检查返回结果。".into(),
            suggestion: "请稍后重试。".into(),
            is_transport: false,
        })
    }
}

pub fn validate_trusted_release_url(raw: Option<&str>) -> Result<String, String> {
    let Some(candidate) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(TRUSTED_RELEASES_FALLBACK_URL.to_string());
    };
    if candidate.len() > 1024
        || candidate
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        || candidate.contains('@')
        || candidate.contains('\\')
        || !candidate.starts_with(TRUSTED_UPDATE_URL_PREFIX)
        || candidate
            .strip_prefix("https://")
            .is_none_or(crate::elevation::has_dot_dot_path_segment)
    {
        return Err("发布页面链接不在受信任的官方仓库前缀内，已拒绝打开。".to_string());
    }
    Ok(candidate.to_string())
}

pub fn validate_official_component_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 1024
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        || trimmed.contains('@')
        || trimmed.contains('\\')
    {
        return Err("官方链接格式无效或包含不允许的字符。".to_string());
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err("仅允许打开 HTTPS 官方链接。".to_string());
    };
    if crate::elevation::has_dot_dot_path_segment(rest) {
        return Err("官方链接包含非法路径跳转段，已拒绝打开。".to_string());
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host = match authority.rsplit_once(':') {
        Some((h, port)) => {
            if port != "443" {
                return Err("官方链接仅允许标准 HTTPS 443 端口。".to_string());
            }
            h
        }
        None => authority,
    };
    let lower = host.to_ascii_lowercase();
    if !ALLOWED_OFFICIAL_COMPONENT_HOSTS.contains(&lower.as_str()) {
        return Err("该链接域名不在官方组件白名单内，已拒绝打开。".to_string());
    }
    Ok(trimmed.to_string())
}

#[derive(Clone, Debug, Default)]
pub struct UpdateState {
    pub loaded: bool,
    pub checking: bool,
    pub status: UpdateStatus,
    pub manual_feedback: Option<(SemanticTone, String)>,
}

impl UpdateState {
    pub fn apply_loaded_status(&mut self, status: UpdateStatus) {
        self.loaded = true;
        self.status = status;
    }

    pub fn is_check_due(&self, interval_hours: u64, now_ms: u64) -> bool {
        let hours = interval_hours.clamp(1, 168);
        let interval_ms = hours.saturating_mul(3_600_000);
        match self.status.checked_at_ms {
            None | Some(0) => true,
            Some(checked) => now_ms >= checked && now_ms.saturating_sub(checked) >= interval_ms,
        }
    }
}

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

pub fn format_checked_time(ms: Option<u64>) -> String {
    match ms.filter(|&v| v > 0) {
        Some(ts) => crate::usage_settings::format_utc8_datetime_full(ts),
        None => "尚未检查".to_string(),
    }
}

pub struct UpdateNotesWindow {
    status: UpdateStatus,
    parent: WeakEntity<ControlPanelView>,
    settings_dispatcher: SettingsDispatcher,
    url_open_handler: UrlOpenHandler,
    busy: bool,
    error: Option<String>,
    copied_asset: Option<String>,
}

impl UpdateNotesWindow {
    pub fn new(
        status: UpdateStatus,
        parent: WeakEntity<ControlPanelView>,
        settings_dispatcher: SettingsDispatcher,
        url_open_handler: UrlOpenHandler,
    ) -> Self {
        Self {
            status,
            parent,
            settings_dispatcher,
            url_open_handler,
            busy: false,
            error: None,
            copied_asset: None,
        }
    }

    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    fn open_releases(&mut self, cx: &mut Context<Self>) {
        match validate_trusted_release_url(self.status.html_url.as_deref()) {
            Ok(url) => match (self.url_open_handler)(&url) {
                Ok(()) => self.error = None,
                Err(msg) => self.error = Some(msg),
            },
            Err(msg) => self.error = Some(msg),
        }
        cx.notify();
    }

    fn dismiss_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let target_ver = self
            .status
            .latest_version
            .clone()
            .or_else(|| self.status.latest_tag.clone())
            .unwrap_or_default();
        if target_ver.trim().is_empty() {
            window.remove_window();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let parent = self.parent.clone();
        let ver_for_req = target_ver.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    dispatcher("DismissUpdateVersion", json!({ "version": ver_for_req }))
                })
                .await;

            let _ = this.update_in(cx, |win, window, cx| {
                win.busy = false;
                match UpdateStatus::parse_from_envelope(res) {
                    Ok(updated) => {
                        let normalized_dismissed = if updated.dismissed_version.trim().is_empty() {
                            target_ver.trim_start_matches('v').to_string()
                        } else {
                            updated.dismissed_version.trim().to_string()
                        };
                        win.status = updated.clone();
                        let _ = parent.update(cx, |panel, cx| {
                            panel.update.status = updated;
                            panel.settings.baseline.update_dismissed_version =
                                normalized_dismissed.clone();
                            panel.settings.draft.update_dismissed_version =
                                normalized_dismissed.clone();
                            if let Some(req) = panel.settings.requested.as_mut() {
                                req.update.dismissed_version = normalized_dismissed.clone();
                            }
                            if let Some(eff) = panel.settings.effective.as_mut() {
                                eff.update.dismissed_version = normalized_dismissed.clone();
                            }
                            panel.update_window_handle = None;
                            panel.update_window_opening = false;
                            panel.state.push_activity(
                                "忽略更新",
                                SemanticTone::Neutral,
                                format!(
                                    "已忽略版本 v{}。",
                                    normalized_dismissed.trim_start_matches('v')
                                ),
                            );
                            cx.notify();
                        });
                        window.remove_window();
                    }
                    Err(err) => {
                        win.error = Some(err.display_body());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn disable_auto_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let parent = self.parent.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    dispatcher(
                        "UpdateSettings",
                        json!({ "key": "update.auto_check", "value": false }),
                    )
                })
                .await;

            let _ = this.update_in(cx, |win, _window, cx| {
                win.busy = false;
                match res {
                    Ok(ref val) if val["ok"].as_bool() == Some(true) => {
                        let _ = parent.update(cx, |panel, cx| {
                            panel.settings.baseline.update_auto_check = false;
                            panel.settings.draft.update_auto_check = false;
                            if let Some(req) = panel.settings.requested.as_mut() {
                                req.update.auto_check = false;
                            }
                            if let Some(eff) = panel.settings.effective.as_mut() {
                                eff.update.auto_check = false;
                            }
                            panel.sync_update_check_timer(cx);
                            panel.state.push_activity(
                                "更新设置",
                                SemanticTone::Neutral,
                                "已关闭启动与后台自动检查更新。",
                            );
                            cx.notify();
                        });
                        win.error = None;
                        cx.notify();
                    }
                    Ok(val) => {
                        let msg = val["error"]["message"]
                            .as_str()
                            .or_else(|| val["message"].as_str())
                            .unwrap_or("保存自动检查设置失败。")
                            .to_string();
                        win.error = Some(msg);
                        cx.notify();
                    }
                    Err(msg) => {
                        win.error = Some(msg);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn copy_hash(&mut self, name: String, hash: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(hash));
        self.copied_asset = Some(name);
        cx.notify();
    }
}

impl Render for UpdateNotesWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = PanelPalette::of(cx);
        let mono = cx.theme().mono_font_family.clone();
        let current = if self.status.current_version.is_empty() {
            env!("CARGO_PKG_VERSION").to_string()
        } else {
            self.status.current_version.clone()
        };
        let latest_tag = self.status.display_latest_tag();
        let release_title = self
            .status
            .release_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(latest_tag.as_str())
            .to_string();
        let published = self
            .status
            .published_at
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("—")
            .to_string();

        let notes_text = if self.status.release_notes.trim().is_empty() {
            "该版本未附带更新说明正文。".to_string()
        } else {
            self.status.release_notes.clone()
        };

        let mut asset_rows: Vec<(String, Option<u64>, String)> = Vec::new();
        for asset in &self.status.assets {
            let hash = asset
                .sha256
                .clone()
                .or_else(|| self.status.assets_sha256.get(&asset.name).cloned())
                .unwrap_or_default();
            asset_rows.push((asset.name.clone(), Some(asset.size), hash));
        }
        for (name, hash) in &self.status.assets_sha256 {
            if !asset_rows.iter().any(|(existing, _, _)| existing == name) {
                asset_rows.push((name.clone(), None, hash.clone()));
            }
        }

        v_flex()
            .id("update-notes-window")
            .role(Role::Dialog)
            .accessibility_id("update.window")
            .aria_label(format!("更新日志 {latest_tag}"))
            .test_support()
            .size_full()
            .bg(palette.window_bg)
            .text_color(palette.text_primary)
            .child(
                // Header
                v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(14.))
                    .gap(px(6.))
                    .bg(palette.sidebar_bg)
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        Icon::new(LucideIcon::ArrowUp)
                                            .size(px(16.))
                                            .text_color(palette.accent_text)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.text_primary)
                                            .child(release_title),
                                    ),
                            )
                            .child(ControlPanelView::render_status_badge(
                                "update-window-version-badge",
                                SemanticTone::Info,
                                format!("v{} → {latest_tag}", current.trim_start_matches('v')),
                                palette,
                            )),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_secondary)
                                    .child(format!("仓库：{UPDATE_REPO_DISPLAY}")),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child(format!("发布时间：{published}")),
                            ),
                    ),
            )
            .child(
                // Scrollable middle
                v_flex()
                    .id("update-notes-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .px(px(20.))
                    .py(px(14.))
                    .gap(px(12.))
                    .when_some(self.error.clone(), |this, msg| {
                        this.child(
                            h_flex()
                                .id("update-window-error")
                                .role(Role::Alert)
                                .aria_label(msg.clone())
                                .test_support()
                                .w_full()
                                .px(px(12.))
                                .py(px(9.))
                                .gap(px(8.))
                                .rounded(px(6.))
                                .bg(palette.danger_bg)
                                .border_1()
                                .border_color(palette.danger_border)
                                .items_center()
                                .child(
                                    Icon::new(LucideIcon::CircleAlert)
                                        .size(px(14.))
                                        .text_color(palette.danger_fg)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.))
                                        .text_color(palette.danger_fg)
                                        .child(msg),
                                ),
                        )
                    })
                    .child(
                        v_flex()
                            .id("update-notes-body")
                            .role(Role::Region)
                            .aria_label("版本更新说明")
                            .test_support()
                            .w_full()
                            .p(px(14.))
                            .gap(px(8.))
                            .rounded(px(8.))
                            .bg(palette.surface)
                            .border_1()
                            .border_color(palette.border_default)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("更新日志"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(19.))
                                    .text_color(palette.text_secondary)
                                    .child(notes_text),
                            )
                            .when(self.status.release_notes_truncated, |this| {
                                this.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(palette.warning_fg)
                                        .child("正文超过 64 KiB 已截断，请前往 GitHub Releases 查看完整说明。"),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .id("update-notes-assets")
                            .role(Role::Region)
                            .aria_label("发布资产 SHA-256 摘要")
                            .test_support()
                            .w_full()
                            .p(px(14.))
                            .gap(px(8.))
                            .rounded(px(8.))
                            .bg(palette.surface)
                            .border_1()
                            .border_color(palette.border_default)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("资产校验摘要（SHA-256）"),
                            )
                            .when(asset_rows.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(palette.text_muted)
                                        .child("当前 Release 未返回可显示的资产校验摘要。"),
                                )
                            })
                            .children(asset_rows.into_iter().enumerate().map(
                                |(idx, (name, sz, hash))| {
                                    let copied = self.copied_asset.as_deref() == Some(name.as_str());
                                    let hash_display = if hash.is_empty() {
                                        "未提供".to_string()
                                    } else {
                                        short_hash(&hash)
                                    };
                                    let size_text = sz
                                        .map(|bytes| format_bytes(bytes as f64))
                                        .unwrap_or_else(|| "—".to_string());
                                    let name_for_copy = name.clone();
                                    let hash_for_copy = hash.clone();
                                    h_flex()
                                        .id(("update-asset-row", idx))
                                        .w_full()
                                        .py(px(6.))
                                        .gap(px(8.))
                                        .when(idx > 0, |this| {
                                            this.border_t_1().border_color(palette.hairline)
                                        })
                                        .items_center()
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .gap(px(2.))
                                                .child(
                                                    div()
                                                        .font_family(mono.clone())
                                                        .text_size(px(12.))
                                                        .text_color(palette.text_primary)
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .child(name),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(mono.clone())
                                                        .text_size(px(11.))
                                                        .text_color(palette.text_muted)
                                                        .child(format!(
                                                            "{size_text} · SHA-256: {hash_display}"
                                                        )),
                                                ),
                                        )
                                        .when(!hash.is_empty(), |this| {
                                            this.child(ControlPanelView::build_button_dynamic_id(
                                                ("btn-update-copy-sha", idx),
                                                if copied { "已复制" } else { "复制" },
                                                PanelBtnStyle::Ghost,
                                                true,
                                                palette,
                                                cx,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.copy_hash(
                                                        name_for_copy.clone(),
                                                        hash_for_copy.clone(),
                                                        cx,
                                                    );
                                                }),
                                            ))
                                        })
                                },
                            )),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .px(px(12.))
                            .py(px(10.))
                            .gap(px(8.))
                            .rounded(px(8.))
                            .bg(palette.info_bg)
                            .border_1()
                            .border_color(palette.info_border)
                            .items_center()
                            .child(
                                Icon::new(LucideIcon::ShieldCheck)
                                    .size(px(15.))
                                    .text_color(palette.info_fg)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.))
                                    .line_height(px(17.))
                                    .text_color(palette.text_secondary)
                                    .child("本工具不会自动下载或覆盖可执行文件。请点击下方按钮前往官方 GitHub Releases，核对 SHA-256 后手动更新。"),
                            ),
                    ),
            )
            .child(
                // Pinned footer
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(20.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(palette.hairline)
                    .bg(palette.surface_subtle)
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        ControlPanelView::build_button(
                            "btn-update-disable-auto",
                            "关闭自动检查",
                            PanelBtnStyle::Ghost,
                            !self.busy,
                            palette,
                            cx,
                            cx.listener(|this, _, window, cx| this.disable_auto_check(window, cx)),
                        )
                        .accessibility_id("update.window.disable_auto"),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                ControlPanelView::build_button(
                                    "btn-update-dismiss",
                                    "忽略此版本",
                                    PanelBtnStyle::Secondary,
                                    !self.busy,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, window, cx| {
                                        this.dismiss_version(window, cx)
                                    }),
                                )
                                .accessibility_id("update.window.dismiss"),
                            )
                            .child(
                                ControlPanelView::build_button(
                                    "btn-update-open-releases",
                                    "前往 GitHub Releases",
                                    PanelBtnStyle::Primary,
                                    !self.busy,
                                    palette,
                                    cx,
                                    cx.listener(|this, _, _, cx| this.open_releases(cx)),
                                )
                                .accessibility_id("update.window.open_releases"),
                            ),
                    ),
            )
    }
}

impl ControlPanelView {
    pub fn update_state(&self) -> &UpdateState {
        &self.update
    }

    pub fn set_url_open_handler_for_test(&mut self, handler: UrlOpenHandler) {
        self.url_open_handler = handler;
    }

    pub fn update_window_handle_for_test(&self) -> Option<AnyWindowHandle> {
        self.update_window_handle
    }

    pub fn start_background_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Seed settings, components, CLI integration, and cached update state without blocking the window frame.
        self.reload_settings_all(Vec::new(), window, cx);
        self.reload_runtime_components(cx);
        self.reload_cli_integration(cx);

        let dispatcher = self.settings_dispatcher.clone();
        let current = env!("CARGO_PKG_VERSION").to_string();
        cx.spawn(async move |this, cx| {
            let (settings_res, update_res) = cx
                .background_executor()
                .spawn(async move {
                    let s = dispatcher("GetSettings", json!({}));
                    let u = dispatcher("GetUpdateState", json!({ "current_version": current }));
                    (s, u)
                })
                .await;

            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    let mut auto_check = true;
                    if let Ok(val) = settings_res
                        && val["ok"].as_bool() == Some(true)
                        && let Some(enabled) = val
                            .pointer("/data/requested/settings/update/auto_check")
                            .or_else(|| val.pointer("/data/effective/update/auto_check"))
                            .and_then(Value::as_bool)
                    {
                        auto_check = enabled;
                    }
                    if let Ok(st) = UpdateStatus::parse_from_envelope(update_res) {
                        panel.update.apply_loaded_status(st);
                    }
                    if auto_check {
                        panel.check_app_update(false, cx);
                    }
                    panel.sync_update_check_timer(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn sync_update_check_timer(&mut self, cx: &mut Context<Self>) {
        let auto_check = self
            .settings
            .requested
            .as_ref()
            .or(self.settings.effective.as_ref())
            .map(|s| s.update.auto_check)
            .unwrap_or(self.settings.baseline.update_auto_check);
        if !auto_check {
            self.update_check_timer_gen = self.update_check_timer_gen.wrapping_add(1);
            self._update_check_timer = None;
            return;
        }
        if self._update_check_timer.is_some() {
            return;
        }
        self.update_check_timer_gen = self.update_check_timer_gen.wrapping_add(1);
        let my_gen = self.update_check_timer_gen;
        self._update_check_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(15 * 60))
                    .await;
                let keep = match this.upgrade() {
                    Some(entity) => entity.update(cx, |panel, cx| {
                        if panel.update_check_timer_gen != my_gen {
                            return false;
                        }
                        let enabled = panel
                            .settings
                            .requested
                            .as_ref()
                            .or(panel.settings.effective.as_ref())
                            .map(|s| s.update.auto_check)
                            .unwrap_or(panel.settings.baseline.update_auto_check);
                        let interval_h = panel
                            .settings
                            .requested
                            .as_ref()
                            .or(panel.settings.effective.as_ref())
                            .map(|s| s.update.check_interval_hours)
                            .unwrap_or(6);
                        if !enabled {
                            panel.update_check_timer_gen =
                                panel.update_check_timer_gen.wrapping_add(1);
                            panel._update_check_timer = None;
                            return false;
                        }
                        if panel.update.is_check_due(interval_h, current_epoch_ms()) {
                            panel.check_app_update(false, cx);
                        }
                        true
                    }),
                    None => false,
                };
                if !keep {
                    break;
                }
            }
        }));
    }

    pub fn check_app_update(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.update.checking {
            return;
        }
        self.update.checking = true;
        if force {
            self.update.manual_feedback =
                Some((SemanticTone::Info, "正在检查 GitHub Releases…".to_string()));
        }
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let current = env!("CARGO_PKG_VERSION").to_string();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    dispatcher(
                        "CheckAppUpdate",
                        json!({
                            "force": force,
                            "current_version": current,
                        }),
                    )
                })
                .await;

            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    panel.update.checking = false;
                    match UpdateStatus::parse_from_envelope(res) {
                        Ok(status) => {
                            let tag = status.display_latest_tag();
                            let has_update = status.update_available;
                            let dismissed = status.dismissed;
                            panel.update.apply_loaded_status(status);
                            if force {
                                panel.update.manual_feedback = Some(if has_update && !dismissed {
                                    (
                                        SemanticTone::Info,
                                        format!("发现新版本 {tag}，点击标题栏提示条或「查看更新日志」浏览详情。"),
                                    )
                                } else if has_update && dismissed {
                                    (
                                        SemanticTone::Neutral,
                                        format!("检测到 {tag}，当前已忽略此版本。"),
                                    )
                                } else {
                                    (
                                        SemanticTone::Success,
                                        "当前已是最新版本。".to_string(),
                                    )
                                });
                            }
                        }
                        Err(err) => {
                            // Background checks fail silently without interrupting the user.
                            if force {
                                panel.update.manual_feedback =
                                    Some((SemanticTone::Warning, err.display_body()));
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn open_update_notes_window(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.update_window_handle {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                return;
            }
            self.update_window_handle = None;
        }
        if self.update_window_opening {
            return;
        }
        self.update_window_opening = true;
        let status = self.update.status.clone();
        let parent = cx.entity().downgrade();
        let settings_dispatcher = self.settings_dispatcher.clone();
        let url_open_handler = self.url_open_handler.clone();
        let title_tag = status.display_latest_tag();
        let window_title = format!("发现新版本 {title_tag} · 更新日志");

        let bounds = Bounds::centered(
            None,
            size(px(UPDATE_WINDOW_WIDTH), px(UPDATE_WINDOW_HEIGHT)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(
                px(UPDATE_WINDOW_MIN_WIDTH),
                px(UPDATE_WINDOW_MIN_HEIGHT),
            )),
            focus: true,
            ..Default::default()
        };
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title(&window_title);
            cx.new(|_| {
                UpdateNotesWindow::new(status, parent, settings_dispatcher, url_open_handler)
            })
        });
        let parent_weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = opening.await;
            let _ = parent_weak.update(cx, |panel, cx| {
                panel.update_window_opening = false;
                if let Ok((handle, _)) = result {
                    panel.update_window_handle = Some(handle);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_url_open_handler_default(&mut self) {
        self.url_open_handler = default_url_open_handler();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_release_url_and_component_url_allowlists() {
        assert_eq!(
            validate_trusted_release_url(None).unwrap(),
            TRUSTED_RELEASES_FALLBACK_URL
        );
        assert!(
            validate_trusted_release_url(Some(
                "https://github.com/grshlogan/antigravity-grsh-launcher/releases/tag/v0.8.0"
            ))
            .is_ok()
        );
        assert!(validate_trusted_release_url(Some("https://evil.example/v0.8.0")).is_err());
        assert!(
            validate_trusted_release_url(Some(
                "https://github.com/other/antigravity-grsh-launcher/releases"
            ))
            .is_err()
        );
        assert!(
            validate_trusted_release_url(Some(
                "http://github.com/grshlogan/antigravity-grsh-launcher/releases"
            ))
            .is_err()
        );

        assert!(validate_official_component_url("https://nodejs.org/dist/v24.22.0/").is_ok());
        assert!(validate_official_component_url("https://www.mozilla.org/firefox/all/").is_ok());
        assert!(validate_official_component_url("https://antigravity.google/download").is_ok());
        assert!(validate_official_component_url("https://ghfast.top/mirror.zip").is_err());
        assert!(validate_official_component_url("http://github.com/a/b").is_err());
        assert!(validate_official_component_url("https://user@github.com/a/b").is_err());
        assert!(
            validate_trusted_release_url(Some(
                r"https://github.com/grshlogan/antigravity-grsh-launcher\..\other"
            ))
            .is_err()
        );
        assert!(
            validate_trusted_release_url(Some(
                "https://github.com/grshlogan/antigravity-grsh-launcher/releases/../settings"
            ))
            .is_err()
        );
        assert!(
            validate_trusted_release_url(Some(
                "https://github.com/grshlogan/antigravity-grsh-launcher/releases/%2e%2e/settings"
            ))
            .is_err()
        );
        assert!(validate_official_component_url(r"https://github.com/a\b").is_err());
        assert!(validate_official_component_url("https://github.com/a/../b").is_err());
        assert!(validate_official_component_url("https://nodejs.org/dist/%2e%2e/secret").is_err());
    }

    #[test]
    fn update_pill_visibility_and_due_check_logic() {
        let mut st = UpdateStatus {
            current_version: "0.7.4".into(),
            latest_version: Some("0.8.0".into()),
            latest_tag: Some("v0.8.0".into()),
            update_available: true,
            dismissed: false,
            checked_at_ms: Some(1_000_000),
            ..Default::default()
        };
        assert!(st.should_show_pill());
        assert_eq!(st.display_latest_tag(), "v0.8.0");

        st.dismissed = true;
        assert!(!st.should_show_pill());

        let state = UpdateState {
            loaded: true,
            checking: false,
            status: st,
            manual_feedback: None,
        };
        assert!(!state.is_check_due(6, 1_000_000 + 3_600_000));
        assert!(state.is_check_due(6, 1_000_000 + 6 * 3_600_000));
    }
}
