use crate::{
    backend::Action,
    model::ProxyProfileSummary,
    panel::{ControlPanelView, PanelBtnStyle},
    settings_state::{
        IntegrityFileRow, ParsedEnvelope, ProfileRow, SaveItemResult, SavingProgress,
        SettingsBanner, SettingsErrorDetail, SettingsModal, SettingsTab, TargetPreset,
        delete_confirmation_matches, integrity_mode_str, map_error_field_to_keys, parse_envelope,
        preview_renamed_path, save_value_preview, short_hash, suggest_proxy_profile_id,
        validate_profile_rename_name,
    },
    state::SemanticTone,
    theme::PanelPalette,
};
use ag_settings::IntegrityMode;
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, ElementId, Entity, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Toggled,
    Window,
    assets::IconName as LucideIcon,
    base::Button as BaseButton,
    component::{
        ActiveTheme as _, Disableable as _, Icon,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputContentType, InputEvent, InputState},
        live_region::LiveRegion,
        scroll::ScrollableElement as _,
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use serde_json::{Value, json};
use std::collections::HashMap;

pub const SCALAR_INPUT_KEYS: [&str; 45] = [
    "lifecycle.start_timeout_ms",
    "lifecycle.stop_timeout_ms",
    "lifecycle.retry_interval_ms",
    "lifecycle.retries",
    "lifecycle.lock_timeout_ms",
    "lifecycle.control_timeout_ms",
    "proxy.firefox_port",
    "proxy.app_port",
    "proxy.controller_port",
    "proxy.profiles_dir",
    "paths.mihomo",
    "paths.firefox",
    "paths.app",
    "paths.cli",
    "paths.node",
    "paths.runtime",
    "paths.state",
    "paths.logs",
    "portable.home_dir",
    "portable.host_dir_links",
    "update.check_interval_hours",
    "update.proxy_url",
    "bootstrap.proxy_url",
    "monitor.status_interval_ms",
    "monitor.metrics_interval_ms",
    "monitor.connect_timeout_ms",
    "monitor.request_timeout_ms",
    "monitor.probe_url",
    "monitor.probe_connect_timeout_ms",
    "monitor.probe_timeout_ms",
    "langpack.directory",
    "langpack.http_timeout_ms",
    "langpack.command_timeout_ms",
    "langpack.connect_timeout_ms",
    "langpack.poll_interval_ms",
    "langpack.heartbeat_timeout_ms",
    "langpack.failure_limit",
    "langpack.stop_timeout_ms",
    "firefox.new_profiles_dir",
    "hotspot.normal_dns",
    "hotspot.ssid",
    "hotspot.passphrase",
    "hotspot.fallback_mixed_port",
    "hotspot.controller_port",
    "hotspot.tun_device",
];

pub struct SettingsInputs {
    pub fields: HashMap<&'static str, Entity<InputState>>,
    pub modal_profile_id: Entity<InputState>,
    pub modal_profile_name: Entity<InputState>,
    pub modal_profile_path: Entity<InputState>,
    pub modal_rename_name: Entity<InputState>,
    pub modal_delete_confirm: Entity<InputState>,
    pub modal_relocate_path: Entity<InputState>,
    pub modal_proxy_id: Entity<InputState>,
    pub modal_proxy_name: Entity<InputState>,
    pub modal_proxy_config: Entity<InputState>,
    pub modal_proxy_target_group: Entity<InputState>,
    pub modal_proxy_rename_name: Entity<InputState>,
    pub modal_proxy_delete_confirm: Entity<InputState>,
    pub modal_component_import_path: Entity<InputState>,
}

impl SettingsInputs {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<ControlPanelView>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Self {
        let mut fields = HashMap::with_capacity(SCALAR_INPUT_KEYS.len());
        for key in SCALAR_INPUT_KEYS {
            let entity = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                if key == "hotspot.passphrase" {
                    state = state.placeholder("留空不修改；输入 8–63 位可见 ASCII 更新口令");
                    state.set_masked(true, window, cx);
                } else if key == "hotspot.normal_dns" {
                    state = state.placeholder("223.5.5.5 或 路由器IP:53");
                } else if key == "portable.home_dir" {
                    state = state.placeholder("默认: data/antigravity-home");
                } else if key == "update.check_interval_hours" {
                    state = state.placeholder("1–168 小时，默认 6");
                } else if key == "update.proxy_url" || key == "bootstrap.proxy_url" {
                    state =
                        state.placeholder("可选，如 socks5h://127.0.0.1:7890（含凭据自动掩码）");
                    state.set_masked(true, window, cx);
                }
                state
            });
            let sub = cx.subscribe_in(
                &entity,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let val = input.read(cx).value().to_string();
                        this.on_settings_field_changed(key, val, cx);
                    }
                },
            );
            subscriptions.push(sub);
            fields.insert(key, entity);
        }

        let modal_profile_id =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如: work-b（字母/数字/-/_）"));
        let modal_profile_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如: 独立工作环境 B"));
        let modal_profile_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如: data/firefox-profiles/work-b")
        });
        let modal_rename_name = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如: work_us（仅限 1–64 位 ASCII）")
        });
        let rename_sub = cx.subscribe_in(
            &modal_rename_name,
            window,
            |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let val = input.read(cx).value().to_string();
                    this.on_rename_modal_input_changed(val, cx);
                }
            },
        );
        subscriptions.push(rename_sub);

        let modal_delete_confirm =
            cx.new(|cx| InputState::new(window, cx).placeholder("请精确输入目标目录名以解锁删除"));
        let delete_sub = cx.subscribe_in(
            &modal_delete_confirm,
            window,
            |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let val = input.read(cx).value().to_string();
                    this.on_delete_confirm_input_changed(val, cx);
                }
            },
        );
        subscriptions.push(delete_sub);

        let modal_relocate_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如: data/firefox-profiles/restored")
        });
        let relocate_sub = cx.subscribe_in(
            &modal_relocate_path,
            window,
            |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let val = input.read(cx).value().to_string();
                    this.on_relocate_path_input_changed(val, cx);
                }
            },
        );
        subscriptions.push(relocate_sub);

        let modal_proxy_id = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如: main_exit（ASCII 字母/数字/-/_）")
        });
        let modal_proxy_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如: 主线代理配置"));
        let modal_proxy_config =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如: data/proxy/main.yaml"));
        let modal_proxy_target_group =
            cx.new(|cx| InputState::new(window, cx).placeholder("留空自动采用最终 MATCH 目标组"));
        let modal_proxy_rename_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入新的显示名称"));
        let proxy_rename_sub = cx.subscribe_in(
            &modal_proxy_rename_name,
            window,
            |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let val = input.read(cx).value().to_string();
                    this.on_proxy_rename_input_changed(val, cx);
                }
            },
        );
        subscriptions.push(proxy_rename_sub);

        let modal_proxy_delete_confirm = cx
            .new(|cx| InputState::new(window, cx).placeholder("请精确输入配置 ID 以解锁彻底删除"));
        let proxy_delete_sub = cx.subscribe_in(
            &modal_proxy_delete_confirm,
            window,
            |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let val = input.read(cx).value().to_string();
                    this.on_proxy_delete_confirm_changed(val, cx);
                }
            },
        );
        subscriptions.push(proxy_delete_sub);

        let modal_component_import_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入或选择 .zip / .exe / 目录的本地路径")
        });
        let comp_import_sub = cx.subscribe_in(
            &modal_component_import_path,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    if let Some(SettingsModal::ImportComponent { error, .. }) =
                        this.settings.modal.as_mut()
                    {
                        *error = None;
                    }
                    cx.notify();
                }
            },
        );
        subscriptions.push(comp_import_sub);

        Self {
            fields,
            modal_profile_id,
            modal_profile_name,
            modal_profile_path,
            modal_rename_name,
            modal_delete_confirm,
            modal_relocate_path,
            modal_proxy_id,
            modal_proxy_name,
            modal_proxy_config,
            modal_proxy_target_group,
            modal_proxy_rename_name,
            modal_proxy_delete_confirm,
            modal_component_import_path,
        }
    }

    pub fn sync_from_draft(
        &mut self,
        draft: &crate::settings_state::SettingsDraft,
        window: &mut Window,
        cx: &mut Context<ControlPanelView>,
    ) {
        for key in SCALAR_INPUT_KEYS {
            if let Some(entity) = self.fields.get(key) {
                let target = draft.get_field(key).to_string();
                if entity.read(cx).value().as_ref() != target.as_str() {
                    entity.update(cx, |state, cx| state.set_value(target, window, cx));
                }
            }
        }
    }

    pub fn clear_modal_inputs(&self, window: &mut Window, cx: &mut Context<ControlPanelView>) {
        for input in [
            &self.modal_profile_id,
            &self.modal_profile_name,
            &self.modal_profile_path,
            &self.modal_rename_name,
            &self.modal_delete_confirm,
            &self.modal_relocate_path,
            &self.modal_proxy_id,
            &self.modal_proxy_name,
            &self.modal_proxy_config,
            &self.modal_proxy_target_group,
            &self.modal_proxy_rename_name,
            &self.modal_proxy_delete_confirm,
            &self.modal_component_import_path,
        ] {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }
}

pub fn field_dom_id(key: &str) -> String {
    format!("settings-input-{}", key.replace('.', "-"))
}

impl ControlPanelView {
    pub fn on_settings_field_changed(
        &mut self,
        key: &'static str,
        value: String,
        cx: &mut Context<Self>,
    ) {
        self.settings.draft.set_field(key, value);
        self.settings.field_errors.remove(key);
        if key.starts_with("proxy.") {
            self.settings.field_errors.remove("proxy");
        }
        if key.starts_with("monitor.") {
            self.settings.field_errors.remove("monitor");
        }
        if key.starts_with("hotspot.") {
            self.settings.field_errors.remove("hotspot");
        }
        if key.starts_with("portable.") {
            self.settings.field_errors.remove("portable");
        }
        if key.starts_with("update.") {
            self.settings.field_errors.remove("update");
        }
        if key.starts_with("bootstrap.") {
            self.settings.field_errors.remove("bootstrap");
        }
        cx.notify();
    }

    pub fn reload_settings_all(
        &mut self,
        preserve_keys: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clear_banner = preserve_keys.is_empty();
        self.reload_settings_internal(preserve_keys, clear_banner, window, cx);
    }

    pub fn refresh_settings_snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let preserve_keys = self.settings.dirty_keys();
        self.reload_settings_internal(preserve_keys, false, window, cx);
    }

    fn reload_settings_internal(
        &mut self,
        preserve_keys: Vec<String>,
        clear_banner: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.loading {
            return;
        }
        self.settings.loading = true;
        if preserve_keys.is_empty() && clear_banner {
            self.settings.field_errors.clear();
            self.settings.last_batch_results.clear();
        }
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (settings_res, integrity_res, profiles_res, proxy_profiles_res, components_res) =
                crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let s = dispatcher("GetSettings", json!({}));
                    let i = dispatcher("GetIntegrity", json!({ "scope": "all" }));
                    let p = dispatcher("ListProfiles", json!({}));
                    let pp = dispatcher("ListProxyProfiles", json!({}));
                    let c = dispatcher("GetRuntimeComponents", json!({}));
                    (s, i, p, pp, c)
                })
                .await;

            let _ = this.update_in(cx, |panel, window, cx| {
                let saved_banner = (!clear_banner)
                    .then(|| panel.settings.banner.clone())
                    .flatten();
                panel.settings.apply_get_settings_reply(
                    settings_res,
                    &preserve_keys,
                    root.as_deref(),
                );
                if !clear_banner && panel.settings.banner.is_none() {
                    panel.settings.banner = saved_banner;
                }
                panel.settings.apply_integrity_reply(integrity_res);
                panel.settings.apply_profiles_reply(profiles_res);
                panel
                    .settings
                    .apply_proxy_profiles_reply(proxy_profiles_res);
                let _ = panel.components.apply_components_reply(components_res);
                panel.reload_cli_integration(cx);
                panel.sync_update_check_timer(cx);
                if panel.state.can_close_window() && !panel.settings.is_busy() {
                    panel.close_blocked_notice = None;
                }
                let draft_snapshot = panel.settings.draft.clone();
                panel
                    .settings_inputs
                    .sync_from_draft(&draft_snapshot, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn validate_settings_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.can_validate() {
            return;
        }
        self.settings.validating = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || { dispatcher("ValidateSettings", json!({})) })
                .await;
            let _ = this.update_in(cx, |panel, _window, cx| {
                panel.settings.validating = false;
                match parse_envelope(res) {
                    ParsedEnvelope::Ok { .. } => {
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: "静态配置校验通过".into(),
                            detail: "配置语法、端口范围与项目归属校验均通过。静态配置校验通过不代表外网出口连通或模型可用。".into(),
                        });
                        panel.state.push_activity(
                            "校验配置",
                            SemanticTone::Success,
                            "设置静态校验通过（不代表外网出口连通）。",
                        );
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        if !error.field.is_empty() {
                            panel
                                .settings
                                .field_errors
                                .insert(error.field.clone(), error.display_body());
                        }
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Danger,
                            title: error.display_headline(),
                            detail: error.display_body(),
                        });
                        panel.state.push_activity(
                            "校验配置失败",
                            SemanticTone::Danger,
                            error.display_body(),
                        );
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        let err = SettingsErrorDetail::transport(msg);
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Danger,
                            title: "校验请求失败（控制内核调用异常）".into(),
                            detail: err.display_body(),
                        });
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn save_settings_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.can_save() {
            return;
        }
        let edits = self.settings.pending_edits();
        if edits.is_empty() {
            return;
        }

        // Pre-validate numeric parse errors before invoking backend
        self.settings.field_errors.clear();
        let mut valid_edits: Vec<(String, Value)> = Vec::new();
        let mut local_failures: Vec<SaveItemResult> = Vec::new();
        for edit in edits {
            match edit.value {
                Ok(v) => valid_edits.push((edit.key, v)),
                Err(msg) => {
                    self.settings
                        .field_errors
                        .insert(edit.key.clone(), msg.clone());
                    local_failures.push(SaveItemResult {
                        key: edit.key.clone(),
                        value_preview: save_value_preview(
                            &edit.key,
                            &json!(self.settings.draft.get_field(&edit.key)),
                        ),
                        ok: false,
                        error: Some(SettingsErrorDetail {
                            code: "LOCAL_PARSE".into(),
                            field: edit.key,
                            message: msg,
                            suggestion: "请修正字段格式后重新保存。".into(),
                            is_transport: false,
                        }),
                    });
                }
            }
        }

        if !local_failures.is_empty() && valid_edits.is_empty() {
            self.settings.last_batch_results = local_failures;
            self.settings.banner = Some(SettingsBanner {
                tone: SemanticTone::Danger,
                title: "字段格式有误，尚未保存".into(),
                detail: "请检查高亮的输入项，修正后再点击保存；您的草稿已保留。".into(),
            });
            cx.notify();
            return;
        }

        let total = valid_edits.len() + local_failures.len();
        self.settings.saving = Some(SavingProgress {
            total,
            completed: local_failures.len(),
            current_key: valid_edits
                .first()
                .map(|(k, _)| k.clone())
                .unwrap_or_default(),
            results: local_failures.clone(),
        });
        self.settings.banner = None;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();

        cx.spawn_in(window, async move |this, cx| {
            let mut results = local_failures;
            let mut failed_keys: Vec<String> = results
                .iter()
                .filter(|r| !r.ok)
                .map(|r| r.key.clone())
                .collect();
            let mut any_pending_restart = false;

            for (key, value) in valid_edits {
                let key_for_ui = key.clone();
                let _ = this.update_in(cx, |panel, _, cx| {
                    if let Some(prog) = panel.settings.saving.as_mut() {
                        prog.current_key = key_for_ui;
                    }
                    cx.notify();
                });

                let disp = dispatcher.clone();
                let req_key = key.clone();
                let req_val = value.clone();
                let reply =
                    crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                        disp(
                            "UpdateSettings",
                            json!({ "key": req_key, "value": req_val }),
                        )
                    })
                    .await;

                let preview = save_value_preview(&key, &value);
                match parse_envelope(reply) {
                    ParsedEnvelope::Ok { data, .. } => {
                        if data["pending_restart"].as_bool() == Some(true) {
                            any_pending_restart = true;
                        }
                        results.push(SaveItemResult {
                            key,
                            value_preview: preview,
                            ok: true,
                            error: None,
                        });
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        failed_keys.push(key.clone());
                        results.push(SaveItemResult {
                            key,
                            value_preview: preview,
                            ok: false,
                            error: Some(error),
                        });
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        failed_keys.push(key.clone());
                        results.push(SaveItemResult {
                            key,
                            value_preview: preview,
                            ok: false,
                            error: Some(SettingsErrorDetail::transport(msg)),
                        });
                    }
                }

                let results_snapshot = results.clone();
                let _ = this.update_in(cx, |panel, _, cx| {
                    if let Some(prog) = panel.settings.saving.as_mut() {
                        prog.completed = results_snapshot.len();
                        prog.results = results_snapshot;
                    }
                    cx.notify();
                });
            }

            // Reload authoritative settings after sequential commits while preserving failed drafts.
            let disp = dispatcher.clone();
            let (settings_res, integrity_res, profiles_res, proxy_profiles_res, components_res) =
                crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let s = disp("GetSettings", json!({}));
                    let i = disp("GetIntegrity", json!({ "scope": "all" }));
                    let p = disp("ListProfiles", json!({}));
                    let pp = disp("ListProxyProfiles", json!({}));
                    let c = disp("GetRuntimeComponents", json!({}));
                    (s, i, p, pp, c)
                })
                .await;

            let _ = this.update_in(cx, |panel, window, cx| {
                panel.settings.saving = None;
                let settings_reply_ok =
                    matches!(&settings_res, Ok(val) if val["ok"].as_bool() == Some(true));
                panel.settings.apply_get_settings_reply(
                    settings_res,
                    &failed_keys,
                    root.as_deref(),
                );
                panel.settings.apply_integrity_reply(integrity_res);
                panel.settings.apply_profiles_reply(profiles_res);
                panel
                    .settings
                    .apply_proxy_profiles_reply(proxy_profiles_res);
                let _ = panel.components.apply_components_reply(components_res);
                panel.reload_cli_integration(cx);
                panel.sync_update_check_timer(cx);
                if !settings_reply_ok && any_pending_restart {
                    panel.settings.pending_restart = true;
                }
                panel.state.status.settings_pending_restart = panel.settings.pending_restart;
                if !panel.state.busy {
                    let _ = (panel.dispatcher)(Action::Refresh);
                }
                if panel.state.can_close_window() && !panel.settings.is_busy() {
                    panel.close_blocked_notice = None;
                }

                panel.settings.field_errors.clear();
                for item in &results {
                    if !item.ok
                        && let Some(err) = &item.error
                    {
                        for k in map_error_field_to_keys(&err.field, &item.key) {
                            panel.settings.field_errors.insert(k, err.display_body());
                        }
                    }
                }

                let ok_count = results.iter().filter(|r| r.ok).count();
                let fail_count = results.len() - ok_count;
                panel.settings.last_batch_results = results;

                if fail_count == 0 {
                    let restart_note = if panel.settings.pending_restart {
                        " 部分路径/端口/汉化目录修改需重启对应组件或核心后生效。"
                    } else {
                        ""
                    };
                    panel.settings.banner = Some(SettingsBanner {
                        tone: if panel.settings.pending_restart {
                            SemanticTone::Warning
                        } else {
                            SemanticTone::Success
                        },
                        title: format!("已保存 {ok_count} 项设置更改"),
                        detail: format!("已按单字段顺序原子保存至本地配置。{restart_note}"),
                    });
                    panel.state.push_activity(
                        "保存设置",
                        SemanticTone::Success,
                        format!("已保存 {ok_count} 项设置更改。{restart_note}"),
                    );
                } else {
                    let first_err = panel
                        .settings
                        .last_batch_results
                        .iter()
                        .find_map(|r| r.error.as_ref());
                    let title = if ok_count > 0 {
                        format!("部分保存失败：成功 {ok_count} 项，失败 {fail_count} 项")
                    } else {
                        first_err
                            .map(SettingsErrorDetail::display_headline)
                            .unwrap_or_else(|| format!("保存失败（{fail_count} 项未写入）"))
                    };
                    let detail = first_err
                        .map(|e| {
                            format!(
                                "{} 未成功写入的字段草稿已保留，修正后可再次保存。",
                                e.display_body()
                            )
                        })
                        .unwrap_or_else(|| "失败字段的草稿输入已保留，修正后可重试。".into());
                    panel.settings.banner = Some(SettingsBanner {
                        tone: SemanticTone::Danger,
                        title,
                        detail: detail.clone(),
                    });
                    panel
                        .state
                        .push_activity("保存设置失败", SemanticTone::Danger, detail);
                }

                let draft_snapshot = panel.settings.draft.clone();
                panel
                    .settings_inputs
                    .sync_from_draft(&draft_snapshot, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trust_integrity_scope(
        &mut self,
        scope: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.can_trust() {
            return;
        }
        self.settings.trusting = true;
        if let Some(SettingsModal::IntegrityDetail {
            submitting, error, ..
        }) = self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (trust_res, scan_res) = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let t = dispatcher("TrustFiles", json!({ "scope": scope }));
                    let i = dispatcher("GetIntegrity", json!({ "scope": "all" }));
                    (t, i)
                })
                .await;

            let _ = this.update_in(cx, |panel, _, cx| {
                panel.settings.trusting = false;
                panel.settings.apply_integrity_reply(scan_res);
                match parse_envelope(trust_res) {
                    ParsedEnvelope::Ok { .. } => {
                        panel.settings.modal = None;
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: format!("已登记 {scope} 文件信任指纹（仅静态校验）"),
                            detail: "已完成必要静态结构校验并更新 SHA-256 信任记录；此操作不证明外网出口连通、模型可用或防泄露通过。".into(),
                        });
                        panel.state.push_activity(
                            "信任同步",
                            SemanticTone::Success,
                            format!("已同步 {scope} 文件指纹（仅静态校验，不代表外网连通）。"),
                        );
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        if let Some(SettingsModal::IntegrityDetail { submitting, error: modal_err, .. }) =
                            panel.settings.modal.as_mut()
                        {
                            *submitting = false;
                            *modal_err = Some(error.clone());
                        }
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Danger,
                            title: error.display_headline(),
                            detail: error.display_body(),
                        });
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        let err = SettingsErrorDetail::transport(msg);
                        if let Some(SettingsModal::IntegrityDetail { submitting, error: modal_err, .. }) =
                            panel.settings.modal.as_mut()
                        {
                            *submitting = false;
                            *modal_err = Some(err.clone());
                        }
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Danger,
                            title: "信任同步请求失败".into(),
                            detail: err.display_body(),
                        });
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_firefox_profile(
        &mut self,
        profile_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .settings
            .can_select_profile(&self.state.status, &profile_id)
        {
            return;
        }
        self.settings.profile_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let pid = profile_id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || { dispatcher("SelectProfile", json!({ "id": pid })) })
                .await;
            let _ = this.update_in(cx, |panel, _, cx| {
                panel.settings.profile_busy = false;
                match parse_envelope(res) {
                    ParsedEnvelope::Ok { data, status, .. } => {
                        panel.settings.apply_profiles_reply(Ok(json!({ "ok": true, "data": data })));
                        panel.sync_profile_health_to_status(status);
                        if panel.state.status.firefox_selected_profile.is_empty() {
                            panel.state.status.firefox_selected_profile = profile_id.clone();
                        }
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: format!("下次启动 Firefox 目录已切换为 {profile_id}"),
                            detail: "将在下次启动隔离 Firefox 时生效；注意该目录仅隔离浏览器数据，不隔离桌面 App 或 Windows 凭据。".into(),
                        });
                        panel.state.push_activity(
                            "切换 Firefox 目录",
                            SemanticTone::Success,
                            format!("已选择 {profile_id} 作为下次启动配置目录。"),
                        );
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Danger,
                            title: error.display_headline(),
                            detail: error.display_body(),
                        });
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        let err = SettingsErrorDetail::transport(msg);
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Danger,
                            title: "切换 Firefox 目录失败".into(),
                            detail: err.display_body(),
                        });
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_create_profile_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.can_manage_profiles(&self.state.status) {
            return;
        }
        self.settings_inputs.clear_modal_inputs(window, cx);
        self.settings.modal = Some(SettingsModal::CreateProfile {
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn open_register_profile_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.can_manage_profiles(&self.state.status) {
            return;
        }
        self.settings_inputs.clear_modal_inputs(window, cx);
        self.settings.modal = Some(SettingsModal::RegisterProfile {
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn open_rename_profile_modal(
        &mut self,
        profile: ProfileRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .settings
            .can_rename_profile(&self.state.status, &profile)
        {
            return;
        }
        self.settings_inputs.clear_modal_inputs(window, cx);
        self.settings.modal = Some(SettingsModal::RenameProfile {
            profile_id: profile.id,
            profile_path: profile.path,
            was_selected: profile.selected,
            draft_name: String::new(),
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn on_rename_modal_input_changed(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(SettingsModal::RenameProfile {
            draft_name, error, ..
        }) = self.settings.modal.as_mut()
        {
            *draft_name = value;
            *error = None;
            cx.notify();
        }
    }

    pub fn set_rename_modal_input(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owned = value.to_string();
        self.settings_inputs
            .modal_rename_name
            .update(cx, |s, cx| s.set_value(owned.clone(), window, cx));
        self.on_rename_modal_input_changed(owned, cx);
    }

    pub fn rename_modal_input_value(&self, cx: &App) -> String {
        self.settings_inputs
            .modal_rename_name
            .read(cx)
            .value()
            .to_string()
    }

    pub fn open_delete_profile_modal(
        &mut self,
        profile: ProfileRow,
        default_delete_files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .settings
            .can_delete_profile(&self.state.status, &profile)
        {
            return;
        }
        self.settings_inputs.clear_modal_inputs(window, cx);
        self.settings.modal = Some(SettingsModal::DeleteProfile {
            is_healthy: profile.is_healthy(),
            profile_id: profile.id,
            profile_name: profile.name,
            profile_path: profile.path,
            delete_files: default_delete_files,
            confirm_input: String::new(),
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn set_delete_modal_mode(&mut self, delete_files: bool, cx: &mut Context<Self>) {
        if let Some(SettingsModal::DeleteProfile {
            delete_files: mode,
            submitting,
            error,
            ..
        }) = self.settings.modal.as_mut()
            && !*submitting
        {
            *mode = delete_files;
            *error = None;
            cx.notify();
        }
    }

    pub fn on_delete_confirm_input_changed(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(SettingsModal::DeleteProfile {
            confirm_input,
            error,
            ..
        }) = self.settings.modal.as_mut()
        {
            *confirm_input = value;
            *error = None;
            cx.notify();
        }
    }

    pub fn set_delete_confirm_input(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owned = value.to_string();
        self.settings_inputs
            .modal_delete_confirm
            .update(cx, |s, cx| s.set_value(owned.clone(), window, cx));
        self.on_delete_confirm_input_changed(owned, cx);
    }

    pub fn open_relocate_profile_modal(
        &mut self,
        profile: ProfileRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .settings
            .can_relocate_profile(&self.state.status, &profile)
        {
            return;
        }
        self.settings_inputs.clear_modal_inputs(window, cx);
        self.settings.modal = Some(SettingsModal::RelocateProfile {
            profile_id: profile.id,
            profile_path: profile.path,
            issue_message: profile.issue_message,
            draft_path: String::new(),
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn on_relocate_path_input_changed(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(SettingsModal::RelocateProfile {
            draft_path, error, ..
        }) = self.settings.modal.as_mut()
        {
            *draft_path = value;
            *error = None;
            cx.notify();
        }
    }

    pub fn set_relocate_path_input(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owned = value.to_string();
        self.settings_inputs
            .modal_relocate_path
            .update(cx, |s, cx| s.set_value(owned.clone(), window, cx));
        self.on_relocate_path_input_changed(owned, cx);
    }

    pub fn set_component_import_path_input(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owned = value.to_string();
        self.settings_inputs
            .modal_component_import_path
            .update(cx, |s, cx| s.set_value(owned, window, cx));
        if let Some(SettingsModal::ImportComponent { error, .. }) = self.settings.modal.as_mut() {
            *error = None;
        }
        cx.notify();
    }

    pub fn open_integrity_detail_modal(&mut self, file: IntegrityFileRow, cx: &mut Context<Self>) {
        self.settings.modal = Some(SettingsModal::IntegrityDetail {
            file,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn close_settings_modal(&mut self, cx: &mut Context<Self>) {
        let busy = match &self.settings.modal {
            Some(SettingsModal::CreateProfile { submitting, .. })
            | Some(SettingsModal::RegisterProfile { submitting, .. })
            | Some(SettingsModal::RenameProfile { submitting, .. })
            | Some(SettingsModal::DeleteProfile { submitting, .. })
            | Some(SettingsModal::RelocateProfile { submitting, .. })
            | Some(SettingsModal::RegisterProxyProfile { submitting, .. })
            | Some(SettingsModal::RenameProxyProfile { submitting, .. })
            | Some(SettingsModal::DeleteProxyProfile { submitting, .. })
            | Some(SettingsModal::IntegrityDetail { submitting, .. })
            | Some(SettingsModal::ImportComponent { submitting, .. }) => *submitting,
            Some(SettingsModal::InspectProxyProfile { .. }) | None => false,
        };
        if !busy {
            self.settings.modal = None;
            cx.notify();
        }
    }

    pub fn submit_profile_modal(
        &mut self,
        is_create: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let already_submitting = match self.settings.modal.as_ref() {
            Some(SettingsModal::CreateProfile { submitting, .. }) if is_create => *submitting,
            Some(SettingsModal::RegisterProfile { submitting, .. }) if !is_create => *submitting,
            _ => return,
        };
        if already_submitting || !self.settings.can_manage_profiles(&self.state.status) {
            return;
        }
        let id = self
            .settings_inputs
            .modal_profile_id
            .read(cx)
            .value()
            .trim()
            .to_string();
        let name = self
            .settings_inputs
            .modal_profile_name
            .read(cx)
            .value()
            .trim()
            .to_string();
        let path = self
            .settings_inputs
            .modal_profile_path
            .read(cx)
            .value()
            .trim()
            .to_string();

        if id.is_empty() {
            self.set_modal_error(SettingsErrorDetail {
                code: "PROFILE_ID".into(),
                field: "id".into(),
                message: "请填写配置目录 ID（仅限字母、数字、连字符和下划线）。".into(),
                suggestion: String::new(),
                is_transport: false,
            });
            cx.notify();
            return;
        }
        if !is_create && path.is_empty() {
            self.set_modal_error(SettingsErrorDetail {
                code: "PROFILE_PATH".into(),
                field: "path".into(),
                message: "登记已有目录时必须填写项目内的目录路径。".into(),
                suggestion: "例如：data/firefox-profiles/work-b".into(),
                is_transport: false,
            });
            cx.notify();
            return;
        }

        if let Some(
            SettingsModal::CreateProfile { submitting, error }
            | SettingsModal::RegisterProfile { submitting, error },
        ) = self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        self.settings.profile_busy = true;
        cx.notify();

        let action = if is_create {
            "CreateProfile"
        } else {
            "RegisterProfile"
        };
        let payload = json!({
            "id": id,
            "name": if name.is_empty() { id.clone() } else { name },
            "path": path,
        });
        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher(action, payload)
            })
            .await;
            let _ = this.update_in(cx, |panel, _, cx| {
                panel.settings.profile_busy = false;
                match parse_envelope(res) {
                    ParsedEnvelope::Ok { data, status, .. } => {
                        panel.settings.modal = None;
                        panel
                            .settings
                            .apply_profiles_reply(Ok(json!({ "ok": true, "data": data })));
                        panel.sync_profile_health_to_status(status);
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        let title = if is_create {
                            format!("已新建空白 Firefox 配置目录：{id}")
                        } else {
                            format!("已登记项目配置目录：{id}")
                        };
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: title.clone(),
                            detail: "未自动切换下次启动目录、未复制旧 Cookie、未执行任何账号登录。"
                                .into(),
                        });
                        panel.state.push_activity(
                            if is_create {
                                "新建 Firefox 目录"
                            } else {
                                "登记 Firefox 目录"
                            },
                            SemanticTone::Success,
                            title,
                        );
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_modal_error(error);
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_modal_error(SettingsErrorDetail::transport(msg));
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn submit_rename_profile_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((old_id, was_selected, submitting)) = (match self.settings.modal.as_ref() {
            Some(SettingsModal::RenameProfile {
                profile_id,
                was_selected,
                submitting,
                ..
            }) => Some((profile_id.clone(), *was_selected, *submitting)),
            _ => None,
        }) else {
            return;
        };
        if submitting || !self.settings.can_manage_profiles(&self.state.status) {
            return;
        }
        let candidate = self
            .settings_inputs
            .modal_rename_name
            .read(cx)
            .value()
            .to_string();
        if let Some(SettingsModal::RenameProfile { draft_name, .. }) = self.settings.modal.as_mut()
        {
            *draft_name = candidate.clone();
        }
        let new_name =
            match validate_profile_rename_name(&old_id, &candidate, &self.settings.profiles) {
                Ok(valid) => valid,
                Err(_) => {
                    cx.notify();
                    return;
                }
            };

        if let Some(SettingsModal::RenameProfile {
            submitting, error, ..
        }) = self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        self.settings.profile_busy = true;
        cx.notify();

        let payload = json!({
            "id": old_id,
            "new_name": new_name,
        });
        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (rename_res, settings_res) = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let res = dispatcher("RenameProfile", payload);
                    let ok = res
                        .as_ref()
                        .ok()
                        .and_then(|v| v["ok"].as_bool())
                        .unwrap_or(false);
                    let refreshed = if ok {
                        Some(dispatcher("GetSettings", json!({})))
                    } else {
                        None
                    };
                    (res, refreshed)
                })
                .await;

            let _ = this.update_in(cx, |panel, window, cx| {
                panel.settings.profile_busy = false;
                match parse_envelope(rename_res) {
                    ParsedEnvelope::Ok { data, status, .. } => {
                        panel.settings.modal = None;
                        panel
                            .settings
                            .apply_profiles_reply(Ok(json!({ "ok": true, "data": data })));
                        if let Some(settings_reply) = settings_res {
                            let preserve_keys = panel.settings.dirty_keys();
                            panel.settings.apply_get_settings_reply(
                                settings_reply,
                                &preserve_keys,
                                root.as_deref(),
                            );
                            let draft_snapshot = panel.settings.draft.clone();
                            panel
                                .settings_inputs
                                .sync_from_draft(&draft_snapshot, window, cx);
                        }
                        panel.sync_profile_health_to_status(status);
                        if panel.state.status.firefox_selected_profile.is_empty()
                            && (was_selected
                                || panel
                                    .settings
                                    .profiles
                                    .iter()
                                    .any(|p| p.id == new_name && p.selected))
                        {
                            panel.state.status.firefox_selected_profile = new_name.clone();
                        }
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        let title =
                            format!("已将 Firefox 配置目录「{old_id}」改名为「{new_name}」");
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: title.clone(),
                            detail: "磁盘文件夹名、配置 ID 与显示名已原子联动更新；账户数据与运行快照保持不变。".into(),
                        });
                        panel.state.push_activity(
                            "重命名 Firefox 目录",
                            SemanticTone::Success,
                            title,
                        );
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_modal_error(error);
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_modal_error(SettingsErrorDetail::transport(msg));
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_profile_health_to_status(
        &mut self,
        status_from_reply: Option<crate::model::CoreStatus>,
    ) {
        if let Some(st) = status_from_reply {
            self.state.status.firefox_selected_profile = st.firefox_selected_profile;
            self.state.status.firefox_selected_path = st.firefox_selected_path;
            self.state.status.firefox_selected_profile_valid = st.firefox_selected_profile_valid;
            self.state.status.firefox_profile_issues = st.firefox_profile_issues;
        } else {
            let selected = self.settings.profiles.iter().find(|p| p.selected);
            self.state.status.firefox_selected_profile =
                selected.map(|p| p.id.clone()).unwrap_or_default();
            self.state.status.firefox_selected_path =
                selected.map(|p| p.path.clone()).unwrap_or_default();
            self.state.status.firefox_selected_profile_valid =
                selected.is_some_and(ProfileRow::is_healthy);
            self.state.status.firefox_profile_issues = self
                .settings
                .profiles
                .iter()
                .filter(|p| !p.is_healthy())
                .map(|p| crate::model::ProfileIssue {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    path: p.path.clone(),
                    code: p.issue_code.clone(),
                    message: p.issue_message.clone(),
                    selected: p.selected,
                })
                .collect();
        }
        if self.state.status.firefox_profile_issues.is_empty() {
            self.state.profile_issue_dialog_open = false;
            self.state.dismissed_profile_issue_signature = None;
        }
    }

    pub fn submit_delete_profile_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((profile_id, delete_files, submitting)) = (match self.settings.modal.as_ref() {
            Some(SettingsModal::DeleteProfile {
                profile_id,
                delete_files,
                submitting,
                ..
            }) => Some((profile_id.clone(), *delete_files, *submitting)),
            _ => None,
        }) else {
            return;
        };
        if submitting || !self.settings.can_manage_profiles(&self.state.status) {
            return;
        }
        let confirm = self
            .settings_inputs
            .modal_delete_confirm
            .read(cx)
            .value()
            .to_string();
        if !delete_confirmation_matches(&profile_id, delete_files, &confirm) {
            cx.notify();
            return;
        }
        if let Some(SettingsModal::DeleteProfile {
            submitting, error, ..
        }) = self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        self.dispatch_delete_profile(profile_id, delete_files, true, window, cx);
    }

    pub fn delete_missing_profile_record(
        &mut self,
        profile: ProfileRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .settings
            .can_delete_profile(&self.state.status, &profile)
        {
            return;
        }
        self.dispatch_delete_profile(profile.id, false, false, window, cx);
    }

    fn dispatch_delete_profile(
        &mut self,
        profile_id: String,
        delete_files: bool,
        from_modal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.profile_busy = true;
        cx.notify();

        let payload = json!({
            "id": profile_id,
            "delete_files": delete_files,
        });
        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (delete_res, settings_res) = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let res = dispatcher("DeleteProfile", payload);
                    let ok = res
                        .as_ref()
                        .ok()
                        .and_then(|v| v["ok"].as_bool())
                        .unwrap_or(false);
                    let refreshed = if ok {
                        Some(dispatcher("GetSettings", json!({})))
                    } else {
                        None
                    };
                    (res, refreshed)
                })
                .await;

            let _ = this.update_in(cx, |panel, window, cx| {
                panel.settings.profile_busy = false;
                match parse_envelope(delete_res) {
                    ParsedEnvelope::Ok { data, status, .. } => {
                        if from_modal {
                            panel.settings.modal = None;
                        }
                        panel
                            .settings
                            .apply_profiles_reply(Ok(json!({ "ok": true, "data": data })));
                        if let Some(settings_reply) = settings_res {
                            let preserve_keys = panel.settings.dirty_keys();
                            panel.settings.apply_get_settings_reply(
                                settings_reply,
                                &preserve_keys,
                                root.as_deref(),
                            );
                            let draft_snapshot = panel.settings.draft.clone();
                            panel
                                .settings_inputs
                                .sync_from_draft(&draft_snapshot, window, cx);
                        }
                        panel.sync_profile_health_to_status(status);
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        let (title, detail) = if delete_files {
                            (
                                format!("已彻底删除 Firefox 配置目录「{profile_id}」"),
                                "磁盘目录与登记记录均已移除；若为当前选中项已自动切换至剩余可用目录。".into(),
                            )
                        } else {
                            (
                                format!("已移除 Firefox 配置目录记录「{profile_id}」"),
                                "仅移除了登记记录，未删除磁盘文件夹。".into(),
                            )
                        };
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: title.clone(),
                            detail,
                        });
                        panel.state.push_activity(
                            if delete_files {
                                "删除 Firefox 目录"
                            } else {
                                "删除目录记录"
                            },
                            SemanticTone::Success,
                            title,
                        );
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        if from_modal {
                            panel.set_modal_error(error);
                        } else {
                            panel.settings.banner = Some(SettingsBanner {
                                tone: SemanticTone::Danger,
                                title: error.display_headline(),
                                detail: error.display_body(),
                            });
                        }
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        let err = SettingsErrorDetail::transport(msg);
                        if from_modal {
                            panel.set_modal_error(err);
                        } else {
                            panel.settings.banner = Some(SettingsBanner {
                                tone: SemanticTone::Danger,
                                title: "删除 Firefox 目录记录失败".into(),
                                detail: err.display_body(),
                            });
                        }
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn submit_relocate_profile_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((profile_id, submitting)) = (match self.settings.modal.as_ref() {
            Some(SettingsModal::RelocateProfile {
                profile_id,
                submitting,
                ..
            }) => Some((profile_id.clone(), *submitting)),
            _ => None,
        }) else {
            return;
        };
        if submitting || !self.settings.can_manage_profiles(&self.state.status) {
            return;
        }
        let target_path = self
            .settings_inputs
            .modal_relocate_path
            .read(cx)
            .value()
            .trim()
            .to_string();
        if target_path.is_empty() {
            self.set_modal_error(SettingsErrorDetail {
                code: "PROFILE_PATH".into(),
                field: "path".into(),
                message: "请输入项目目录内的新文件夹路径。".into(),
                suggestion: "例如：data/firefox-profiles/restored".into(),
                is_transport: false,
            });
            cx.notify();
            return;
        }
        if let Some(SettingsModal::RelocateProfile {
            submitting, error, ..
        }) = self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        self.settings.profile_busy = true;
        cx.notify();

        let payload = json!({
            "id": profile_id,
            "path": target_path,
        });
        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (reloc_res, settings_res) =
                crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let res = dispatcher("RelocateProfile", payload);
                    let ok = res
                        .as_ref()
                        .ok()
                        .and_then(|v| v["ok"].as_bool())
                        .unwrap_or(false);
                    let refreshed = if ok {
                        Some(dispatcher("GetSettings", json!({})))
                    } else {
                        None
                    };
                    (res, refreshed)
                })
                .await;

            let _ = this.update_in(cx, |panel, window, cx| {
                panel.settings.profile_busy = false;
                match parse_envelope(reloc_res) {
                    ParsedEnvelope::Ok { data, status, .. } => {
                        panel.settings.modal = None;
                        panel
                            .settings
                            .apply_profiles_reply(Ok(json!({ "ok": true, "data": data })));
                        if let Some(settings_reply) = settings_res {
                            let preserve_keys = panel.settings.dirty_keys();
                            panel.settings.apply_get_settings_reply(
                                settings_reply,
                                &preserve_keys,
                                root.as_deref(),
                            );
                            let draft_snapshot = panel.settings.draft.clone();
                            panel
                                .settings_inputs
                                .sync_from_draft(&draft_snapshot, window, cx);
                        }
                        panel.sync_profile_health_to_status(status);
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        let title = format!("已重定向 Firefox 配置目录「{profile_id}」");
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: title.clone(),
                            detail: format!(
                                "已绑定至新路径：{target_path}；原路径未被移动或删除。"
                            ),
                        });
                        panel.state.push_activity(
                            "重定向 Firefox 目录",
                            SemanticTone::Success,
                            format!("{title} -> {target_path}"),
                        );
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_modal_error(error);
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_modal_error(SettingsErrorDetail::transport(msg));
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_register_proxy_modal(
        &mut self,
        prefill_config: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.can_manage_proxy_profiles() {
            return;
        }
        self.settings_inputs.clear_modal_inputs(window, cx);
        if let Some(config) = prefill_config {
            let suggested_id = suggest_proxy_profile_id(&config, &self.settings.proxy_profiles);
            self.settings_inputs
                .modal_proxy_id
                .update(cx, |s, cx| s.set_value(suggested_id.clone(), window, cx));
            self.settings_inputs
                .modal_proxy_name
                .update(cx, |s, cx| s.set_value(suggested_id, window, cx));
            self.settings_inputs
                .modal_proxy_config
                .update(cx, |s, cx| s.set_value(config, window, cx));
        }
        self.settings.modal = Some(SettingsModal::RegisterProxyProfile {
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn submit_register_proxy_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let submitting = matches!(
            self.settings.modal,
            Some(SettingsModal::RegisterProxyProfile {
                submitting: true,
                ..
            })
        );
        if submitting || !self.settings.can_manage_proxy_profiles() {
            return;
        }
        let id = self
            .settings_inputs
            .modal_proxy_id
            .read(cx)
            .value()
            .trim()
            .to_string();
        let name = self
            .settings_inputs
            .modal_proxy_name
            .read(cx)
            .value()
            .trim()
            .to_string();
        let config = self
            .settings_inputs
            .modal_proxy_config
            .read(cx)
            .value()
            .trim()
            .to_string();
        let target_group = self
            .settings_inputs
            .modal_proxy_target_group
            .read(cx)
            .value()
            .trim()
            .to_string();
        if !ag_settings::id_valid(&id) {
            self.set_modal_error(SettingsErrorDetail {
                code: "PROXY_PROFILE_ID".into(),
                field: "id".into(),
                message: "配置 ID 仅支持 1–64 位 ASCII 字母、数字、-、_，且不能是 Windows 保留名。"
                    .into(),
                suggestion: "例如：main_exit 或 backup-01".into(),
                is_transport: false,
            });
            cx.notify();
            return;
        }
        if config.is_empty() {
            self.set_modal_error(SettingsErrorDetail {
                code: "PROXY_PROFILE_PATH".into(),
                field: "config".into(),
                message: "请输入项目内的相对 YAML 文件路径。".into(),
                suggestion: "例如：proxy/main.yaml".into(),
                is_transport: false,
            });
            cx.notify();
            return;
        }
        let display_name = if name.is_empty() { id.clone() } else { name };
        if let Some(SettingsModal::RegisterProxyProfile { submitting, error }) =
            self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        self.settings.proxy_busy = true;
        cx.notify();

        let payload = json!({
            "id": id,
            "name": display_name,
            "config": config,
            "target_group": target_group,
        });
        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (reg_res, list_res, settings_res) = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let res = dispatcher("RegisterProxyProfile", payload);
                    let ok = res
                        .as_ref()
                        .ok()
                        .and_then(|v| v["ok"].as_bool())
                        .unwrap_or(false);
                    if ok {
                        (
                            res,
                            Some(dispatcher("ListProxyProfiles", json!({}))),
                            Some(dispatcher("GetSettings", json!({}))),
                        )
                    } else {
                        (res, None, None)
                    }
                })
                .await;

            let _ = this.update_in(cx, |panel, window, cx| {
                panel.settings.proxy_busy = false;
                match parse_envelope(reg_res) {
                    ParsedEnvelope::Ok { .. } => {
                        panel.settings.modal = None;
                        if let Some(list_reply) = list_res {
                            panel.settings.apply_proxy_profiles_reply(list_reply);
                        }
                        if let Some(settings_reply) = settings_res {
                            let preserve_keys = panel.settings.dirty_keys();
                            panel.settings.apply_get_settings_reply(
                                settings_reply,
                                &preserve_keys,
                                root.as_deref(),
                            );
                            let snap = panel.settings.draft.clone();
                            panel.settings_inputs.sync_from_draft(&snap, window, cx);
                        }
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        let title = format!("已登记代理配置「{display_name}」（{id}）");
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: title.clone(),
                            detail: format!("已通过静态安全校验并绑定 {config}，可在总览页下拉选择器中手动切换。"),
                        });
                        panel
                            .state
                            .push_activity("登记代理配置", SemanticTone::Success, title);
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_modal_error(error);
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_modal_error(SettingsErrorDetail::transport(msg));
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_rename_proxy_modal(
        &mut self,
        profile: &ProxyProfileSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.can_manage_proxy_profiles() {
            return;
        }
        self.settings_inputs.clear_modal_inputs(window, cx);
        let initial = profile.name.clone();
        self.settings_inputs
            .modal_proxy_rename_name
            .update(cx, |s, cx| s.set_value(initial.clone(), window, cx));
        self.settings.modal = Some(SettingsModal::RenameProxyProfile {
            profile_id: profile.id.clone(),
            current_name: profile.name.clone(),
            draft_name: initial,
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn on_proxy_rename_input_changed(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(SettingsModal::RenameProxyProfile {
            draft_name, error, ..
        }) = self.settings.modal.as_mut()
        {
            *draft_name = value;
            *error = None;
            cx.notify();
        }
    }

    pub fn set_proxy_rename_input(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let v = value.to_string();
        self.settings_inputs
            .modal_proxy_rename_name
            .update(cx, |s, cx| s.set_value(v.clone(), window, cx));
        self.on_proxy_rename_input_changed(v, cx);
    }

    pub fn submit_rename_proxy_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((profile_id, submitting)) = (match self.settings.modal.as_ref() {
            Some(SettingsModal::RenameProxyProfile {
                profile_id,
                submitting,
                ..
            }) => Some((profile_id.clone(), *submitting)),
            _ => None,
        }) else {
            return;
        };
        if submitting || !self.settings.can_manage_proxy_profiles() {
            return;
        }
        let new_name = self
            .settings_inputs
            .modal_proxy_rename_name
            .read(cx)
            .value()
            .trim()
            .to_string();
        if new_name.is_empty() {
            self.set_modal_error(SettingsErrorDetail {
                code: "PROXY_PROFILE_NAME".into(),
                field: "name".into(),
                message: "显示名称不能为空。".into(),
                suggestion: "请输入便于识别的配置显示名称。".into(),
                is_transport: false,
            });
            cx.notify();
            return;
        }
        if let Some(SettingsModal::RenameProxyProfile {
            submitting, error, ..
        }) = self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        self.settings.proxy_busy = true;
        cx.notify();

        let payload = json!({
            "id": profile_id,
            "name": new_name,
        });
        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (res, list_res, settings_res) =
                crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let r = dispatcher("RenameProxyProfile", payload);
                    let ok = r
                        .as_ref()
                        .ok()
                        .and_then(|v| v["ok"].as_bool())
                        .unwrap_or(false);
                    if ok {
                        (
                            r,
                            Some(dispatcher("ListProxyProfiles", json!({}))),
                            Some(dispatcher("GetSettings", json!({}))),
                        )
                    } else {
                        (r, None, None)
                    }
                })
                .await;

            let _ = this.update_in(cx, |panel, _window, cx| {
                panel.settings.proxy_busy = false;
                match parse_envelope(res) {
                    ParsedEnvelope::Ok { .. } => {
                        panel.settings.modal = None;
                        if let Some(list_reply) = list_res {
                            panel.settings.apply_proxy_profiles_reply(list_reply);
                        }
                        if let Some(settings_reply) = settings_res {
                            let preserve_keys = panel.settings.dirty_keys();
                            panel.settings.apply_get_settings_reply(
                                settings_reply,
                                &preserve_keys,
                                root.as_deref(),
                            );
                        }
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        let title =
                            format!("已更新代理配置「{profile_id}」显示名称为「{new_name}」");
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: title.clone(),
                            detail: "显示名称已保存，源 YAML 文件保持不变。".into(),
                        });
                        panel
                            .state
                            .push_activity("重命名代理配置", SemanticTone::Success, title);
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_modal_error(error);
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_modal_error(SettingsErrorDetail::transport(msg));
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_delete_proxy_modal(
        &mut self,
        profile: &ProxyProfileSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.can_delete_proxy_profile(profile) {
            return;
        }
        self.settings_inputs.clear_modal_inputs(window, cx);
        self.settings.modal = Some(SettingsModal::DeleteProxyProfile {
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            profile_config: profile.config.clone(),
            delete_file: false,
            confirm_input: String::new(),
            submitting: false,
            error: None,
        });
        cx.notify();
    }

    pub fn set_delete_proxy_mode(
        &mut self,
        delete_file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(SettingsModal::DeleteProxyProfile {
            delete_file: flag,
            confirm_input,
            submitting,
            error,
            ..
        }) = self.settings.modal.as_mut()
            && !*submitting
        {
            *flag = delete_file;
            *error = None;
            if !delete_file {
                confirm_input.clear();
                self.settings_inputs
                    .modal_proxy_delete_confirm
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            cx.notify();
        }
    }

    pub fn on_proxy_delete_confirm_changed(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(SettingsModal::DeleteProxyProfile {
            confirm_input,
            error,
            ..
        }) = self.settings.modal.as_mut()
        {
            *confirm_input = value;
            *error = None;
            cx.notify();
        }
    }

    pub fn set_proxy_delete_confirm_input(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let v = value.to_string();
        self.settings_inputs
            .modal_proxy_delete_confirm
            .update(cx, |s, cx| s.set_value(v.clone(), window, cx));
        self.on_proxy_delete_confirm_changed(v, cx);
    }

    pub fn submit_delete_proxy_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((profile_id, delete_file, submitting)) = (match self.settings.modal.as_ref() {
            Some(SettingsModal::DeleteProxyProfile {
                profile_id,
                delete_file,
                submitting,
                ..
            }) => Some((profile_id.clone(), *delete_file, *submitting)),
            _ => None,
        }) else {
            return;
        };
        if submitting || !self.settings.can_manage_proxy_profiles() {
            return;
        }
        let live_confirm = self
            .settings_inputs
            .modal_proxy_delete_confirm
            .read(cx)
            .value()
            .to_string();
        if !delete_confirmation_matches(&profile_id, delete_file, &live_confirm) {
            self.set_modal_error(SettingsErrorDetail {
                code: "CONFIRM_MISMATCH".into(),
                field: "confirm".into(),
                message: format!("请精确输入配置 ID「{profile_id}」以确认彻底删除磁盘 YAML 文件。"),
                suggestion: "或切回「仅移除登记记录，保留磁盘 YAML 文件」。".into(),
                is_transport: false,
            });
            cx.notify();
            return;
        }
        if let Some(SettingsModal::DeleteProxyProfile {
            submitting, error, ..
        }) = self.settings.modal.as_mut()
        {
            *submitting = true;
            *error = None;
        }
        self.settings.proxy_busy = true;
        cx.notify();

        let payload = json!({
            "id": profile_id,
            "delete_file": delete_file,
        });
        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (res, list_res, settings_res) =
                crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let r = dispatcher("DeleteProxyProfile", payload);
                    let ok = r
                        .as_ref()
                        .ok()
                        .and_then(|v| v["ok"].as_bool())
                        .unwrap_or(false);
                    if ok {
                        (
                            r,
                            Some(dispatcher("ListProxyProfiles", json!({}))),
                            Some(dispatcher("GetSettings", json!({}))),
                        )
                    } else {
                        (r, None, None)
                    }
                })
                .await;

            let _ = this.update_in(cx, |panel, _window, cx| {
                panel.settings.proxy_busy = false;
                match parse_envelope(res) {
                    ParsedEnvelope::Ok { .. } => {
                        panel.settings.modal = None;
                        if let Some(list_reply) = list_res {
                            panel.settings.apply_proxy_profiles_reply(list_reply);
                        }
                        if let Some(settings_reply) = settings_res {
                            let preserve_keys = panel.settings.dirty_keys();
                            panel.settings.apply_get_settings_reply(
                                settings_reply,
                                &preserve_keys,
                                root.as_deref(),
                            );
                        }
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        let detail = if delete_file {
                            "已移除登记记录并彻底删除磁盘上的源 YAML 文件。"
                        } else {
                            "已移除登记记录；磁盘上的源 YAML 文件已完整保留，可在下方重新登记。"
                        };
                        let title = format!("已删除代理配置「{profile_id}」");
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: title.clone(),
                            detail: detail.into(),
                        });
                        panel.state.push_activity(
                            "删除代理配置",
                            SemanticTone::Warning,
                            format!("{title}：{detail}"),
                        );
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.set_modal_error(error);
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        panel.set_modal_error(SettingsErrorDetail::transport(msg));
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_proxy_profile_from_settings(
        &mut self,
        profile_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self
            .settings
            .proxy_profiles
            .iter()
            .find(|p| p.id == profile_id)
            .cloned()
        else {
            return;
        };
        if !self
            .settings
            .can_select_proxy_profile(&self.state.status, &target)
        {
            return;
        }
        self.settings.proxy_busy = true;
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (res, list_res, settings_res) =
                crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                    let r = dispatcher("SelectProxyProfile", json!({ "id": profile_id }));
                    let ok = r
                        .as_ref()
                        .ok()
                        .and_then(|v| v["ok"].as_bool())
                        .unwrap_or(false);
                    if ok {
                        (
                            r,
                            Some(dispatcher("ListProxyProfiles", json!({}))),
                            Some(dispatcher("GetSettings", json!({}))),
                        )
                    } else {
                        (r, None, None)
                    }
                })
                .await;

            let _ = this.update_in(cx, |panel, _window, cx| {
                panel.settings.proxy_busy = false;
                match parse_envelope(res) {
                    ParsedEnvelope::Ok { message, .. } => {
                        if let Some(list_reply) = list_res {
                            panel.settings.apply_proxy_profiles_reply(list_reply);
                        }
                        if let Some(settings_reply) = settings_res {
                            let preserve_keys = panel.settings.dirty_keys();
                            panel.settings.apply_get_settings_reply(
                                settings_reply,
                                &preserve_keys,
                                root.as_deref(),
                            );
                        }
                        if !panel.state.busy {
                            let _ = (panel.dispatcher)(Action::Refresh);
                        }
                        let title = format!("已选择代理配置「{}」", target.display_label());
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Success,
                            title: title.clone(),
                            detail: if message.is_empty() {
                                "已保存代理配置选择，不会自动替换出口。".into()
                            } else {
                                message
                            },
                        });
                        panel
                            .state
                            .push_activity("切换代理配置", SemanticTone::Success, title);
                    }
                    ParsedEnvelope::BusinessError { error, .. } => {
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Danger,
                            title: error.display_headline(),
                            detail: error.display_body(),
                        });
                    }
                    ParsedEnvelope::TransportError(msg) => {
                        let err = SettingsErrorDetail::transport(msg);
                        panel.settings.banner = Some(SettingsBanner {
                            tone: SemanticTone::Danger,
                            title: "切换代理配置失败".into(),
                            detail: err.display_body(),
                        });
                    }
                }
                panel.clear_close_notice_if_idle();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_inspect_proxy_modal(
        &mut self,
        profile: &ProxyProfileSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.can_inspect_proxy_profile(profile) {
            return;
        }
        let profile_id = profile.id.clone();
        let expected_id = profile_id.clone();
        let profile_name = profile.display_label();
        self.settings.inspect_request_seq = self.settings.inspect_request_seq.wrapping_add(1);
        let expected_seq = self.settings.inspect_request_seq;
        self.settings.modal = Some(SettingsModal::InspectProxyProfile {
            request_seq: expected_seq,
            profile_id: profile_id.clone(),
            profile_name,
            loading: true,
            file: None,
            error: None,
            explorer_error: None,
        });
        cx.notify();

        let dispatcher = self.settings_dispatcher.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = crate::async_runtime::spawn_blocking(cx.background_executor(), move || {
                dispatcher("InspectProxyProfile", json!({ "id": profile_id }))
            })
            .await;

            let _ = this.update_in(cx, |panel, _window, cx| {
                if panel
                    .settings
                    .apply_inspect_proxy_response(expected_seq, &expected_id, res)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn reveal_inspected_proxy_in_explorer(&mut self, cx: &mut Context<Self>) {
        let abs_path = match self.settings.modal.as_ref() {
            Some(SettingsModal::InspectProxyProfile {
                file: Some(file), ..
            }) if !file.abs_path.is_empty() => file.abs_path.clone(),
            _ => return,
        };
        let result = (self.explorer_handler)(std::path::Path::new(&abs_path));
        if let Some(SettingsModal::InspectProxyProfile { explorer_error, .. }) =
            self.settings.modal.as_mut()
        {
            match result {
                Ok(()) => *explorer_error = None,
                Err(err) => *explorer_error = Some(err),
            }
        }
        cx.notify();
    }

    fn set_modal_error(&mut self, err: SettingsErrorDetail) {
        if let Some(
            SettingsModal::CreateProfile { submitting, error }
            | SettingsModal::RegisterProfile { submitting, error }
            | SettingsModal::RenameProfile {
                submitting, error, ..
            }
            | SettingsModal::DeleteProfile {
                submitting, error, ..
            }
            | SettingsModal::RelocateProfile {
                submitting, error, ..
            }
            | SettingsModal::RegisterProxyProfile { submitting, error }
            | SettingsModal::RenameProxyProfile {
                submitting, error, ..
            }
            | SettingsModal::DeleteProxyProfile {
                submitting, error, ..
            }
            | SettingsModal::IntegrityDetail {
                submitting, error, ..
            },
        ) = self.settings.modal.as_mut()
        {
            *submitting = false;
            *error = Some(err);
        }
    }

    pub fn render_settings_page(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (badge_tone, badge_label) = self.settings.header_badge(&self.state.status);
        let dirty_edits = self.settings.pending_edits();
        let dirty_count = dirty_edits.len();
        let save_label: SharedString = if let Some(prog) = &self.settings.saving {
            format!("保存中 ({}/{})…", prog.completed, prog.total).into()
        } else if dirty_count > 0 {
            format!("保存更改 ({dirty_count})").into()
        } else if self.settings.is_corrupted() {
            "保存已锁定".into()
        } else {
            "保存更改".into()
        };

        let show_sticky = dirty_count > 0 || !self.settings.field_errors.is_empty();
        let live_announcement = self.settings.live_banner_announcement();

        v_flex()
            .id("page-settings")
            .relative()
            .test_support()
            .size_full()
            .min_h_0()
            .when_some(live_announcement, |this, (assertive, summary)| {
                let region = LiveRegion::new("settings-live-banner", summary)
                    .absolute()
                    .w(px(0.))
                    .h(px(0.))
                    .overflow_hidden();
                let region = if assertive {
                    region.assertive()
                } else {
                    region
                };
                this.child(region)
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .gap(px(12.))
                    .pr(px(4.))
                    .child(self.render_settings_header(
                        badge_tone,
                        badge_label,
                        save_label.clone(),
                        palette,
                        cx,
                    ))
                    .child(self.render_settings_tab_strip(palette, cx))
                    .children(self.render_settings_top_banners(palette))
                    .child(self.render_settings_body(palette, cx)),
            )
            .when(show_sticky, |this| {
                this.child(self.render_sticky_action_bar(dirty_count, save_label, palette, cx))
            })
    }

    fn render_settings_header(
        &self,
        badge_tone: SemanticTone,
        badge_label: String,
        save_label: SharedString,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("设置"),
                            )
                            .child(render_settings_pill(
                                "settings-status-badge",
                                badge_tone,
                                badge_label,
                                palette,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(palette.text_secondary)
                            .child("管理本地配置、文件校验信任与 Firefox 多配置目录 · 不改动系统代理或全局网络"),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .child(build_settings_button(
                        "btn-settings-validate",
                        "settings.action.validate",
                        "校验配置",
                        None,
                        PanelBtnStyle::Ghost,
                        self.settings.can_validate(),
                        palette,
                        cx.listener(|this, _, window, cx| this.validate_settings_now(window, cx)),
                    ))
                    .child(build_settings_button(
                        "btn-settings-reload",
                        "settings.action.reload",
                        "重新加载",
                        None,
                        PanelBtnStyle::Secondary,
                        self.settings.can_reload(),
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.reload_settings_all(Vec::new(), window, cx)
                        }),
                    ))
                    .child(build_settings_button(
                        "btn-settings-save",
                        "settings.action.save",
                        save_label,
                        None,
                        PanelBtnStyle::Primary,
                        self.settings.can_save(),
                        palette,
                        cx.listener(|this, _, window, cx| this.save_settings_changes(window, cx)),
                    )),
            )
    }

    fn render_settings_tab_strip(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .id("settings-tab-strip")
            .role(Role::TabList)
            .accessibility_id("settings.tablist")
            .aria_label("设置分类标签")
            .w_full()
            .flex_wrap()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(8.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.hairline)
            .children(
                SettingsTab::visible_for(&self.active_modules())
                    .into_iter()
                    .map(|tab| {
                        let active = self.settings.active_tab == tab;
                        BaseButton::new(tab.id())
                            .role(Role::Tab)
                            .accessibility_id(tab.accessibility_id())
                            .accessibility_label(tab.label())
                            .aria_selected(active)
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(if active {
                                gpui_kit::FontWeight::SEMIBOLD
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .text_color(if active {
                                palette.accent_text
                            } else {
                                palette.text_secondary
                            })
                            .when(active, |this| this.bg(palette.accent_soft))
                            .hover(move |s| {
                                if active {
                                    s
                                } else {
                                    s.bg(palette.surface_subtle)
                                        .text_color(palette.text_primary)
                                }
                            })
                            .focus_visible(|s| s.border_1().border_color(palette.accent))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.settings.active_tab != tab {
                                    this.clear_cli_copied_notice();
                                }
                                this.settings.active_tab = tab;
                                if tab == SettingsTab::Components
                                    && !this.components.loaded
                                    && !this.components.loading
                                {
                                    this.reload_runtime_components(cx);
                                }
                                cx.notify();
                            }))
                            .child(tab.label())
                    }),
            )
    }

    fn render_settings_top_banners(&self, palette: PanelPalette) -> Vec<gpui_kit::AnyElement> {
        let mut out = Vec::new();

        // 1. Config corrupted banner (Danger - blocks write, preserves effective read-only)
        if let Some(err) = &self.settings.config_error {
            out.push(
                render_alert_box(
                    "settings-corrupted-alert",
                    SemanticTone::Danger,
                    format!("配置损坏 · {}（已锁定写入）", err.code),
                    format!(
                        "{} 系统不会用默认值覆盖损坏文件；修复后请点击“重新加载”。",
                        err.display_body()
                    ),
                    palette,
                )
                .into_any_element(),
            );
            out.push(
                render_alert_box(
                    "settings-corrupted-safe-note",
                    SemanticTone::Info,
                    "运行快照仍可安全读取与正常停止",
                    "配置解析失败仅锁定设置写入，不影响总览页查看当前运行状态或正常关闭应用与代理核心。",
                    palette,
                )
                .into_any_element(),
            );
            return out;
        }

        // 2. Action result / error banner
        if let Some(banner) = &self.settings.banner {
            out.push(
                render_alert_box(
                    "settings-action-banner",
                    banner.tone,
                    banner.title.clone(),
                    banner.detail.clone(),
                    palette,
                )
                .into_any_element(),
            );
        }

        // 3. Pending restart warning
        if self.settings.effective_pending_restart(&self.state.status) {
            out.push(
                render_alert_box(
                    "settings-pending-restart-alert",
                    SemanticTone::Warning,
                    "存在待重启生效的配置",
                    "已保存的程序路径、代理端口或汉化目录与当前运行快照不同。运行中的进程继续沿用启动时快照，请先正常关闭应用与浏览器并重启核心后生效。",
                    palette,
                )
                .into_any_element(),
            );
        }

        out
    }

    fn render_settings_body(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        if self.settings.loading && !self.settings.loaded {
            return self.render_loading_skeleton(palette).into_any_element();
        }
        if let Some(progress) = &self.settings.saving {
            return self
                .render_saving_progress_card(progress, palette, cx)
                .into_any_element();
        }
        if self.settings.is_corrupted() {
            return self
                .render_corrupted_effective_card(palette, cx)
                .into_any_element();
        }

        let mut col = v_flex().w_full().gap(px(12.));

        // Show partial batch save breakdown if any edit failed in the last batch
        if self.settings.last_batch_results.iter().any(|r| !r.ok) {
            col = col.child(self.render_batch_results_card(palette, cx));
        }

        let modules = self.active_modules();
        match self.settings.active_tab {
            SettingsTab::General => col.child(self.render_tab_general(palette, cx)),
            SettingsTab::PathsAndPorts => col.child(self.render_tab_paths_and_ports(palette, cx)),
            SettingsTab::Components => col.child(self.render_tab_components(palette, cx)),
            SettingsTab::Monitor => col.child(self.render_tab_monitor(palette, cx)),
            SettingsTab::Langpack if modules.app => {
                col.child(self.render_tab_langpack(palette, cx))
            }
            SettingsTab::Integrity => col.child(self.render_tab_integrity(palette, cx)),
            SettingsTab::FirefoxProfiles if modules.firefox => {
                col.child(self.render_tab_firefox(palette, cx))
            }
            SettingsTab::ProxyProfiles => col.child(self.render_tab_proxy_profiles(palette, cx)),
            SettingsTab::Hotspot if modules.hotspot => {
                col.child(self.render_tab_hotspot(palette, cx))
            }
            _ => col.child(self.render_tab_general(palette, cx)),
        }
        .into_any_element()
    }

    fn render_loading_skeleton(&self, palette: PanelPalette) -> impl IntoElement {
        settings_card_plain(
            "settings-loading-skeleton",
            "正在读取配置…",
            "正在加载本地配置、受管文件校验清单与 Firefox 配置目录列表。",
            palette,
        )
        .child(
            div()
                .w(px(260.))
                .h(px(14.))
                .rounded(px(6.))
                .bg(palette.surface_subtle),
        )
        .child(
            div()
                .w_full()
                .h(px(34.))
                .rounded(px(6.))
                .bg(palette.surface_subtle),
        )
        .child(
            div()
                .w(px(520.))
                .h(px(14.))
                .rounded(px(6.))
                .bg(palette.surface_subtle),
        )
        .child(
            div()
                .w(px(380.))
                .h(px(14.))
                .rounded(px(6.))
                .bg(palette.surface_subtle),
        )
    }

    fn render_saving_progress_card(
        &self,
        progress: &SavingProgress,
        palette: PanelPalette,
        cx: &App,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        settings_card(
            "settings-saving-progress",
            "正在逐项保存更改",
            "每次写入单个配置项并原子落盘，保存期间已锁定重载与重复提交。",
            Some(render_settings_pill(
                "saving-progress-badge",
                SemanticTone::Info,
                format!("{} / {}", progress.completed, progress.total),
                palette,
            )),
            palette,
        )
        .child(
            div()
                .font_family(mono.clone())
                .text_size(px(12.))
                .text_color(palette.accent_text)
                .child(format!("当前保存项：{}", progress.current_key)),
        )
        .child(
            v_flex()
                .w_full()
                .children(progress.results.iter().enumerate().map(|(idx, item)| {
                    let (tone, lbl) = if item.ok {
                        (SemanticTone::Success, "已写入")
                    } else {
                        (SemanticTone::Danger, "失败")
                    };
                    h_flex()
                        .id(("saving-row", idx))
                        .w_full()
                        .py(px(8.))
                        .gap(px(10.))
                        .when(idx > 0, |this| {
                            this.border_t_1().border_color(palette.hairline)
                        })
                        .items_center()
                        .child(render_settings_pill(("saving-b", idx), tone, lbl, palette))
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .text_color(palette.text_primary)
                                .child(item.key.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(mono.clone())
                                .text_size(px(11.))
                                .text_color(palette.text_muted)
                                .child(format!("= {}", item.value_preview)),
                        )
                })),
        )
    }

    fn render_batch_results_card(&self, palette: PanelPalette, cx: &App) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        settings_card_plain(
            "settings-batch-results",
            "本次保存明细",
            "已成功保存的项已写入本地配置；失败项未覆盖原值且保留了您的草稿输入。",
            palette,
        )
        .child(
            v_flex()
                .w_full()
                .children(self.settings.last_batch_results.iter().enumerate().map(
                    |(idx, item)| {
                        let (tone, badge) = if item.ok {
                            (SemanticTone::Success, "已保存".to_string())
                        } else {
                            let code = item
                                .error
                                .as_ref()
                                .map(|e| e.code.as_str())
                                .filter(|c| !c.is_empty())
                                .unwrap_or("ERROR");
                            (SemanticTone::Danger, format!("失败 · {code}"))
                        };
                        let detail = if let Some(err) = &item.error {
                            format!("{} = {} — {}", item.key, item.value_preview, err.message)
                        } else {
                            format!("{} = {}", item.key, item.value_preview)
                        };
                        h_flex()
                            .id(("batch-res", idx))
                            .w_full()
                            .py(px(7.))
                            .gap(px(8.))
                            .when(idx > 0, |this| {
                                this.border_t_1().border_color(palette.hairline)
                            })
                            .items_center()
                            .child(render_settings_pill(("batch-b", idx), tone, badge, palette))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(if item.ok {
                                        palette.text_secondary
                                    } else {
                                        palette.danger_fg
                                    })
                                    .child(detail),
                            )
                    },
                )),
        )
    }

    fn render_corrupted_effective_card(&self, palette: PanelPalette, cx: &App) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let eff = self.settings.effective.as_ref();
        let ff_port = eff
            .map(|s| s.proxy.firefox_port.to_string())
            .unwrap_or_else(|| "—".into());
        let app_port = eff
            .map(|s| s.proxy.app_port.to_string())
            .unwrap_or_else(|| "—".into());
        let ctrl_port = eff
            .map(|s| s.proxy.controller_port.to_string())
            .unwrap_or_else(|| "—".into());
        let profile = eff
            .map(|s| s.firefox.selected_profile.clone())
            .unwrap_or_else(|| "—".into());

        settings_card(
            "settings-corrupted-effective",
            "当前生效运行快照（只读）",
            "配置文件损坏期间表单已锁定写入，仅展示当前运行快照以便核对。",
            Some(render_settings_pill(
                "corrupted-ro-badge",
                SemanticTone::Neutral,
                "写入已锁定",
                palette,
            )),
            palette,
        )
        .child(
            h_flex().w_full().items_stretch().children(
                [
                    ("Firefox 代理端口", ff_port),
                    ("App 代理端口", app_port),
                    ("监控控制端口", ctrl_port),
                    ("Firefox 配置目录", profile),
                ]
                .into_iter()
                .enumerate()
                .map(|(idx, (k, v))| {
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .when(idx > 0, |this| {
                            this.pl(px(12.)).border_l_1().border_color(palette.hairline)
                        })
                        .when(idx < 3, |this| this.pr(px(12.)))
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(palette.text_muted)
                                .child(k),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(13.))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(v),
                        )
                }),
            ),
        )
    }

    // ------------------------------------------------------------
    // TAB 1: General & Lifecycle
    // ------------------------------------------------------------
    fn render_tab_general(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let expanded = self.settings.lifecycle_expanded;
        let visible_modules = self.active_modules();
        let displayed_preset = self
            .settings
            .draft
            .default_targets
            .reconcile_for(&visible_modules);
        let summary = format!(
            "启动 {}ms · 停止 {}ms · 重试 {}×{}ms · 锁 {}ms · 控制 {}ms",
            self.settings.draft.start_timeout_ms,
            self.settings.draft.stop_timeout_ms,
            self.settings.draft.retries,
            self.settings.draft.retry_interval_ms,
            self.settings.draft.lock_timeout_ms,
            self.settings.draft.control_timeout_ms,
        );

        let eff = self.settings.effective.as_ref();
        let ff_port = eff.map(|s| s.proxy.firefox_port).unwrap_or(7990);
        let app_port = eff.map(|s| s.proxy.app_port).unwrap_or(7991);
        let ctrl_port = eff.map(|s| s.proxy.controller_port).unwrap_or(7992);
        let ff_prof = if !self.active_modules().firefox {
            "未启用".into()
        } else if !self.state.status.firefox_selected_profile.is_empty() {
            self.state.status.firefox_selected_profile.clone()
        } else {
            eff.map(|s| s.firefox.selected_profile.clone())
                .unwrap_or_else(|| "default".into())
        };

        v_flex()
            .w_full()
            .gap(px(12.))
            .child(
                settings_card(
                    "card-lifecycle",
                    "常规与生命周期",
                    "默认启动目标随启动入口生效；等待与重试参数支持热加载，无需重启核心。",
                    Some(render_settings_pill(
                        "lifecycle-hot-badge",
                        SemanticTone::Neutral,
                        "热生效",
                        palette,
                    )),
                    palette,
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("默认启动目标"),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(
                                    TargetPreset::visible_for(&visible_modules)
                                        .into_iter()
                                        .map(|preset| {
                                            let active = displayed_preset == preset;
                                    let locked =
                                        self.settings.is_busy() || self.settings.is_corrupted();
                                    BaseButton::new(preset.id())
                                        .accessibility_id(preset.accessibility_id())
                                        .accessibility_label(format!(
                                            "默认启动目标：{}",
                                            preset.label()
                                        ))
                                        .aria_toggled(if active {
                                            Toggled::True
                                        } else {
                                            Toggled::False
                                        })
                                        .disabled(locked)
                                        .px(px(12.))
                                        .py(px(7.))
                                        .rounded(px(6.))
                                        .when(!locked, |this| this.cursor_pointer())
                                        .when(locked, |this| this.cursor_not_allowed().opacity(0.6))
                                        .text_size(px(12.))
                                        .font_weight(if active {
                                            gpui_kit::FontWeight::SEMIBOLD
                                        } else {
                                            gpui_kit::FontWeight::NORMAL
                                        })
                                        .bg(if active {
                                            palette.accent_soft
                                        } else {
                                            palette.surface_subtle
                                        })
                                        .text_color(if active {
                                            palette.accent_text
                                        } else {
                                            palette.text_secondary
                                        })
                                        .hover(move |s| {
                                            if active || locked {
                                                s
                                            } else {
                                                s.bg(palette.elevated)
                                                    .text_color(palette.text_primary)
                                            }
                                        })
                                        .focus_visible(|s| s.border_1().border_color(palette.accent))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.settings.is_busy()
                                                || this.settings.is_corrupted()
                                            {
                                                return;
                                            }
                                            this.settings.draft.default_targets = preset;
                                            cx.notify();
                                        }))
                                        .child(preset.label())
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.text_muted)
                                .child("关闭控制面板默认保留已启动应用与核心；各目标仍可在总览页独立启停。"),
                        ),
                )
                .child(div().w_full().h(px(1.)).bg(palette.hairline))
                .child(
                    BaseButton::new("accordion-lifecycle-timeouts")
                        .accessibility_id("settings.accordion.lifecycle_timeouts")
                        .accessibility_label("展开或折叠等待与重试参数")
                        .aria_expanded(expanded)
                        .w_full()
                        .px(px(6.))
                        .py(px(7.))
                        .gap(px(8.))
                        .rounded(px(6.))
                        .justify_between()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.surface_subtle))
                        .focus_visible(|s| s.border_1().border_color(palette.accent))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.lifecycle_expanded = !this.settings.lifecycle_expanded;
                            this.queue_ui_preferences_save(cx);
                            cx.notify();
                        }))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .child(
                                    Icon::new(if expanded {
                                        LucideIcon::ChevronDown
                                    } else {
                                        LucideIcon::ChevronRight
                                    })
                                    .size(px(14.))
                                    .text_color(palette.text_secondary),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("等待与重试参数"),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(11.))
                                .text_color(palette.text_muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(summary),
                        ),
                )
                .when(expanded, |this| {
                    this.child(
                        v_flex()
                            .w_full()
                            .gap(px(10.))
                            .pt(px(4.))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(12.))
                                    .child(self.render_text_field(
                                        "启动等待 (ms)",
                                        "lifecycle.start_timeout_ms",
                                        "范围 1000–300000",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "正常退出等待 (ms)",
                                        "lifecycle.stop_timeout_ms",
                                        "范围 1000–300000",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "控制命令超时 (ms)",
                                        "lifecycle.control_timeout_ms",
                                        "范围 1000–900000",
                                        palette,
                                        cx,
                                    )),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(12.))
                                    .child(self.render_text_field(
                                        "轮询重试间隔 (ms)",
                                        "lifecycle.retry_interval_ms",
                                        "范围 50–10000",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "最大重试次数",
                                        "lifecycle.retries",
                                        "范围 1–1000",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "互斥锁超时 (ms)",
                                        "lifecycle.lock_timeout_ms",
                                        "范围 100–60000",
                                        palette,
                                        cx,
                                    )),
                            ),
                    )
                }),
            )
            .child(
                settings_card(
                    "card-effective-summary",
                    "生效配置与运行状态对照",
                    "快速核对当前进程实际运行快照与待重启状态。",
                    Some(render_settings_pill(
                        "summary-restart-badge",
                        if self.settings.effective_pending_restart(&self.state.status) {
                            SemanticTone::Warning
                        } else {
                            SemanticTone::Success
                        },
                        if self.settings.effective_pending_restart(&self.state.status) {
                            "有待重启项"
                        } else {
                            "无待重启项"
                        },
                        palette,
                    )),
                    palette,
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_stretch()
                        .children(
                            [
                                ("Firefox 代理端口", format!("127.0.0.1:{ff_port}")),
                                ("App 代理端口", format!("127.0.0.1:{app_port}")),
                                ("监控控制端口", format!("127.0.0.1:{ctrl_port}")),
                                ("Firefox 配置目录", ff_prof),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (k, v))| {
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .when(idx > 0, |this| {
                                        this.pl(px(12.))
                                            .border_l_1()
                                            .border_color(palette.hairline)
                                    })
                                    .when(idx < 3, |this| this.pr(px(12.)))
                                    .gap(px(3.))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(palette.text_muted)
                                            .child(k),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_size(px(12.))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(v),
                                    )
                            }),
                        ),
                ),
            )
            .child(self.render_modules_and_portable_card(palette, cx))
            .child(self.render_update_channel_card(palette, cx))
    }

    fn render_modules_and_portable_card(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locked = self.settings.is_busy() || self.settings.is_read_blocked();
        type SwitchChangeHandler = Box<dyn Fn(&bool, &mut Window, &mut App) + 'static>;
        let make_switch_row = |dom_id: &'static str,
                               title: &'static str,
                               desc: &'static str,
                               checked: bool,
                               palette: PanelPalette,
                               on_change: SwitchChangeHandler| {
            h_flex()
                .w_full()
                .py(px(6.))
                .gap(px(12.))
                .items_center()
                .justify_between()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(palette.text_muted)
                                .child(desc),
                        ),
                )
                .child(
                    Switch::new(dom_id)
                        .accessibility_label(title)
                        .checked(checked)
                        .disabled(locked)
                        .color(palette.success_fg)
                        .on_change(move |val, window, cx| on_change(val, window, cx)),
                )
        };

        settings_card(
            "card-modules-portable",
            "模块与便携模式",
            "按需启用可选模块并控制独立便携数据目录；保存模块开关后，总览入口与设置子页会即时显现或隐藏。",
            Some(render_settings_pill(
                "modules-portable-badge",
                SemanticTone::Info,
                if self.settings.draft.portable_enabled {
                    "便携模式已开启"
                } else {
                    "沿用系统用户目录"
                },
                palette,
            )),
            palette,
        )
        .child(make_switch_row(
            "switch-module-app",
            "桌面端应用模块",
            "开启后显示 Antigravity 桌面端启停与汉化入口；关闭后进入纯 CLI 模式（仅需专属核心与命令行组件）。",
            self.settings.draft.module_app,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.module_app = *checked;
                    this.settings.draft.reconcile_default_targets_for_modules();
                    cx.notify();
                }
            })),
        ))
        .child(make_switch_row(
            "switch-module-hotspot",
            "受控移动热点模块",
            "开启后显示热点启停入口与热点设置页（仅在点击启停时请求按需提权）。",
            self.settings.draft.module_hotspot,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.module_hotspot = *checked;
                    cx.notify();
                }
            })),
        ))
        .child(make_switch_row(
            "switch-module-firefox",
            "隔离 Firefox 模块",
            "开启后显示独立 Firefox 启停控制、配置健康检查与目录管理页。",
            self.settings.draft.module_firefox,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.module_firefox = *checked;
                    this.settings.draft.reconcile_default_targets_for_modules();
                    cx.notify();
                }
            })),
        ))
        .child(make_switch_row(
            "switch-remember-last-page",
            "记住上次使用的页面",
            "下次打开控制面板时恢复当前页面；关闭此项后从总览开始。",
            self.ui_prefs.remember_last_page,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                this.set_remember_last_page(*checked, cx);
            })),
        ))
        .child(make_switch_row(
            "switch-module-langpack",
            "界面汉化模块",
            "启动 Antigravity 时附加简体中文界面汉化宿主。",
            self.settings.draft.module_langpack,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.module_langpack = *checked;
                    cx.notify();
                }
            })),
        ))
        .child(make_switch_row(
            "switch-module-usage",
            "用量统计模块",
            "启用本地只读用量分析、会话钻取与官方额度探测接口。",
            self.settings.draft.module_usage,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.module_usage = *checked;
                    cx.notify();
                }
            })),
        ))
        .child(div().w_full().h(px(1.)).bg(palette.hairline))
        .child(make_switch_row(
            "switch-portable-enabled",
            "启用便携主目录模式",
            "开启后桌面应用与独立 CLI 均隔离到项目内目录，下次启动应用后生效。",
            self.settings.draft.portable_enabled,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.portable_enabled = *checked;
                    cx.notify();
                }
            })),
        ))
        .child(self.render_text_field(
            "便携数据目录",
            "portable.home_dir",
            "默认 data/antigravity-home，受项目归属与重解析点安全校验",
            palette,
            cx,
        ))
        .child(make_switch_row(
            "switch-portable-file-token",
            "强制文件令牌存储",
            "避免向系统凭据管理器写入登录令牌，保持便携目录自包含。",
            self.settings.draft.portable_force_file_token_storage,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.portable_force_file_token_storage = *checked;
                    cx.notify();
                }
            })),
        ))
        .child(make_switch_row(
            "switch-portable-dev-toolchains",
            "保留本机开发工具链环境变量",
            "透传宿主机 Rust 工具链路径，避免便携模式下内置终端找不到编译器。",
            self.settings.draft.portable_preserve_dev_toolchains,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.portable_preserve_dev_toolchains = *checked;
                    cx.notify();
                }
            })),
        ))
        .child(make_switch_row(
            "switch-portable-git-config",
            "继承宿主机 Git 全局配置",
            "默认关闭；开启后将宿主机全局 Git 配置路径传给桌面应用。",
            self.settings.draft.portable_inherit_git_config,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.portable_inherit_git_config = *checked;
                    cx.notify();
                }
            })),
        ))
        .child(make_switch_row(
            "switch-portable-restore-shell-host-home",
            "子终端使用宿主主目录",
            "仅对子 PowerShell / Git Bash 生效，桌面应用保持隔离。保存后无需重启专属核心。",
            self.settings.draft.portable_restore_shell_host_home,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.portable_restore_shell_host_home = *checked;
                    cx.notify();
                }
            })),
        ))
        .child(self.render_text_field(
            "宿主目录联接白名单",
            "portable.host_dir_links",
            r#"JSON 数组，例如 [".dev-tools"]；[] 表示不联接。每项只能是一个目录名；禁止路径、受保护目录（.gemini、AppData、.ssh、桌面、文档、下载等）及设备名。联接允许工具直接访问对应宿主目录。"#,
            palette,
            cx,
        ))
        .child(make_switch_row(
            "switch-portable-cli-force-auth-code",
            "CLI 拦截非授权码登录",
            "默认开启；通过 ag-cli 启动或登录时自动改走授权码登录，避免意外弹出系统默认浏览器。关闭后允许弹出浏览器 OAuth。",
            self.settings.draft.portable_cli_force_auth_code,
            palette,
            Box::new(cx.listener(|this, checked: &bool, _, cx| {
                if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                    this.settings.draft.portable_cli_force_auth_code = *checked;
                    cx.notify();
                }
            })),
        ))
    }

    fn render_update_channel_card(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locked = self.settings.is_busy() || self.settings.is_read_blocked();
        let st = &self.update.status;
        let (badge_tone, badge_label) = if self.update.checking {
            (SemanticTone::Info, "检查中…".to_string())
        } else if st.should_show_pill() {
            (
                SemanticTone::Info,
                format!("发现新版本 {}", st.display_latest_tag()),
            )
        } else if st.last_error.is_some() {
            (SemanticTone::Warning, "上次检查异常".to_string())
        } else if st.checked_at_ms.is_some() {
            (SemanticTone::Success, "已是最新".to_string())
        } else {
            (SemanticTone::Neutral, "尚未检查".to_string())
        };
        let last_checked = crate::update_window::format_checked_time(st.checked_at_ms);
        let net_mode = self.settings.draft.update_network_mode.as_str();
        let dismissed_ver = self.settings.draft.update_dismissed_version.clone();

        settings_card(
            "card-update-channel",
            "软件更新检测",
            "仅只读查询固定官方仓库 GitHub Releases，绝不自动下载或覆盖程序文件。",
            Some(render_settings_pill(
                "update-settings-status-badge",
                badge_tone,
                badge_label,
                palette,
            )),
            palette,
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.text_secondary)
                                .child(format!(
                                    "官方仓库：{} · 上次检查：{last_checked}",
                                    crate::update_window::UPDATE_REPO_DISPLAY
                                )),
                        )
                        .when_some(self.update.manual_feedback.clone(), |this, (tone, msg)| {
                            let fg = match tone {
                                SemanticTone::Success => palette.success_fg,
                                SemanticTone::Warning => palette.warning_fg,
                                SemanticTone::Danger => palette.danger_fg,
                                SemanticTone::Info => palette.accent_text,
                                SemanticTone::Neutral => palette.text_muted,
                            };
                            this.child(div().text_size(px(11.)).text_color(fg).child(msg))
                        }),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .flex_shrink_0()
                        .when(st.latest_version.is_some(), |this| {
                            this.child(build_settings_button(
                                "btn-open-update-notes-from-settings",
                                "settings.update.open_notes",
                                "查看更新日志",
                                None,
                                PanelBtnStyle::Secondary,
                                true,
                                palette,
                                cx.listener(|this, _, _, cx| this.open_update_notes_window(cx)),
                            ))
                        })
                        .child(build_settings_button(
                            "btn-check-update-now",
                            "settings.update.check_now",
                            if self.update.checking {
                                "检查中…"
                            } else {
                                "立即检查更新"
                            },
                            None,
                            PanelBtnStyle::Primary,
                            !self.update.checking && !locked,
                            palette,
                            cx.listener(|this, _, _, cx| this.check_app_update(true, cx)),
                        )),
                ),
        )
        .child(div().w_full().h(px(1.)).bg(palette.hairline))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("启动与后台自动检查更新"),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(palette.text_muted)
                                .child("离线或超时时静默跳过，不弹窗、不抢焦点。"),
                        ),
                )
                .child(
                    Switch::new("switch-update-auto-check")
                        .accessibility_label("启动与后台自动检查更新")
                        .checked(self.settings.draft.update_auto_check)
                        .disabled(locked)
                        .color(palette.success_fg)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            if !this.settings.is_busy() && !this.settings.is_read_blocked() {
                                this.settings.draft.update_auto_check = *checked;
                                cx.notify();
                            }
                        })),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(12.))
                .items_end()
                .child(self.render_text_field(
                    "自动检查间隔（小时）",
                    "update.check_interval_hours",
                    "范围 1–168 小时，默认 6",
                    palette,
                    cx,
                ))
                .child(
                    v_flex()
                        .gap(px(6.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("检查网络模式"),
                        )
                        .child(
                            h_flex()
                                .id("update-network-mode-group")
                                .p(px(2.))
                                .gap(px(2.))
                                .rounded(px(6.))
                                .bg(palette.surface_subtle)
                                .border_1()
                                .border_color(palette.hairline)
                                .children(
                                    [
                                        ("auto", "自动"),
                                        ("proxy_only", "仅走代理"),
                                        ("direct", "直连"),
                                    ]
                                    .into_iter()
                                    .map(
                                        |(mode_val, label)| {
                                            let active = net_mode == mode_val;
                                            let id = SharedString::from(format!(
                                                "btn-update-mode-{mode_val}"
                                            ));
                                            let a11y_id = SharedString::from(format!(
                                                "settings.update.mode.{mode_val}"
                                            ));
                                            BaseButton::new(id)
                                                .accessibility_id(a11y_id)
                                                .accessibility_label(format!(
                                                    "更新检查网络模式：{label}"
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
                                                    if !this.settings.is_busy()
                                                        && !this.settings.is_read_blocked()
                                                    {
                                                        this.settings.draft.update_network_mode =
                                                            mode_val.to_string();
                                                        this.settings
                                                            .field_errors
                                                            .remove("update.network_mode");
                                                        cx.notify();
                                                    }
                                                }))
                                                .child(label)
                                        },
                                    ),
                                ),
                        ),
                ),
        )
        .child(self.render_text_field(
            "备用更新代理地址（可选）",
            "update.proxy_url",
            if self
                .settings
                .has_redacted_proxy_credentials("update.proxy_url")
            {
                "当前已保存含凭据代理（已脱敏为 ***@）；保留不变不会覆盖原凭据，修改请重填完整地址或清空"
            } else {
                "核心未运行时使用；输入与保存预览自动脱敏凭据"
            },
            palette,
            cx,
        ))
        .when(!dismissed_ver.is_empty(), |this| {
            this.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(format!("当前已忽略版本：{dismissed_ver}")),
                    )
                    .child(build_settings_button(
                        "btn-update-clear-dismissed",
                        "settings.update.clear_dismissed",
                        "清除忽略",
                        None,
                        PanelBtnStyle::Ghost,
                        !locked,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.settings.draft.update_dismissed_version.clear();
                            cx.notify();
                        }),
                    )),
            )
        })
    }

    // ------------------------------------------------------------
    // TAB 2: Paths & Proxy Ports
    // ------------------------------------------------------------
    fn render_tab_paths_and_ports(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let port_helper = |key: &'static str| -> String {
            let eff = self.settings.effective_port_str(key).unwrap_or_default();
            let draft_v = self.settings.draft.get_field(key).trim();
            if !eff.is_empty() && eff != draft_v {
                format!("运行中 {eff} → 当前输入 {draft_v}（重启核心后生效）")
            } else if !eff.is_empty() {
                format!("运行中 {eff} · 与已保存一致")
            } else {
                "1024–65535，重启核心生效".into()
            }
        };
        let path_helper = |key: &'static str, note: &'static str| -> String {
            let eff = self.settings.effective_path_str(key).unwrap_or_default();
            let draft_v = self.settings.draft.get_field(key).trim();
            if !eff.is_empty() && !eff.eq_ignore_ascii_case(draft_v) {
                format!("运行中 {eff} → {draft_v}（{note}）")
            } else {
                note.into()
            }
        };

        v_flex()
            .w_full()
            .gap(px(12.))
            .child(
                settings_card(
                    "card-proxy-ports",
                    "本机代理端口",
                    "仅监听 127.0.0.1 回环，三个端口须互不相同且在 1024–65535；修改需重启核心生效。",
                    Some(render_settings_pill(
                        "proxy-restart-badge",
                        SemanticTone::Warning,
                        "修改需重启核心",
                        palette,
                    )),
                    palette,
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(12.))
                        .child(self.render_text_field(
                            "Firefox 代理端口",
                            "proxy.firefox_port",
                            &port_helper("proxy.firefox_port"),
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "App 代理端口",
                            "proxy.app_port",
                            &port_helper("proxy.app_port"),
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "监控控制端口",
                            "proxy.controller_port",
                            &port_helper("proxy.controller_port"),
                            palette,
                            cx,
                        )),
                ),
            )
            .child(
                settings_card(
                    "card-program-paths",
                    "程序路径与数据目录",
                    "仅允许项目目录内路径；禁止指向只读上游快照或备份目录。",
                    Some(render_settings_pill(
                        "paths-owned-badge",
                        SemanticTone::Neutral,
                        "受项目归属校验",
                        palette,
                    )),
                    palette,
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(12.))
                        .child(self.render_text_field(
                            "代理核心",
                            "paths.mihomo",
                            &path_helper("paths.mihomo", "重启核心后生效"),
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "隔离 Firefox",
                            "paths.firefox",
                            &path_helper("paths.firefox", "下次启动 Firefox 生效"),
                            palette,
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(12.))
                        .child(self.render_text_field(
                            "桌面客户端",
                            "paths.app",
                            &path_helper("paths.app", "下次启动 App 生效"),
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "Node 运行时",
                            "paths.node",
                            &path_helper("paths.node", "重启汉化宿主后生效"),
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "独立 CLI 工具",
                            "paths.cli",
                            &path_helper("paths.cli", "下次额度探测生效"),
                            palette,
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(12.))
                        .child(self.render_text_field(
                            "运行目录",
                            "paths.runtime",
                            &path_helper("paths.runtime", "重启核心后生效"),
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "状态目录",
                            "paths.state",
                            &path_helper("paths.state", "重启核心后生效"),
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "日志目录",
                            "paths.logs",
                            &path_helper("paths.logs", "重启后生效"),
                            palette,
                            cx,
                        )),
                ),
            )
    }

    // ------------------------------------------------------------
    // TAB 3: Monitor & Network Check
    // ------------------------------------------------------------
    fn render_tab_monitor(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(
                settings_card(
                    "card-monitor",
                    "监控与网络检查",
                    "轮询周期与出口探测超时支持热加载；静态配置校验通过不等于外网出口连通。",
                    Some(render_settings_pill(
                        "monitor-hot-badge",
                        SemanticTone::Neutral,
                        "热生效",
                        palette,
                    )),
                    palette,
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(12.))
                        .child(self.render_text_field(
                            "状态轮询 (ms)",
                            "monitor.status_interval_ms",
                            "范围 500–300000",
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "流量采样 (ms)",
                            "monitor.metrics_interval_ms",
                            "范围 100–60000",
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "监控连接超时 (ms)",
                            "monitor.connect_timeout_ms",
                            "范围 100–60000",
                            palette,
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(12.))
                        .child(self.render_text_field(
                            "监控请求超时 (ms)",
                            "monitor.request_timeout_ms",
                            "100–120000 且 ≥ 连接超时",
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "出口探测连接超时 (ms)",
                            "monitor.probe_connect_timeout_ms",
                            "范围 100–120000",
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "出口探测总超时 (ms)",
                            "monitor.probe_timeout_ms",
                            "100–300000 且 ≥ 探测连接超时",
                            palette,
                            cx,
                        )),
                )
                .child(self.render_text_field(
                    "出口探测地址",
                    "monitor.probe_url",
                    "仅允许无凭据的 https:// 地址（不含 @）",
                    palette,
                    cx,
                )),
            )
            .child(render_alert_box(
                "monitor-static-disclaimer",
                SemanticTone::Info,
                "配置校验与真实外网检查的区别",
                "点击“校验配置”或“保存更改”仅检验参数格式与范围，不代表代理链路外网连通；真实公网出口检查请在总览页点击“检查连接”。",
                palette,
            ))
    }

    // ------------------------------------------------------------
    // TAB 4: Langpack
    // ------------------------------------------------------------
    fn render_tab_langpack(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let expanded = self.settings.langpack_expanded;
        let locked = self.settings.is_busy() || self.settings.is_read_blocked();
        let summary = format!(
            "HTTP {}ms · 命令 {}ms · 心跳 {}ms > 轮询 {}ms · 失败上限 {}",
            self.settings.draft.langpack_http_timeout_ms,
            self.settings.draft.langpack_command_timeout_ms,
            self.settings.draft.langpack_heartbeat_timeout_ms,
            self.settings.draft.langpack_poll_interval_ms,
            self.settings.draft.langpack_failure_limit,
        );

        v_flex()
            .w_full()
            .gap(px(12.))
            .child(
                settings_card(
                    "card-langpack",
                    "汉化配置",
                    "修改组件目录或通信超时后，需在总览页点击“重连汉化”或重启汉化宿主才能生效。",
                    Some(render_settings_pill(
                        "langpack-restart-badge",
                        SemanticTone::Warning,
                        "修改需重启汉化宿主",
                        palette,
                    )),
                    palette,
                )
                .child(
                    h_flex()
                        .w_full()
                        .pb(px(10.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .gap(px(12.))
                        .items_center()
                        .justify_between()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("启用汉化"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(palette.text_muted)
                                        .child("启动桌面客户端时同步挂载简体中文界面组件。"),
                                ),
                        )
                        .child(
                            Switch::new("switch-langpack-enabled")
                                .accessibility_label("启用汉化")
                                .checked(self.settings.draft.langpack_enabled)
                                .disabled(locked)
                                .color(palette.success_fg)
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    if this.settings.is_busy() || this.settings.is_read_blocked() {
                                        return;
                                    }
                                    this.settings.draft.langpack_enabled = *checked;
                                    cx.notify();
                                })),
                        ),
                )
                .child(self.render_text_field(
                    "组件目录",
                    "langpack.directory",
                    "位于项目目录内，修改后需重启汉化宿主",
                    palette,
                    cx,
                ))
                .child(div().w_full().h(px(1.)).bg(palette.hairline))
                .child(
                    BaseButton::new("accordion-langpack-timeouts")
                        .accessibility_id("settings.accordion.langpack_timeouts")
                        .accessibility_label("展开或折叠通信与心跳超时")
                        .aria_expanded(expanded)
                        .w_full()
                        .px(px(6.))
                        .py(px(7.))
                        .gap(px(8.))
                        .rounded(px(6.))
                        .justify_between()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.surface_subtle))
                        .focus_visible(|s| s.border_1().border_color(palette.accent))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.langpack_expanded = !this.settings.langpack_expanded;
                            this.queue_ui_preferences_save(cx);
                            cx.notify();
                        }))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .child(
                                    Icon::new(if expanded {
                                        LucideIcon::ChevronDown
                                    } else {
                                        LucideIcon::ChevronRight
                                    })
                                    .size(px(14.))
                                    .text_color(palette.text_secondary),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("通信与心跳超时"),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono)
                                .text_size(px(11.))
                                .text_color(palette.text_muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(summary),
                        ),
                )
                .when(expanded, |this| {
                    this.child(
                        v_flex()
                            .w_full()
                            .gap(px(10.))
                            .pt(px(4.))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(12.))
                                    .child(self.render_text_field(
                                        "HTTP 超时 (ms)",
                                        "langpack.http_timeout_ms",
                                        "100–60000",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "命令超时 (ms)",
                                        "langpack.command_timeout_ms",
                                        "100–60000",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "连接超时 (ms)",
                                        "langpack.connect_timeout_ms",
                                        "100–60000",
                                        palette,
                                        cx,
                                    )),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(12.))
                                    .child(self.render_text_field(
                                        "轮询间隔 (ms)",
                                        "langpack.poll_interval_ms",
                                        "200–60000",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "心跳过期 (ms)",
                                        "langpack.heartbeat_timeout_ms",
                                        "须大于轮询间隔",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "失败上限",
                                        "langpack.failure_limit",
                                        "1–100",
                                        palette,
                                        cx,
                                    ))
                                    .child(self.render_text_field(
                                        "停止等待 (ms)",
                                        "langpack.stop_timeout_ms",
                                        "500–60000",
                                        palette,
                                        cx,
                                    )),
                            ),
                    )
                }),
            )
            .child(render_alert_box(
                "langpack-restart-note",
                SemanticTone::Info,
                "汉化参数生效提示",
                "已运行的汉化宿主进程在启动时读取配置快照；调整启用开关、组件目录或心跳超时后，需在总览页重启汉化宿主（或重新启动 App）后生效。",
                palette,
            ))
    }

    // ------------------------------------------------------------
    // TAB 5: Integrity & Trust
    // ------------------------------------------------------------
    fn render_tab_integrity(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let changed_count = self.settings.changed_integrity_count();
        let total_files = self.settings.integrity_files.len();

        v_flex()
            .w_full()
            .gap(px(12.))
            .when(self.settings.has_nonblocking_integrity_warning(), |this| {
                this.child(render_alert_box(
                    "integrity-warn-banner",
                    SemanticTone::Warning,
                    format!("文件校验提醒（检测到 {changed_count} 份文件变化 · 非阻断）"),
                    "当前警告策略仅提示文件指纹与信任清单不同，不会停用设置页或阻断常规操作；若希望未信任文件直接拦截，请切换为严格模式。",
                    palette,
                ))
            })
            .when(self.settings.has_strict_integrity_block(), |this| {
                this.child(render_alert_box(
                    "integrity-strict-banner",
                    SemanticTone::Danger,
                    format!("严格校验拦截（{changed_count} 份文件未匹配信任清单）"),
                    "严格模式下启动受管组件前必须先核对文件变化并执行人工信任同步，或改回警告模式。",
                    palette,
                ))
            })
            .child(
                settings_card(
                    "card-integrity-policy",
                    "校验策略",
                    "对路由配置与受管组件分别设置校验级别，保存后即时生效。",
                    Some(render_settings_pill(
                        "integrity-hot-badge",
                        SemanticTone::Neutral,
                        "热生效",
                        palette,
                    )),
                    palette,
                )
                .child(
                    v_flex()
                        .w_full()
                        .child(self.render_integrity_mode_picker(
                            "路由文件策略",
                            "校验代理配置文件与路由规则的指纹变化",
                            "integrity-routes",
                            "settings.integrity.routes",
                            self.settings.draft.integrity_routes,
                            palette,
                            cx,
                            |this, mode| this.settings.draft.integrity_routes = mode,
                        ))
                        .child(div().w_full().h(px(1.)).bg(palette.hairline))
                        .child(self.render_integrity_mode_picker(
                            "组件文件策略",
                            "校验受管核心、浏览器与汉化组件的指纹变化",
                            "integrity-components",
                            "settings.integrity.components",
                            self.settings.draft.integrity_components,
                            palette,
                            cx,
                            |this, mode| this.settings.draft.integrity_components = mode,
                        ))
                        .child(div().w_full().h(px(1.)).bg(palette.hairline))
                        .child(
                            h_flex()
                                .w_full()
                                .pt(px(10.))
                                .gap(px(12.))
                                .items_center()
                                .justify_between()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(palette.text_primary)
                                                .child("自动信任同步"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(palette.text_muted)
                                                .child("默认关闭；建议人工核对文件指纹差异后手动确认信任"),
                                        ),
                                )
                                .child(
                                    Switch::new("switch-integrity-auto-sync")
                                        .accessibility_label("自动信任同步")
                                        .checked(self.settings.draft.integrity_auto_sync)
                                        .disabled(
                                            self.settings.is_busy()
                                                || self.settings.is_read_blocked(),
                                        )
                                        .color(palette.success_fg)
                                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                            if this.settings.is_busy()
                                                || this.settings.is_read_blocked()
                                            {
                                                return;
                                            }
                                            this.settings.draft.integrity_auto_sync = *checked;
                                            cx.notify();
                                        })),
                                ),
                        ),
                ),
            )
            .child(
                settings_card(
                    "card-integrity-files",
                    "受管文件变化清单",
                    &format!("共检查 {total_files} 份受管文件：{changed_count} 份变化或缺失。"),
                    Some(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(build_settings_button(
                                "btn-integrity-rescan",
                                "settings.integrity.rescan",
                                "重新扫描",
                                None,
                                PanelBtnStyle::Ghost,
                                self.settings.can_reload(),
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    let dirty = this.settings.dirty_keys();
                                    this.reload_settings_all(dirty, window, cx);
                                }),
                            ))
                            .child(build_settings_button(
                                "btn-trust-routes",
                                "settings.integrity.trust_routes",
                                "信任路由",
                                None,
                                PanelBtnStyle::Secondary,
                                self.settings.can_trust(),
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    this.trust_integrity_scope("routes", window, cx);
                                }),
                            ))
                            .child(build_settings_button(
                                "btn-trust-components",
                                "settings.integrity.trust_components",
                                "信任组件",
                                None,
                                PanelBtnStyle::Secondary,
                                self.settings.can_trust(),
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    this.trust_integrity_scope("components", window, cx);
                                }),
                            )),
                    ),
                    palette,
                )
                .child(
                    v_flex()
                        .w_full()
                        .child(
                            h_flex()
                                .w_full()
                                .px(px(8.))
                                .pb(px(8.))
                                .gap(px(8.))
                                .border_b_1()
                                .border_color(palette.hairline)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_muted)
                                        .child("相对路径"),
                                )
                                .child(
                                    div()
                                        .w(px(86.))
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_muted)
                                        .child("作用域"),
                                )
                                .child(
                                    div()
                                        .w(px(96.))
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_muted)
                                        .child("状态"),
                                )
                                .child(
                                    div()
                                        .w(px(195.))
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_muted)
                                        .child("SHA-256 摘要"),
                                )
                                .child(
                                    div()
                                        .w(px(82.))
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_muted)
                                        .child("操作"),
                                ),
                        )
                        .when(self.settings.integrity_files.is_empty(), |this| {
                            this.child(
                                div()
                                    .px(px(8.))
                                    .py(px(14.))
                                    .text_size(px(12.))
                                    .text_color(palette.text_muted)
                                    .child("暂无受管文件扫描结果，可点击“重新扫描”拉取。"),
                            )
                        })
                        .children(self.settings.integrity_files.iter().enumerate().map(
                            |(idx, file)| {
                                let highlighted = file.changed || file.missing;
                                let (tone, st_label) = if file.missing {
                                    (SemanticTone::Danger, "缺失")
                                } else if file.changed {
                                    (SemanticTone::Warning, "指纹变化")
                                } else {
                                    (SemanticTone::Success, "已信任")
                                };
                                let hash_text = if file.missing {
                                    "文件缺失".to_string()
                                } else if file.changed {
                                    format!(
                                        "{} → {}",
                                        if file.recorded_sha256.is_empty() {
                                            "未登记".into()
                                        } else {
                                            short_hash(&file.recorded_sha256)
                                        },
                                        short_hash(&file.current_sha256)
                                    )
                                } else {
                                    short_hash(&file.current_sha256)
                                };
                                let file_clone = file.clone();

                                h_flex()
                                    .id(("integrity-row", idx))
                                    .w_full()
                                    .px(px(8.))
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .when(idx > 0, |this| {
                                        this.border_t_1().border_color(palette.hairline)
                                    })
                                    .when(file.missing, |this| {
                                        this.bg(palette.danger_bg).rounded(px(6.))
                                    })
                                    .when(!file.missing && file.changed, |this| {
                                        this.bg(palette.warning_bg).rounded(px(6.))
                                    })
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono.clone())
                                            .text_size(px(12.))
                                            .text_color(palette.text_primary)
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(file.display_path.clone()),
                                    )
                                    .child(
                                        div()
                                            .w(px(86.))
                                            .flex_shrink_0()
                                            .font_family(mono.clone())
                                            .text_size(px(11.))
                                            .text_color(palette.text_secondary)
                                            .child(file.scope.clone()),
                                    )
                                    .child(div().w(px(96.)).flex_shrink_0().child(
                                        render_settings_pill(
                                            ("int-badge", idx),
                                            tone,
                                            st_label,
                                            palette,
                                        ),
                                    ))
                                    .child(
                                        div()
                                            .w(px(195.))
                                            .flex_shrink_0()
                                            .font_family(mono.clone())
                                            .text_size(px(11.))
                                            .text_color(if highlighted {
                                                palette.warning_fg
                                            } else {
                                                palette.text_muted
                                            })
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(hash_text),
                                    )
                                    .child(div().w(px(82.)).flex_shrink_0().child(
                                        if highlighted {
                                            build_settings_button(
                                                ("btn-int-detail", idx),
                                                format!("settings.integrity.detail.{idx}"),
                                                "查看详情",
                                                Some(
                                                    format!(
                                                        "查看 {} 变化详情",
                                                        file.display_path
                                                    )
                                                    .into(),
                                                ),
                                                PanelBtnStyle::Ghost,
                                                !self.settings.is_busy(),
                                                palette,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.open_integrity_detail_modal(
                                                        file_clone.clone(),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .into_any_element()
                                        } else {
                                            div()
                                                .px(px(6.))
                                                .text_size(px(12.))
                                                .text_color(palette.text_muted)
                                                .child("—")
                                                .into_any_element()
                                        },
                                    ))
                            },
                        )),
                )
            )
            .child(render_alert_box(
                "integrity-boundary-note",
                SemanticTone::Info,
                "信任同步安全边界说明",
                "人工信任同步仅在通过必要静态结构检查后登记当前文件 SHA-256（仅静态校验，不含外网连通验证），不证明公网出口连通、模型可用或 WebRTC 防泄露已通过验证。",
                palette,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_integrity_mode_picker(
        &self,
        title: &'static str,
        subtitle: &'static str,
        id_prefix: &'static str,
        a11y_prefix: &'static str,
        current: IntegrityMode,
        palette: PanelPalette,
        cx: &mut Context<Self>,
        on_select: fn(&mut ControlPanelView, IntegrityMode),
    ) -> impl IntoElement {
        h_flex()
            .w_full()
            .py(px(8.))
            .gap(px(12.))
            .items_center()
            .justify_between()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.text_muted)
                            .child(subtitle),
                    ),
            )
            .child(
                h_flex()
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded(px(6.))
                    .bg(palette.surface_subtle)
                    .flex_shrink_0()
                    .children(
                        [
                            (IntegrityMode::Off, "关闭"),
                            (IntegrityMode::Warn, "警告"),
                            (IntegrityMode::Strict, "严格"),
                        ]
                        .into_iter()
                        .map(|(mode, mode_cn)| {
                            let active = current == mode;
                            let locked = self.settings.is_busy() || self.settings.is_corrupted();
                            let mode_name = integrity_mode_str(mode);
                            let (bg, fg) = if active {
                                match mode {
                                    IntegrityMode::Warn => (palette.warning_bg, palette.warning_fg),
                                    IntegrityMode::Strict => (palette.danger_bg, palette.danger_fg),
                                    IntegrityMode::Off => (palette.elevated, palette.text_primary),
                                }
                            } else {
                                (gpui_kit::transparent_black(), palette.text_secondary)
                            };
                            BaseButton::new(SharedString::from(format!("{id_prefix}-{mode_name}")))
                                .accessibility_id(format!("{a11y_prefix}.{mode_name}"))
                                .accessibility_label(format!("{title}：{mode_cn}"))
                                .aria_toggled(if active {
                                    Toggled::True
                                } else {
                                    Toggled::False
                                })
                                .disabled(locked)
                                .px(px(11.))
                                .py(px(5.))
                                .rounded(px(4.))
                                .bg(bg)
                                .text_size(px(12.))
                                .font_weight(if active {
                                    gpui_kit::FontWeight::SEMIBOLD
                                } else {
                                    gpui_kit::FontWeight::NORMAL
                                })
                                .text_color(fg)
                                .when(!locked, |this| this.cursor_pointer())
                                .when(locked, |this| this.cursor_not_allowed().opacity(0.6))
                                .hover(move |s| {
                                    if active || locked {
                                        s
                                    } else {
                                        s.bg(palette.elevated).text_color(palette.text_primary)
                                    }
                                })
                                .focus_visible(|s| s.border_1().border_color(palette.accent))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.settings.is_busy() || this.settings.is_corrupted() {
                                        return;
                                    }
                                    on_select(this, mode);
                                    cx.notify();
                                }))
                                .child(mode_cn)
                        }),
                    ),
            )
    }

    // ------------------------------------------------------------
    // TAB 6: Firefox Profiles
    // ------------------------------------------------------------
    fn render_tab_firefox(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let ff_in_use = self.settings.firefox_in_use(&self.state.status);
        let running_id = self
            .settings
            .profiles
            .iter()
            .find(|p| p.running)
            .map(|p| p.id.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                (!self.state.status.firefox_running_profile.is_empty())
                    .then(|| self.state.status.firefox_running_profile.clone())
            })
            .unwrap_or_else(|| "未运行".into());
        let selected_id = self
            .settings
            .profiles
            .iter()
            .find(|p| p.selected)
            .map(|p| p.id.clone())
            .unwrap_or_default();

        v_flex()
            .w_full()
            .gap(px(12.))
            .when(ff_in_use, |this| {
                this.child(render_alert_box(
                    "firefox-in-use-alert",
                    SemanticTone::Warning,
                    format!(
                        "隔离 Firefox 正在运行（目录: {running_id}）— 目录变更已锁定"
                    ),
                    "隔离 Firefox 运行期间禁止切换、改名、重定向或删除配置目录。请先在总览页正常关闭隔离 Firefox 后再操作。",
                    palette,
                ))
            })
            .child(
                settings_card(
                    "card-firefox-profiles",
                    "已登记的 Firefox 配置目录",
                    &format!(
                        "当前运行: {running_id} · 下次启动: {} · 共 {} 个受管目录",
                        if selected_id.is_empty() { "未选择" } else { selected_id.as_str() },
                        self.settings.profiles.len()
                    ),
                    Some(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(build_settings_button(
                                "btn-register-profile",
                                "settings.firefox.register",
                                "登记项目目录",
                                None,
                                PanelBtnStyle::Secondary,
                                self.settings.can_manage_profiles(&self.state.status),
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    this.open_register_profile_modal(window, cx);
                                }),
                            ))
                            .child(build_settings_button(
                                "btn-create-profile",
                                "settings.firefox.create",
                                "新建空白目录",
                                None,
                                PanelBtnStyle::Primary,
                                self.settings.can_manage_profiles(&self.state.status),
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    this.open_create_profile_modal(window, cx);
                                }),
                            )),
                    ),
                    palette,
                )
                .when(self.settings.profiles.is_empty(), |this| {
                    this.child(render_alert_box(
                        "firefox-profiles-empty",
                        SemanticTone::Warning,
                        "当前没有已登记的 Firefox 配置目录",
                        "不影响 Antigravity App 与专属核心运行；点击右上角「新建空白目录」或「登记项目目录」添加后即可启动隔离 Firefox。",
                        palette,
                    ))
                })
                .child(
                    v_flex().w_full().children(
                        self.settings.profiles.iter().enumerate().map(|(idx, prof)| {
                            let is_healthy = prof.is_healthy();
                            let can_rename =
                                self.settings.can_rename_profile(&self.state.status, prof);
                            let can_relocate =
                                self.settings.can_relocate_profile(&self.state.status, prof);
                            let can_delete =
                                self.settings.can_delete_profile(&self.state.status, prof);
                            let can_switch = self
                                .settings
                                .can_select_profile(&self.state.status, &prof.id);
                            let prof_id = prof.id.clone();
                            let prof_for_rename = prof.clone();
                            let prof_for_relocate = prof.clone();
                            let prof_for_delete = prof.clone();
                            let _ = ff_in_use;
                            let btn_label = if prof.selected {
                                "当前已选"
                            } else {
                                "设为下次启动"
                            };
                            let issue_badge_label = if !prof.exists {
                                "目录缺失"
                            } else {
                                "归属异常"
                            };
                            let issue_detail = if prof.issue_message.is_empty() {
                                format!(
                                    "异常代码：{}（磁盘目录已被挪动、删除或缺少归属标记，不影响 App 与核心运行）",
                                    prof.issue_code
                                )
                            } else {
                                format!(
                                    "{}（{} · 不影响 App 与核心运行）",
                                    prof.issue_message, prof.issue_code
                                )
                            };

                            h_flex()
                                .id(("profile-row", idx))
                                .w_full()
                                .px(px(8.))
                                .py(px(10.))
                                .gap(px(10.))
                                .when(idx > 0, |this| {
                                    this.border_t_1().border_color(palette.hairline)
                                })
                                .when(!is_healthy, |this| {
                                    this.bg(palette.danger_bg).rounded(px(6.))
                                })
                                .when(is_healthy && prof.running, |this| {
                                    this.bg(palette.success_bg).rounded(px(6.))
                                })
                                .items_center()
                                .justify_between()
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(10.))
                                        .items_center()
                                        .child(
                                            Icon::new(if is_healthy {
                                                LucideIcon::Folder
                                            } else {
                                                LucideIcon::TriangleAlert
                                            })
                                            .size(px(16.))
                                            .text_color(if !is_healthy {
                                                palette.danger_fg
                                            } else if prof.running {
                                                palette.success_fg
                                            } else {
                                                palette.text_secondary
                                            })
                                            .flex_shrink_0(),
                                        )
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .gap(px(3.))
                                                .child(
                                                    h_flex()
                                                        .gap(px(6.))
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .text_size(px(13.))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(palette.text_primary)
                                                                .child(format!(
                                                                    "{} ({})",
                                                                    prof.name, prof.id
                                                                )),
                                                        )
                                                        .when(!is_healthy, |this| {
                                                            this.child(render_settings_pill(
                                                                ("prof-issue", idx),
                                                                SemanticTone::Danger,
                                                                issue_badge_label,
                                                                palette,
                                                            ))
                                                        })
                                                        .when(prof.running, |this| {
                                                            this.child(render_settings_pill(
                                                                ("prof-run", idx),
                                                                SemanticTone::Success,
                                                                "实际运行中",
                                                                palette,
                                                            ))
                                                        })
                                                        .when(prof.selected, |this| {
                                                            this.child(render_settings_pill(
                                                                ("prof-sel", idx),
                                                                SemanticTone::Info,
                                                                "下次启动",
                                                                palette,
                                                            ))
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(mono.clone())
                                                        .text_size(px(11.))
                                                        .text_color(palette.text_muted)
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .child(prof.path.clone()),
                                                )
                                                .when(!is_healthy, |this| {
                                                    this.child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "profile-issue-note-{}",
                                                                prof.id
                                                            )))
                                                            .test_support()
                                                            .text_size(px(11.))
                                                            .text_color(palette.danger_fg)
                                                            .child(issue_detail),
                                                    )
                                                }),
                                        ),
                                )
                                .child(if is_healthy {
                                    h_flex()
                                        .gap(px(6.))
                                        .items_center()
                                        .flex_shrink_0()
                                        .child(build_settings_button(
                                            SharedString::from(format!(
                                                "btn-rename-profile-{}",
                                                prof.id
                                            )),
                                            format!("settings.firefox.rename.{}", prof.id),
                                            "改名",
                                            Some(
                                                format!("改名 Firefox 目录 {}", prof.id).into(),
                                            ),
                                            PanelBtnStyle::Secondary,
                                            can_rename,
                                            palette,
                                            cx.listener(move |this, _, window, cx| {
                                                this.open_rename_profile_modal(
                                                    prof_for_rename.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .child(build_settings_button(
                                            SharedString::from(format!(
                                                "btn-relocate-profile-{}",
                                                prof.id
                                            )),
                                            format!("settings.firefox.relocate.{}", prof.id),
                                            "重定向",
                                            Some(
                                                format!("重定向 Firefox 目录 {}", prof.id).into(),
                                            ),
                                            PanelBtnStyle::Secondary,
                                            can_relocate,
                                            palette,
                                            cx.listener(move |this, _, window, cx| {
                                                this.open_relocate_profile_modal(
                                                    prof_for_relocate.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .child(build_settings_button(
                                            SharedString::from(format!(
                                                "btn-delete-profile-{}",
                                                prof.id
                                            )),
                                            format!("settings.firefox.delete.{}", prof.id),
                                            "删除",
                                            Some(
                                                format!("删除 Firefox 目录 {}", prof.id).into(),
                                            ),
                                            PanelBtnStyle::Danger,
                                            can_delete,
                                            palette,
                                            cx.listener(move |this, _, window, cx| {
                                                this.open_delete_profile_modal(
                                                    prof_for_delete.clone(),
                                                    false,
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .child(build_settings_button(
                                            SharedString::from(format!(
                                                "btn-select-profile-{}",
                                                prof.id
                                            )),
                                            format!("settings.firefox.select.{}", prof.id),
                                            btn_label,
                                            Some(
                                                format!("{btn_label} {}", prof.id).into(),
                                            ),
                                            if prof.selected {
                                                PanelBtnStyle::Ghost
                                            } else {
                                                PanelBtnStyle::Secondary
                                            },
                                            can_switch,
                                            palette,
                                            cx.listener(move |this, _, window, cx| {
                                                this.select_firefox_profile(
                                                    prof_id.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .into_any_element()
                                } else {
                                    h_flex()
                                        .gap(px(6.))
                                        .items_center()
                                        .flex_shrink_0()
                                        .child(build_settings_button(
                                            SharedString::from(format!(
                                                "btn-relocate-profile-{}",
                                                prof.id
                                            )),
                                            format!("settings.firefox.relocate.{}", prof.id),
                                            "重定向文件夹",
                                            Some(
                                                format!("重定向 Firefox 目录 {}", prof.id).into(),
                                            ),
                                            PanelBtnStyle::Secondary,
                                            can_relocate,
                                            palette,
                                            cx.listener(move |this, _, window, cx| {
                                                this.open_relocate_profile_modal(
                                                    prof_for_relocate.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .child(build_settings_button(
                                            SharedString::from(format!(
                                                "btn-delete-record-{}",
                                                prof.id
                                            )),
                                            format!("settings.firefox.delete_record.{}", prof.id),
                                            "删除记录",
                                            Some(
                                                format!("删除 Firefox 目录记录 {}", prof.id).into(),
                                            ),
                                            PanelBtnStyle::Danger,
                                            can_delete,
                                            palette,
                                            cx.listener(move |this, _, window, cx| {
                                                this.delete_missing_profile_record(
                                                    prof_for_delete.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .into_any_element()
                                })
                        }),
                    ),
                ),
            )
            .child(
                settings_card(
                    "card-firefox-new-dir",
                    "新建空白目录默认路径",
                    "新建目录仅创建受管空白目录：不自动切换、不复制旧 Cookie、不执行账号登录。",
                    Some(render_settings_pill(
                        "ff-dir-badge",
                        SemanticTone::Neutral,
                        "项目目录内",
                        palette,
                    )),
                    palette,
                )
                .child(self.render_text_field(
                    "新建目录默认父路径",
                    "firefox.new_profiles_dir",
                    "须位于项目目录内；登记已有目录时仅接受项目内空白目录或含受管标记的目录。",
                    palette,
                    cx,
                )),
            )
            .child(render_alert_box(
                "firefox-isolation-boundary",
                SemanticTone::Info,
                "隔离能力边界提示",
                "Firefox 配置目录仅隔离浏览器自身的 Cookie、历史记录、缓存与扩展数据，不代表桌面 App、系统凭据管理器或 Windows 用户环境也被隔离。",
                palette,
            ))
    }

    // ------------------------------------------------------------
    // TAB 7: Proxy Profiles (Single-Selector Convergence)
    // ------------------------------------------------------------
    fn render_tab_proxy_profiles(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let can_manage = self.settings.can_manage_proxy_profiles();
        let unregistered = &self.settings.unregistered_proxy_files;

        v_flex()
            .id("settings-tab-content-proxy-profiles")
            .test_support()
            .w_full()
            .gap(px(12.))
            .child(
                settings_card(
                    "card-proxy-profiles",
                    "已登记的代理配置",
                    "集中管理项目内的代理配置文件，供总览页切换并驱动专属核心。",
                    Some(build_settings_button(
                        "btn-register-proxy-profile",
                        "settings.proxy.register",
                        "登记新配置",
                        None,
                        PanelBtnStyle::Primary,
                        can_manage,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.open_register_proxy_modal(None, window, cx);
                        }),
                    )),
                    palette,
                )
                .when(self.settings.proxy_profiles.is_empty(), |this| {
                    this.child(render_alert_box(
                        "proxy-profiles-empty",
                        SemanticTone::Warning,
                        "尚未登记任何代理配置",
                        "请将 Mihomo YAML 放入项目代理配置目录后点击下方「一键填入登记」，或点击右上角「登记新配置」。",
                        palette,
                    ))
                })
                .child(
                    v_flex().w_full().children(
                        self.settings
                            .proxy_profiles
                            .iter()
                            .enumerate()
                            .map(|(idx, profile)| {
                                let p_select = profile.id.clone();
                                let p_inspect = profile.clone();
                                let p_rename = profile.clone();
                                let p_delete = profile.clone();
                                let can_select = self
                                    .settings
                                    .can_select_proxy_profile(&self.state.status, profile);
                                let can_inspect = self.settings.can_inspect_proxy_profile(profile);
                                let can_delete = self.settings.can_delete_proxy_profile(profile);
                                let target_group = if profile.target_group.is_empty() {
                                    "自动 MATCH".to_string()
                                } else {
                                    profile.target_group.clone()
                                };
                                let display_label = profile.display_label();
                                let select_label = if profile.selected {
                                    "当前已选"
                                } else {
                                    "设为选中"
                                };

                                h_flex()
                                    .id(("proxy-profile-row", idx))
                                    .test_support()
                                    .w_full()
                                    .px(px(8.))
                                    .py(px(10.))
                                    .gap(px(10.))
                                    .when(idx > 0, |this| {
                                        this.border_t_1().border_color(palette.hairline)
                                    })
                                    .when(!profile.valid || !profile.exists, |this| {
                                        this.bg(palette.danger_bg).rounded(px(6.))
                                    })
                                    .items_center()
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(3.))
                                            .child(
                                                h_flex()
                                                    .gap(px(6.))
                                                    .items_center()
                                                    .flex_wrap()
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::SEMIBOLD,
                                                            )
                                                            .text_color(palette.text_primary)
                                                            .child(display_label.clone()),
                                                    )
                                                    .when(profile.active, |el| {
                                                        el.child(render_settings_pill(
                                                            ("proxy-badge-active", idx),
                                                            SemanticTone::Success,
                                                            "运行中",
                                                            palette,
                                                        ))
                                                    })
                                                    .when(profile.selected, |el| {
                                                        el.child(render_settings_pill(
                                                            ("proxy-badge-selected", idx),
                                                            SemanticTone::Info,
                                                            "已选",
                                                            palette,
                                                        ))
                                                    })
                                                    .when(!profile.exists, |el| {
                                                        el.child(render_settings_pill(
                                                            ("proxy-badge-missing", idx),
                                                            SemanticTone::Danger,
                                                            "文件缺失",
                                                            palette,
                                                        ))
                                                    })
                                                    .when(profile.exists && !profile.valid, |el| {
                                                        el.child(render_settings_pill(
                                                            ("proxy-badge-invalid", idx),
                                                            SemanticTone::Danger,
                                                            "校验未通过",
                                                            palette,
                                                        ))
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono.clone())
                                                    .text_size(px(11.))
                                                    .text_color(palette.text_muted)
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .child(format!(
                                                        "{}  ·  目标组 {}",
                                                        profile.config, target_group
                                                    )),
                                            )
                                            .when(!profile.issue_message.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(palette.danger_fg)
                                                        .child(format!(
                                                            "{}：{}",
                                                            profile.issue_code,
                                                            profile.issue_message
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(6.))
                                            .flex_shrink_0()
                                            .child(build_settings_button(
                                                ("btn-inspect-proxy", idx),
                                                format!("settings.proxy.inspect.{}", profile.id),
                                                "查看文件",
                                                Some(
                                                    format!("查看代理配置 {} 文件", display_label)
                                                        .into(),
                                                ),
                                                PanelBtnStyle::Secondary,
                                                can_inspect,
                                                palette,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.open_inspect_proxy_modal(
                                                        &p_inspect, window, cx,
                                                    );
                                                }),
                                            ))
                                            .child(build_settings_button(
                                                ("btn-rename-proxy", idx),
                                                format!("settings.proxy.rename.{}", profile.id),
                                                "改名",
                                                Some(
                                                    format!("改名代理配置 {}", display_label)
                                                        .into(),
                                                ),
                                                PanelBtnStyle::Secondary,
                                                can_manage,
                                                palette,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.open_rename_proxy_modal(
                                                        &p_rename, window, cx,
                                                    );
                                                }),
                                            ))
                                            .child(build_settings_button(
                                                ("btn-select-proxy", idx),
                                                format!("settings.proxy.select.{}", profile.id),
                                                select_label,
                                                Some(
                                                    format!("{select_label} {}", display_label)
                                                        .into(),
                                                ),
                                                if profile.selected {
                                                    PanelBtnStyle::Ghost
                                                } else {
                                                    PanelBtnStyle::Secondary
                                                },
                                                can_select,
                                                palette,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.select_proxy_profile_from_settings(
                                                        p_select.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                            .child(build_settings_button(
                                                ("btn-delete-proxy", idx),
                                                format!("settings.proxy.delete.{}", profile.id),
                                                "删除",
                                                Some(
                                                    format!("删除代理配置 {}", display_label)
                                                        .into(),
                                                ),
                                                PanelBtnStyle::Danger,
                                                can_delete,
                                                palette,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.open_delete_proxy_modal(
                                                        &p_delete, window, cx,
                                                    );
                                                }),
                                            )),
                                    )
                            }),
                    ),
                ),
            )
            .child(
                settings_card(
                    "card-unregistered-proxy-files",
                    "扫描到的未登记 YAML 文件",
                    "自动扫描代理配置目录下尚未登记的 .yaml / .yml 文件，点击一键填入登记。",
                    Some(render_settings_pill(
                        "unregistered-proxy-count-badge",
                        if unregistered.is_empty() {
                            SemanticTone::Neutral
                        } else {
                            SemanticTone::Info
                        },
                        if unregistered.is_empty() {
                            "全部已登记".to_string()
                        } else {
                            format!("发现 {} 个未登记文件", unregistered.len())
                        },
                        palette,
                    )),
                    palette,
                )
                .when(unregistered.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(px(12.))
                            .text_color(palette.text_muted)
                            .child("当前扫描目录下没有未登记的 YAML 文件。将新的 Mihomo 配置文件放入目录后点击「重新加载」即可发现。"),
                    )
                })
                .child(
                    v_flex().w_full().children(
                        unregistered.iter().enumerate().map(|(idx, rel_path)| {
                            let path_for_fill = rel_path.clone();
                            h_flex()
                                .id(("unregistered-proxy-row", idx))
                                .test_support()
                                .w_full()
                                .px(px(8.))
                                .py(px(8.))
                                .gap(px(10.))
                                .when(idx > 0, |this| {
                                    this.border_t_1().border_color(palette.hairline)
                                })
                                .items_center()
                                .child(
                                    Icon::new(LucideIcon::FileText)
                                        .size(px(14.))
                                        .text_color(palette.text_secondary)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(mono.clone())
                                        .text_size(px(12.))
                                        .text_color(palette.text_primary)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(rel_path.clone()),
                                )
                                .child(build_settings_button(
                                    ("btn-quick-register-proxy", idx),
                                    format!("settings.proxy.quick_register.{idx}"),
                                    "一键填入登记",
                                    Some(format!("一键填入登记 {rel_path}").into()),
                                    PanelBtnStyle::Primary,
                                    can_manage,
                                    palette,
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_register_proxy_modal(
                                            Some(path_for_fill.clone()),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                        }),
                    ),
                ),
            )
            .child(
                settings_card_plain(
                    "card-proxy-profiles-dir",
                    "代理配置扫描目录",
                    "配置扫描未登记 YAML 的相对目录，须位于项目根目录内。",
                    palette,
                )
                .child(self.render_text_field(
                    "代理配置目录",
                    "proxy.profiles_dir",
                    "默认 proxy；修改后点击「保存更改」生效。",
                    palette,
                    cx,
                )),
            )
    }

    // ------------------------------------------------------------
    // TAB 8: Controlled Mobile Hotspot (Dual Mode)
    // ------------------------------------------------------------
    fn render_tab_hotspot(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locked = self.settings.is_busy() || self.settings.is_read_blocked();
        let hotspot_active = self.state.hotspot_session_present();
        let is_proxy_mode = self.settings.draft.hotspot_mode != "normal";
        let current_band = self.settings.draft.hotspot_band.as_str();
        let passphrase_helper = if self.settings.hotspot_passphrase_configured {
            "本机已配置口令（留空表示不修改）；输入 8–63 位可见 ASCII 可更新，不写入操作记录或日志。"
        } else {
            "尚未配置热点口令；开启热点前须输入 8–63 位可见 ASCII 字符，不写入操作记录或日志。"
        };
        let hotspot_err = self.settings.field_errors.get("hotspot").cloned();

        v_flex()
            .id("settings-tab-content-hotspot")
            .test_support()
            .w_full()
            .gap(px(12.))
            .child(
                settings_card(
                    "card-hotspot-mode-wifi",
                    "受控移动热点 · 双模式与无线参数",
                    "仅在手动开启热点时拉起隔离边车；停止或启动失败时自动回收热点与系统参数。",
                    Some(render_settings_pill(
                        "hotspot-admin-note-badge",
                        if self.state.status.is_admin {
                            SemanticTone::Success
                        } else {
                            SemanticTone::Warning
                        },
                        if self.state.status.is_admin {
                            "当前已具备管理员权限"
                        } else {
                            "开启时将按需弹窗提权"
                        },
                        palette,
                    )),
                    palette,
                )
                .when_some(crate::hotspot_diag_view::render_hotspot_diagnostics(
                    "settings-hotspot-diagnostics", &self.state.status, palette,
                ), |card, diagnostics| card.child(diagnostics))
                .when_some(hotspot_err, |this, err| {
                    this.child(render_alert_box(
                        "hotspot-field-err",
                        SemanticTone::Danger,
                        "移动热点参数校验未通过",
                        err,
                        palette,
                    ))
                })
                .child(
                    h_flex()
                        .w_full()
                        .items_stretch()
                        .gap(px(10.))
                        .child(self.render_hotspot_mode_card(
                            "btn-settings-hotspot-mode-proxy",
                            "settings.hotspot.mode.proxy",
                            "跟随代理配置",
                            "依赖已启动的主核心，热点终端流量经当前选中的代理配置出站。",
                            "proxy",
                            is_proxy_mode,
                            !locked && !hotspot_active,
                            palette,
                            cx,
                        ))
                        .child(self.render_hotspot_mode_card(
                            "btn-settings-hotspot-mode-normal",
                            "settings.hotspot.mode.normal",
                            "正常热点 · 宿主机直出",
                            "无需启动主核心，热点终端直接复用宿主机网络出站，互不干扰。",
                            "normal",
                            !is_proxy_mode,
                            !locked && !hotspot_active,
                            palette,
                            cx,
                        )),
                )
                .when(hotspot_active, |this| {
                    this.child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.warning_fg)
                            .child("移动热点运行中，如需切换工作模式请先在总览页点击「关闭热点」。"),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(12.))
                        .child(self.render_text_field(
                            "热点名称 (SSID)",
                            "hotspot.ssid",
                            "1–32 字符，不可包含控制字符。",
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "热点口令",
                            "hotspot.passphrase",
                            passphrase_helper,
                            palette,
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .pt(px(2.))
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("无线频段"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(palette.text_muted)
                                        .child("默认自动选择；若终端兼容性受限可指定 2.4 GHz 或 5 GHz。"),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .flex_shrink_0()
                                .children(
                                    [
                                        (
                                            "btn-hotspot-band-auto",
                                            "settings.hotspot.band.auto",
                                            "自动",
                                            "auto",
                                        ),
                                        (
                                            "btn-hotspot-band-24",
                                            "settings.hotspot.band.24ghz",
                                            "2.4 GHz",
                                            "2.4ghz",
                                        ),
                                        (
                                            "btn-hotspot-band-5",
                                            "settings.hotspot.band.5ghz",
                                            "5 GHz",
                                            "5ghz",
                                        ),
                                    ]
                                    .into_iter()
                                    .map(|(btn_id, a11y_id, label, value)| {
                                        let active = current_band == value;
                                        build_settings_button(
                                            btn_id,
                                            a11y_id,
                                            label,
                                            Some(format!("无线频段：{label}").into()),
                                            if active {
                                                PanelBtnStyle::Primary
                                            } else {
                                                PanelBtnStyle::Secondary
                                            },
                                            !locked,
                                            palette,
                                            cx.listener(move |this, _, _, cx| {
                                                if this.settings.is_busy()
                                                    || this.settings.is_read_blocked()
                                                {
                                                    return;
                                                }
                                                this.settings.draft.hotspot_band =
                                                    value.to_string();
                                                this.settings.field_errors.remove("hotspot");
                                                cx.notify();
                                            }),
                                        )
                                        .toggled(active)
                                    }),
                                ),
                        ),
                )
                .child(div().w_full().h(px(1.)).bg(palette.hairline))
                .child(self.render_text_field(
                    "正常热点上游 DNS",
                    "hotspot.normal_dns",
                    "仅作用于「正常热点」模式（可填软路由或局域网 DNS 如 IP:53 或国内 DNS）；「跟随代理」模式始终强制走专属代理防 DNS 泄漏；修改后下次开启热点生效。",
                    palette,
                    cx,
                )),
            )
            .child(
                settings_card_plain(
                    "card-hotspot-sidecar",
                    "隔离边车与局域网兼容代理",
                    "受控热点使用独立边车端口与隔离 TUN 网卡，五个端口须互不相同且位于 1024–65535。",
                    palette,
                )
                .child(
                    h_flex()
                        .w_full()
                        .pb(px(10.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .gap(px(12.))
                        .items_center()
                        .justify_between()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("启用局域网兼容代理"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(palette.text_muted)
                                        .child("为热点终端提供显式 HTTP / SOCKS5 兼容代理端口。"),
                                ),
                        )
                        .child(
                            Switch::new("switch-hotspot-fallback")
                                .accessibility_label("启用局域网兼容代理")
                                .checked(self.settings.draft.hotspot_enable_fallback_proxy)
                                .disabled(locked)
                                .color(palette.success_fg)
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    if this.settings.is_busy() || this.settings.is_read_blocked() {
                                        return;
                                    }
                                    this.settings.draft.hotspot_enable_fallback_proxy = *checked;
                                    this.settings.field_errors.remove("hotspot");
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(12.))
                        .child(self.render_text_field(
                            "隔离 TUN 设备名",
                            "hotspot.tun_device",
                            "仅支持 ASCII 字母、数字、-、_。",
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "边车控制端口",
                            "hotspot.controller_port",
                            "默认 17992，仅监听本地回环。",
                            palette,
                            cx,
                        ))
                        .child(self.render_text_field(
                            "兼容混合代理端口",
                            "hotspot.fallback_mixed_port",
                            "默认 17995，须与其余 4 个端口互不冲突。",
                            palette,
                            cx,
                        )),
                ),
            )
            .child(render_alert_box(
                "hotspot-security-boundary",
                SemanticTone::Info,
                "隔离边界与权限说明",
                "本控制台默认以普通用户权限启动，不会主动开启系统级 TUN 或修改整机系统代理。仅当您手动点击开启或关闭受控移动热点时按需提权，并在停止或出错时自动恢复宿主机热点环境。",
                palette,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hotspot_mode_card(
        &self,
        id: &'static str,
        a11y_id: &'static str,
        title: &'static str,
        desc: &'static str,
        mode: &'static str,
        active: bool,
        enabled: bool,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        BaseButton::new(id)
            .accessibility_id(a11y_id)
            .accessibility_label(format!("热点模式：{title}"))
            .aria_toggled(if active {
                Toggled::True
            } else {
                Toggled::False
            })
            .disabled(!enabled)
            .flex_1()
            .min_w_0()
            .flex_col()
            .items_start()
            .justify_start()
            .px(px(12.))
            .py(px(10.))
            .gap(px(4.))
            .rounded(px(8.))
            .bg(if active {
                palette.accent_soft
            } else {
                palette.surface_subtle
            })
            .when(enabled, |this| this.cursor_pointer())
            .when(!enabled, |this| this.cursor_not_allowed().opacity(0.65))
            .hover(move |s| {
                if active || !enabled {
                    s
                } else {
                    s.bg(palette.elevated)
                }
            })
            .focus_visible(|s| s.border_1().border_color(palette.accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.settings.is_busy() || this.settings.is_read_blocked() {
                    return;
                }
                this.settings.draft.hotspot_mode = mode.to_string();
                this.settings.field_errors.remove("hotspot");
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_color(if active {
                        palette.accent_text
                    } else if enabled {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    })
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(palette.text_secondary)
                    .child(desc),
            )
    }

    // ------------------------------------------------------------
    // Shared Field & Sticky Action Bar & Modals
    // ------------------------------------------------------------
    pub(crate) fn render_text_field(
        &self,
        label: &'static str,
        key: &'static str,
        helper: &str,
        palette: PanelPalette,
        cx: &App,
    ) -> impl IntoElement {
        let Some(entity) = self.settings_inputs.fields.get(key) else {
            return v_flex().flex_1().min_w_0();
        };
        let dirty = self.settings.is_field_dirty(key);
        let field_err = self
            .settings
            .field_errors
            .get(key)
            .or_else(|| {
                if key.starts_with("proxy.") {
                    self.settings.field_errors.get("proxy")
                } else if key.starts_with("monitor.") {
                    self.settings.field_errors.get("monitor")
                } else if key.starts_with("hotspot.") {
                    self.settings.field_errors.get("hotspot")
                } else {
                    None
                }
            })
            .cloned();
        let disabled = self.settings.is_busy() || self.settings.is_read_blocked();
        let dom_id = SharedString::from(field_dom_id(key));
        let mask_toggle = matches!(
            key,
            "hotspot.passphrase" | "update.proxy_url" | "bootstrap.proxy_url"
        );

        let helper_text = field_err.as_deref().unwrap_or(helper);
        let helper_color = if field_err.is_some() {
            palette.danger_fg
        } else if dirty {
            palette.warning_fg
        } else {
            palette.text_muted
        };

        render_raw_input_field_opts(
            dom_id,
            label,
            format!("settings.input.{key}"),
            entity,
            disabled,
            dirty,
            field_err.as_deref(),
            mask_toggle,
            palette,
            cx,
        )
        .when(!helper_text.is_empty(), |this| {
            this.child(
                div()
                    .text_size(px(11.))
                    .text_color(helper_color)
                    .child(helper_text.to_string()),
            )
        })
    }

    fn render_sticky_action_bar(
        &self,
        dirty_count: usize,
        save_label: SharedString,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_err = !self.settings.field_errors.is_empty();
        let summary = if has_err {
            format!(
                "存在 {} 项字段校验错误，{} 项待保存更改 · 修正后点击保存",
                self.settings.field_errors.len(),
                dirty_count
            )
        } else {
            format!("{dirty_count} 项未保存更改 · 点击右侧按钮保存或还原")
        };

        h_flex()
            .id("settings-sticky-bar")
            .role(Role::Region)
            .accessibility_id("settings.sticky_bar")
            .aria_label("未保存更改操作栏")
            .test_support()
            .w_full()
            .h(px(50.))
            .mt(px(8.))
            .px(px(4.))
            .border_t_1()
            .border_color(palette.hairline)
            .bg(palette.window_bg)
            .items_center()
            .justify_between()
            .gap(px(12.))
            .flex_shrink_0()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .size(px(7.))
                            .rounded(px(999.))
                            .bg(if has_err {
                                palette.danger_fg
                            } else {
                                palette.warning_fg
                            })
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(if has_err {
                                palette.danger_fg
                            } else {
                                palette.text_secondary
                            })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(summary),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(build_settings_button(
                        "btn-settings-reset-draft",
                        "settings.action.reset_draft",
                        "还原草稿",
                        None,
                        PanelBtnStyle::Ghost,
                        !self.settings.is_busy(),
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.settings.reset_draft();
                            let snap = this.settings.draft.clone();
                            this.settings_inputs.sync_from_draft(&snap, window, cx);
                            cx.notify();
                        }),
                    ))
                    .child(build_settings_button(
                        "btn-settings-sticky-save",
                        "settings.action.sticky_save",
                        save_label,
                        None,
                        PanelBtnStyle::Primary,
                        self.settings.can_save(),
                        palette,
                        cx.listener(|this, _, window, cx| this.save_settings_changes(window, cx)),
                    )),
            )
    }

    pub fn render_settings_modal_overlay(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let modal = self.settings.modal.as_ref()?;
        let mono = cx.theme().mono_font_family.clone();

        let card: gpui_kit::AnyElement = match modal {
            SettingsModal::CreateProfile { submitting, error } => {
                let submitting = *submitting;
                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-create-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(render_raw_input_field(
                        "modal-input-profile-id",
                        "目录标识 ID（必填）",
                        "settings.modal.profile_id",
                        &self.settings_inputs.modal_profile_id,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(render_raw_input_field(
                        "modal-input-profile-name",
                        "显示名称（可选）",
                        "settings.modal.profile_name",
                        &self.settings_inputs.modal_profile_name,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(render_raw_input_field(
                        "modal-input-profile-path",
                        "自定义相对路径（可选，留空放默认父目录）",
                        "settings.modal.profile_path",
                        &self.settings_inputs.modal_profile_path,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(render_alert_box(
                        "modal-create-rules",
                        SemanticTone::Info,
                        "创建行为约束",
                        "仅新建空白受管目录并写入归属标记；创建后不自动切换（列表为空时自动选中）、不复制旧 Cookie、不执行账号登录。",
                        palette,
                    ));
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-cancel",
                        "settings.modal.cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Ghost,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-create-submit",
                        "settings.modal.create_submit",
                        if submitting {
                            "创建中…"
                        } else {
                            "创建空白目录"
                        },
                        None,
                        PanelBtnStyle::Primary,
                        !submitting,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_profile_modal(true, window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-create-profile",
                    "settings.modal.create_profile",
                    Role::Dialog,
                    "新建空白 Firefox 配置目录",
                    520.,
                    palette.border_strong,
                    "新建空白 Firefox 配置目录",
                    palette.text_primary,
                    render_settings_pill(
                        "modal-create-badge",
                        SemanticTone::Neutral,
                        "新建目录",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::RegisterProfile { submitting, error } => {
                let submitting = *submitting;
                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-register-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(render_raw_input_field(
                        "modal-input-profile-id",
                        "目录标识 ID（必填）",
                        "settings.modal.profile_id",
                        &self.settings_inputs.modal_profile_id,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(render_raw_input_field(
                        "modal-input-profile-path",
                        "项目内目录路径（必填）",
                        "settings.modal.profile_path",
                        &self.settings_inputs.modal_profile_path,
                        submitting,
                        false,
                        error
                            .as_ref()
                            .filter(|e| e.field == "path")
                            .map(|e| e.message.as_str()),
                        palette,
                        cx,
                    ))
                    .child(render_raw_input_field(
                        "modal-input-profile-name",
                        "显示名称（可选）",
                        "settings.modal.profile_name",
                        &self.settings_inputs.modal_profile_name,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(render_alert_box(
                        "modal-register-rules",
                        SemanticTone::Info,
                        "归属保护说明",
                        "仅允许登记项目目录内的空白目录或已带受管归属标记的目录，防止误接管用户普通 Firefox 配置。",
                        palette,
                    ));
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-cancel",
                        "settings.modal.cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Ghost,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-register-submit",
                        "settings.modal.register_submit",
                        if submitting {
                            "登记中…"
                        } else {
                            "确认登记"
                        },
                        None,
                        PanelBtnStyle::Primary,
                        !submitting,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_profile_modal(false, window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-register-profile",
                    "settings.modal.register_profile",
                    Role::Dialog,
                    "登记已有项目配置目录",
                    520.,
                    palette.border_strong,
                    "登记已有项目配置目录",
                    palette.text_primary,
                    render_settings_pill(
                        "modal-reg-badge",
                        SemanticTone::Neutral,
                        "登记目录",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::RenameProfile {
                profile_id,
                profile_path,
                was_selected,
                draft_name,
                submitting,
                error,
            } => {
                let submitting = *submitting;
                let input_value = self
                    .settings_inputs
                    .modal_rename_name
                    .read(cx)
                    .value()
                    .to_string();
                let current_name = if input_value.is_empty() && !draft_name.is_empty() {
                    draft_name.as_str()
                } else {
                    input_value.as_str()
                };
                let validation =
                    validate_profile_rename_name(profile_id, current_name, &self.settings.profiles);
                let live_error = if current_name.is_empty() {
                    None
                } else {
                    validation.as_ref().err().map(String::as_str)
                };
                let can_submit = !submitting
                    && validation.is_ok()
                    && self.settings.can_manage_profiles(&self.state.status);
                let preview_path = validation
                    .as_ref()
                    .ok()
                    .map(|valid| preview_renamed_path(profile_path, valid));
                let preview_detail = if *was_selected {
                    "该目录为当前下次启动选择，改名后将同步更新选中项；任一步失败会自动回滚。"
                } else {
                    "同父目录下原子联动更新目录名、配置 ID 与显示名；任一步失败会自动回滚。"
                };

                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-rename-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(
                        v_flex()
                            .w_full()
                            .px(px(12.))
                            .py(px(10.))
                            .gap(px(3.))
                            .rounded(px(6.))
                            .bg(palette.surface_subtle)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(format!("当前目录：{profile_id}")),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child(format!("当前路径：{profile_path}")),
                            ),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(6.))
                            .child(render_raw_input_field(
                                "modal-input-rename-name",
                                "新目录名（必填，仅限 ASCII）",
                                "settings.modal.rename_name",
                                &self.settings_inputs.modal_rename_name,
                                submitting,
                                !current_name.is_empty() && live_error.is_none(),
                                live_error,
                                palette,
                                cx,
                            ))
                            .when_some(live_error, |this, msg| {
                                this.child(
                                    div()
                                        .id("modal-rename-validation-error")
                                        .test_support()
                                        .text_size(px(11.))
                                        .text_color(palette.danger_fg)
                                        .child(msg.to_string()),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child("三合一联动：将同步修改磁盘文件夹名、配置 ID 与显示名，仅支持 1–64 位 ASCII 字母、数字、-、_，禁止中文、空格、符号及 Windows 保留设备名。"),
                            ),
                    )
                    .when_some(preview_path, |this, target| {
                        this.child(render_alert_box(
                            "modal-rename-preview",
                            SemanticTone::Info,
                            format!("目标路径预览：{target}"),
                            preview_detail,
                            palette,
                        ))
                    });
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-cancel",
                        "settings.modal.cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Ghost,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-rename-submit",
                        "settings.modal.rename_submit",
                        if submitting {
                            "改名中…"
                        } else {
                            "确认改名"
                        },
                        None,
                        PanelBtnStyle::Primary,
                        can_submit,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_rename_profile_modal(window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-rename-profile",
                    "settings.modal.rename_profile",
                    Role::Dialog,
                    format!("重命名 Firefox 配置目录 {profile_id}"),
                    520.,
                    palette.border_strong,
                    "重命名 Firefox 配置目录",
                    palette.text_primary,
                    render_settings_pill(
                        "modal-rename-badge",
                        if live_error.is_some() {
                            SemanticTone::Danger
                        } else {
                            SemanticTone::Neutral
                        },
                        if live_error.is_some() {
                            "校验拦截"
                        } else {
                            "目录改名"
                        },
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::DeleteProfile {
                profile_id,
                profile_name,
                profile_path,
                is_healthy,
                delete_files,
                confirm_input,
                submitting,
                error,
            } => {
                let submitting = *submitting;
                let delete_files = *delete_files;
                let input_value = self
                    .settings_inputs
                    .modal_delete_confirm
                    .read(cx)
                    .value()
                    .to_string();
                let current_confirm = if input_value.is_empty() && !confirm_input.is_empty() {
                    confirm_input.as_str()
                } else {
                    input_value.as_str()
                };
                let matched =
                    delete_confirmation_matches(profile_id, delete_files, current_confirm);
                let can_submit =
                    !submitting && matched && self.settings.can_manage_profiles(&self.state.status);
                let show_mismatch = delete_files && !current_confirm.is_empty() && !matched;

                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-delete-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(render_alert_box(
                        "modal-delete-warning",
                        SemanticTone::Danger,
                        "不可恢复的高危警告",
                        format!(
                            "删除「{profile_name} ({profile_id})」路径 {profile_path}：若选择彻底删除磁盘文件夹，将永久移除该目录内的浏览器登录态、Cookie、书签与本地数据，无法恢复！"
                        ),
                        palette,
                    ))
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(6.))
                            .child(
                                BaseButton::new("btn-delete-mode-record")
                                    .accessibility_id("settings.modal.delete_mode.record")
                                    .accessibility_label("仅移除登记记录，保留磁盘文件夹")
                                    .aria_toggled(if !delete_files {
                                        Toggled::True
                                    } else {
                                        Toggled::False
                                    })
                                    .disabled(submitting)
                                    .w_full()
                                    .justify_start()
                                    .px(px(12.))
                                    .py(px(9.))
                                    .rounded(px(6.))
                                    .bg(if !delete_files {
                                        palette.accent_soft
                                    } else {
                                        palette.surface_subtle
                                    })
                                    .when(!submitting, |this| this.cursor_pointer())
                                    .hover(move |s| {
                                        if !delete_files || submitting {
                                            s
                                        } else {
                                            s.bg(palette.elevated)
                                        }
                                    })
                                    .focus_visible(|s| s.border_1().border_color(palette.accent))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_delete_modal_mode(false, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(if !delete_files {
                                                palette.accent_text
                                            } else {
                                                palette.text_primary
                                            })
                                            .child(format!(
                                                "{} 仅移除登记记录，保留磁盘文件夹（安全，可重新登记）",
                                                if !delete_files { "●" } else { "○" }
                                            )),
                                    ),
                            )
                            .child(
                                BaseButton::new("btn-delete-mode-files")
                                    .accessibility_id("settings.modal.delete_mode.files")
                                    .accessibility_label("彻底删除磁盘文件夹并移除记录")
                                    .aria_toggled(if delete_files {
                                        Toggled::True
                                    } else {
                                        Toggled::False
                                    })
                                    .disabled(submitting)
                                    .w_full()
                                    .justify_start()
                                    .px(px(12.))
                                    .py(px(9.))
                                    .rounded(px(6.))
                                    .bg(if delete_files {
                                        palette.danger_bg
                                    } else {
                                        palette.surface_subtle
                                    })
                                    .when(!submitting, |this| this.cursor_pointer())
                                    .hover(move |s| {
                                        if delete_files || submitting {
                                            s
                                        } else {
                                            s.bg(palette.elevated)
                                        }
                                    })
                                    .focus_visible(|s| s.border_1().border_color(palette.accent))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_delete_modal_mode(true, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(if delete_files {
                                                palette.danger_fg
                                            } else {
                                                palette.text_primary
                                            })
                                            .child(format!(
                                                "{} 彻底删除磁盘文件夹并移除记录（永久删除数据，须输入目录名确认）",
                                                if delete_files { "●" } else { "○" }
                                            )),
                                    ),
                            ),
                    )
                    .when(delete_files, |this| {
                        let prompt_err = show_mismatch
                            .then_some("输入与目标目录名不完全一致，确认按钮已锁定。");
                        this.child(
                            v_flex()
                                .w_full()
                                .gap(px(6.))
                                .child(render_raw_input_field(
                                    "modal-input-delete-confirm",
                                    "二次确认：请精确输入待删除目录 ID",
                                    "settings.modal.delete_confirm",
                                    &self.settings_inputs.modal_delete_confirm,
                                    submitting,
                                    matched,
                                    prompt_err,
                                    palette,
                                    cx,
                                ))
                                .child(
                                    div()
                                        .id("modal-delete-confirm-hint")
                                        .test_support()
                                        .text_size(px(11.))
                                        .text_color(if show_mismatch {
                                            palette.danger_fg
                                        } else if matched {
                                            palette.success_fg
                                        } else {
                                            palette.text_muted
                                        })
                                        .child(if matched {
                                            format!("已精确匹配「{profile_id}」，可执行彻底删除。")
                                        } else if !*is_healthy {
                                            format!(
                                                "请输入「{profile_id}」确认（目录已缺失时仅移除记录）。"
                                            )
                                        } else {
                                            format!(
                                                "必须严格区分大小写输入「{profile_id}」才能解锁删除按钮。"
                                            )
                                        }),
                                ),
                        )
                    });
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-cancel",
                        "settings.modal.cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Ghost,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-delete-submit",
                        "settings.modal.delete_submit",
                        if submitting {
                            "删除中…"
                        } else if delete_files {
                            "彻底删除目录与数据"
                        } else {
                            "确认仅移除记录"
                        },
                        None,
                        PanelBtnStyle::Danger,
                        can_submit,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_delete_profile_modal(window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-delete-profile",
                    "settings.modal.delete_profile",
                    Role::Alert,
                    format!("删除 Firefox 配置目录 {profile_id}"),
                    540.,
                    palette.danger_border,
                    "删除 Firefox 配置目录",
                    palette.danger_fg,
                    render_settings_pill(
                        "modal-delete-badge",
                        SemanticTone::Danger,
                        "高危操作",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::RelocateProfile {
                profile_id,
                profile_path,
                issue_message,
                draft_path,
                submitting,
                error,
            } => {
                let submitting = *submitting;
                let input_value = self
                    .settings_inputs
                    .modal_relocate_path
                    .read(cx)
                    .value()
                    .to_string();
                let current_path = if input_value.is_empty() && !draft_path.is_empty() {
                    draft_path.as_str()
                } else {
                    input_value.as_str()
                };
                let can_submit = !submitting
                    && !current_path.trim().is_empty()
                    && self.settings.can_manage_profiles(&self.state.status);

                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-relocate-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(
                        v_flex()
                            .w_full()
                            .px(px(12.))
                            .py(px(10.))
                            .gap(px(3.))
                            .rounded(px(6.))
                            .bg(palette.surface_subtle)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(format!("目标配置记录：{profile_id}")),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child(format!("原登记路径：{profile_path}")),
                            )
                            .when(!issue_message.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(palette.danger_fg)
                                        .child(format!("当前异常：{issue_message}")),
                                )
                            }),
                    )
                    .child(render_raw_input_field(
                        "modal-input-relocate-path",
                        "新目录路径（必填，位于项目目录内）",
                        "settings.modal.relocate_path",
                        &self.settings_inputs.modal_relocate_path,
                        submitting,
                        !current_path.trim().is_empty(),
                        error.as_ref().map(|e| e.message.as_str()),
                        palette,
                        cx,
                    ))
                    .child(render_alert_box(
                        "modal-relocate-rules",
                        SemanticTone::Info,
                        "重定向归属约束",
                        "仅接受项目目录内已存在的空白目录（自动补写归属标记）或已带本项目归属标记的目录；重定向不会自动移动或删除原目录。",
                        palette,
                    ));
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-cancel",
                        "settings.modal.cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Ghost,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-relocate-submit",
                        "settings.modal.relocate_submit",
                        if submitting {
                            "重定向中…"
                        } else {
                            "确认重定向"
                        },
                        None,
                        PanelBtnStyle::Primary,
                        can_submit,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_relocate_profile_modal(window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-relocate-profile",
                    "settings.modal.relocate_profile",
                    Role::Dialog,
                    format!("重定向 Firefox 配置目录 {profile_id}"),
                    520.,
                    palette.border_strong,
                    "重定向 Firefox 配置目录",
                    palette.text_primary,
                    render_settings_pill(
                        "modal-relocate-badge",
                        SemanticTone::Neutral,
                        "目录重定向",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::IntegrityDetail {
                file,
                submitting,
                error,
            } => {
                let submitting = *submitting;
                let scope_static: &'static str = if file.scope == "routes" {
                    "routes"
                } else {
                    "components"
                };
                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-integrity-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(
                        v_flex()
                            .w_full()
                            .p(px(12.))
                            .gap(px(6.))
                            .rounded(px(6.))
                            .bg(palette.surface_subtle)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child(format!(
                                        "作用域: {} · 策略: {} · 状态: {}",
                                        file.scope,
                                        integrity_mode_str(file.mode),
                                        if file.missing { "文件缺失" } else { "指纹变化" }
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_muted)
                                    .child(format!(
                                        "已记录 SHA-256: {}",
                                        if file.recorded_sha256.is_empty() {
                                            "（尚未登记）"
                                        } else {
                                            &file.recorded_sha256
                                        }
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(mono)
                                    .text_size(px(11.))
                                    .text_color(if file.missing {
                                        palette.danger_fg
                                    } else {
                                        palette.warning_fg
                                    })
                                    .child(format!(
                                        "当前文件 SHA-256: {}",
                                        if file.current_sha256.is_empty() {
                                            "（文件缺失，无法信任）"
                                        } else {
                                            &file.current_sha256
                                        }
                                    )),
                            ),
                    )
                    .child(render_alert_box(
                        "modal-int-disclaimer",
                        SemanticTone::Info,
                        "信任同步结论边界（仅静态检查）",
                        "点击确认将对目标作用域执行必要静态结构校验并更新信任清单，不证明外网连通、模型可用或防泄露通过；若校验期间文件再次变化将拒绝登记并提示重试。",
                        palette,
                    ));
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-cancel",
                        "settings.modal.cancel",
                        "暂不信任",
                        None,
                        PanelBtnStyle::Ghost,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-trust-submit",
                        "settings.modal.trust_submit",
                        if submitting {
                            "校验并信任中…"
                        } else if scope_static == "routes" {
                            "执行静态检查并信任路由"
                        } else {
                            "执行静态检查并信任组件"
                        },
                        None,
                        PanelBtnStyle::Primary,
                        !submitting && !file.missing,
                        palette,
                        cx.listener(move |this, _, window, cx| {
                            this.trust_integrity_scope(scope_static, window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-integrity-detail",
                    "settings.modal.integrity_detail",
                    Role::Dialog,
                    format!("文件变化详情与人工信任 {}", file.display_path),
                    560.,
                    palette.border_strong,
                    "文件变化详情与人工信任",
                    palette.text_primary,
                    render_settings_pill(
                        "modal-int-badge",
                        if file.missing {
                            SemanticTone::Danger
                        } else {
                            SemanticTone::Warning
                        },
                        file.display_path.clone(),
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::RegisterProxyProfile { submitting, error } => {
                let submitting = *submitting;
                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-register-proxy-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(render_raw_input_field(
                        "modal-input-proxy-id",
                        "配置 ID（必填，ASCII 字母/数字/-/_）",
                        "settings.modal.proxy_id",
                        &self.settings_inputs.modal_proxy_id,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(render_raw_input_field(
                        "modal-input-proxy-name",
                        "显示名称",
                        "settings.modal.proxy_name",
                        &self.settings_inputs.modal_proxy_name,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(render_raw_input_field(
                        "modal-input-proxy-config",
                        "项目内相对 YAML 路径（必填）",
                        "settings.modal.proxy_config",
                        &self.settings_inputs.modal_proxy_config,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(render_raw_input_field(
                        "modal-input-proxy-target-group",
                        "目标策略组（可选，留空自动使用最终 MATCH 目标组）",
                        "settings.modal.proxy_target_group",
                        &self.settings_inputs.modal_proxy_target_group,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ));
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-register-proxy-cancel",
                        "settings.modal.register_proxy_cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Secondary,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-register-proxy-submit",
                        "settings.modal.register_proxy_submit",
                        if submitting {
                            "校验并登记中…"
                        } else {
                            "校验并登记"
                        },
                        None,
                        PanelBtnStyle::Primary,
                        !submitting,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_register_proxy_modal(window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-register-proxy-profile",
                    "settings.modal.register_proxy_profile",
                    Role::Dialog,
                    "登记代理配置文件",
                    540.,
                    palette.border_strong,
                    "登记代理配置文件",
                    palette.text_primary,
                    render_settings_pill(
                        "modal-register-proxy-badge",
                        SemanticTone::Info,
                        "代理配置",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::RenameProxyProfile {
                profile_id,
                current_name,
                draft_name,
                submitting,
                error,
            } => {
                let submitting = *submitting;
                let live_val = self
                    .settings_inputs
                    .modal_proxy_rename_name
                    .read(cx)
                    .value()
                    .to_string();
                let effective_name = if live_val.is_empty() && !draft_name.is_empty() {
                    draft_name.as_str()
                } else {
                    live_val.as_str()
                };
                let can_submit = !submitting
                    && !effective_name.trim().is_empty()
                    && effective_name.trim() != current_name.trim();
                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-rename-proxy-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(render_raw_input_field(
                        "modal-input-proxy-rename-name",
                        "新显示名称",
                        "settings.modal.proxy_rename_name",
                        &self.settings_inputs.modal_proxy_rename_name,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ));
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-rename-proxy-cancel",
                        "settings.modal.rename_proxy_cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Secondary,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-rename-proxy-submit",
                        "settings.modal.rename_proxy_submit",
                        if submitting {
                            "保存中…"
                        } else {
                            "保存名称"
                        },
                        None,
                        PanelBtnStyle::Primary,
                        can_submit,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_rename_proxy_modal(window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-rename-proxy-profile",
                    "settings.modal.rename_proxy_profile",
                    Role::Dialog,
                    format!("重命名代理配置 {profile_id}"),
                    500.,
                    palette.border_strong,
                    format!("重命名代理配置 · {profile_id}"),
                    palette.text_primary,
                    render_settings_pill(
                        "modal-rename-proxy-badge",
                        SemanticTone::Neutral,
                        "仅修改显示名",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::DeleteProxyProfile {
                profile_id,
                profile_name,
                profile_config,
                delete_file,
                confirm_input,
                submitting,
                error,
            } => {
                let submitting = *submitting;
                let delete_file = *delete_file;
                let live_confirm = self
                    .settings_inputs
                    .modal_proxy_delete_confirm
                    .read(cx)
                    .value()
                    .to_string();
                let effective_confirm = if live_confirm.is_empty() && !confirm_input.is_empty() {
                    confirm_input.as_str()
                } else {
                    live_confirm.as_str()
                };
                let confirm_ok =
                    delete_confirmation_matches(profile_id, delete_file, effective_confirm);

                let body = v_flex()
                    .gap(px(12.))
                    .child(render_alert_box(
                        "modal-delete-proxy-warn",
                        SemanticTone::Danger,
                        "默认仅移除登记记录，保留磁盘 YAML 文件",
                        format!(
                            "源文件：{profile_config}。若主动选择「彻底删除磁盘 YAML 文件」，操作将永久删除磁盘上的配置文件且无法恢复；运行中的配置不可删除。"
                        ),
                        palette,
                    ))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-delete-proxy-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(6.))
                            .child(
                                BaseButton::new("btn-delete-proxy-mode-record")
                                    .accessibility_id("settings.modal.delete_proxy_mode.record")
                                    .accessibility_label("仅移除登记记录，保留磁盘 YAML 文件")
                                    .aria_toggled(if !delete_file {
                                        Toggled::True
                                    } else {
                                        Toggled::False
                                    })
                                    .disabled(submitting)
                                    .w_full()
                                    .justify_start()
                                    .px(px(12.))
                                    .py(px(9.))
                                    .rounded(px(6.))
                                    .bg(if !delete_file {
                                        palette.accent_soft
                                    } else {
                                        palette.surface_subtle
                                    })
                                    .when(!submitting, |this| this.cursor_pointer())
                                    .hover(move |s| {
                                        if !delete_file || submitting {
                                            s
                                        } else {
                                            s.bg(palette.elevated)
                                        }
                                    })
                                    .focus_visible(|s| s.border_1().border_color(palette.accent))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_delete_proxy_mode(false, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(if !delete_file {
                                                palette.accent_text
                                            } else {
                                                palette.text_primary
                                            })
                                            .child(format!(
                                                "{}  仅移除登记记录，保留磁盘 YAML 文件（默认推荐）",
                                                if !delete_file { "●" } else { "○" }
                                            )),
                                    ),
                            )
                            .child(
                                BaseButton::new("btn-delete-proxy-mode-file")
                                    .accessibility_id("settings.modal.delete_proxy_mode.file")
                                    .accessibility_label("彻底删除磁盘 YAML 文件并移除记录")
                                    .aria_toggled(if delete_file {
                                        Toggled::True
                                    } else {
                                        Toggled::False
                                    })
                                    .disabled(submitting)
                                    .w_full()
                                    .justify_start()
                                    .px(px(12.))
                                    .py(px(9.))
                                    .rounded(px(6.))
                                    .bg(if delete_file {
                                        palette.danger_bg
                                    } else {
                                        palette.surface_subtle
                                    })
                                    .when(!submitting, |this| this.cursor_pointer())
                                    .hover(move |s| {
                                        if delete_file || submitting {
                                            s
                                        } else {
                                            s.bg(palette.elevated)
                                        }
                                    })
                                    .focus_visible(|s| s.border_1().border_color(palette.accent))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_delete_proxy_mode(true, window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(if delete_file {
                                                palette.danger_fg
                                            } else {
                                                palette.text_primary
                                            })
                                            .child(format!(
                                                "{}  彻底删除磁盘 YAML 文件并移除记录（不可恢复）",
                                                if delete_file { "●" } else { "○" }
                                            )),
                                    ),
                            ),
                    )
                    .when(delete_file, |this| {
                        this.child(
                            v_flex()
                                .w_full()
                                .gap(px(6.))
                                .child(render_raw_input_field(
                                    "modal-input-proxy-delete-confirm",
                                    "精确输入配置 ID 以解锁彻底删除",
                                    "settings.modal.proxy_delete_confirm",
                                    &self.settings_inputs.modal_proxy_delete_confirm,
                                    submitting,
                                    false,
                                    if effective_confirm.is_empty() || confirm_ok {
                                        None
                                    } else {
                                        Some("输入与目标配置 ID 不一致")
                                    },
                                    palette,
                                    cx,
                                ))
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(11.))
                                        .text_color(palette.danger_fg)
                                        .child(format!("目标配置 ID：{profile_id}")),
                                ),
                        )
                    });
                let footer = h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-delete-proxy-cancel",
                        "settings.modal.delete_proxy_cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Secondary,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-delete-proxy-submit",
                        "settings.modal.delete_proxy_submit",
                        if submitting {
                            "删除中…"
                        } else if delete_file {
                            "彻底删除文件与记录"
                        } else {
                            "仅移除登记记录"
                        },
                        None,
                        PanelBtnStyle::Danger,
                        !submitting && confirm_ok,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_delete_proxy_modal(window, cx);
                        }),
                    ));
                render_modal_shell(
                    "modal-delete-proxy-profile",
                    "settings.modal.delete_proxy_profile",
                    Role::Alert,
                    format!("删除代理配置 {profile_id}"),
                    540.,
                    palette.danger_border,
                    format!("删除代理配置 · {profile_name} ({profile_id})"),
                    palette.text_primary,
                    render_settings_pill(
                        "modal-delete-proxy-badge",
                        SemanticTone::Danger,
                        "高危操作",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::InspectProxyProfile {
                request_seq: _,
                profile_id,
                profile_name,
                loading,
                file,
                error,
                explorer_error,
            } => {
                let loading = *loading;
                let has_abs_path = file.as_ref().is_some_and(|f| !f.abs_path.is_empty());
                let body = v_flex()
                    .gap(px(10.))
                    .child(render_alert_box(
                        "modal-inspect-redacted-alert",
                        SemanticTone::Warning,
                        "敏感凭据已自动脱敏",
                        "服务器地址、密钥、口令与令牌等敏感字段已自动替换为 [REDACTED]，仅供安全核对代理规则与目标组结构；如需修改原文件请使用下方按钮在资源管理器中定位。",
                        palette,
                    ))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-inspect-proxy-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .when_some(explorer_error.as_ref(), |this, msg| {
                        this.child(render_alert_box(
                            "modal-inspect-explorer-error",
                            SemanticTone::Danger,
                            "打开资源管理器失败",
                            msg.clone(),
                            palette,
                        ))
                    })
                    .when(loading, |this| {
                        this.child(
                            div()
                                .py(px(18.))
                                .text_size(px(12.))
                                .text_color(palette.text_muted)
                                .child(format!("正在生成「{profile_id}」的脱敏预览…")),
                        )
                    })
                    .when_some(file.as_ref(), |this, inspected| {
                        this.child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(11.))
                                .text_color(palette.text_muted)
                                .child(format!(
                                    "{}  ·  {} 字节  ·  SHA-256: {}",
                                    inspected.config,
                                    inspected.bytes,
                                    short_hash(&inspected.sha256)
                                )),
                        )
                        .child(
                            div()
                                .id("modal-inspect-proxy-content")
                                .role(Role::Region)
                                .accessibility_id("settings.modal.inspect_proxy_content")
                                .aria_label("脱敏代理配置预览内容")
                                .test_support()
                                .w_full()
                                .h(px(280.))
                                .rounded(px(6.))
                                .bg(palette.input_bg)
                                .border_1()
                                .border_color(palette.hairline)
                                .overflow_hidden()
                                .child(
                                    v_flex()
                                        .size_full()
                                        .p(px(12.))
                                        .overflow_y_scrollbar()
                                        .id("modal-inspect-code-scroll")
                                        .child(
                                            div()
                                                .font_family(mono.clone())
                                                .text_size(px(11.))
                                                .line_height(px(17.))
                                                .text_color(palette.text_primary)
                                                .child(inspected.redacted_content.clone()),
                                        ),
                                ),
                        )
                    });
                let footer = h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-inspect-explorer",
                        "settings.modal.inspect_explorer",
                        "在资源管理器中显示",
                        None,
                        PanelBtnStyle::Secondary,
                        !loading && has_abs_path,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.reveal_inspected_proxy_in_explorer(cx);
                        }),
                    ))
                    .child(build_settings_button(
                        "btn-modal-inspect-close",
                        "settings.modal.inspect_close",
                        "关闭",
                        None,
                        PanelBtnStyle::Primary,
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ));
                render_modal_shell(
                    "modal-inspect-proxy-profile",
                    "settings.modal.inspect_proxy_profile",
                    Role::Dialog,
                    format!("查看代理配置文件 {profile_name}"),
                    640.,
                    palette.border_strong,
                    format!("查看代理配置文件 · {profile_name}"),
                    palette.text_primary,
                    render_settings_pill(
                        "modal-inspect-proxy-badge",
                        SemanticTone::Info,
                        "只读脱敏预览",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
            SettingsModal::ImportComponent {
                component_id,
                display_name,
                target_slot,
                entry_rel,
                official_page,
                submitting,
                error,
            } => {
                let submitting = *submitting;
                let comp_id = component_id.clone();
                let official_for_click = official_page.clone();
                let body = v_flex()
                    .gap(px(12.))
                    .when_some(error.as_ref(), |this, err| {
                        this.child(render_alert_box(
                            "modal-import-component-error",
                            SemanticTone::Danger,
                            err.display_headline(),
                            err.display_body(),
                            palette,
                        ))
                    })
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(palette.text_secondary)
                            .child(format!(
                                "将本地 .zip 压缩包、单文件或完整目录安全导入至 {target_slot}/{entry_rel}。导入源路径仅作只读读取，不会被修改或删除。"
                            )),
                    )
                    .child(render_raw_input_field(
                        "modal-input-component-import-path",
                        "本地离线导入路径",
                        "settings.modal.component_import_path",
                        &self.settings_inputs.modal_component_import_path,
                        submitting,
                        false,
                        None,
                        palette,
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(build_settings_button(
                                "btn-modal-import-pick-file",
                                "settings.modal.component_pick_file",
                                "选择文件…",
                                None,
                                PanelBtnStyle::Secondary,
                                !submitting,
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    this.pick_component_import_path(false, window, cx);
                                }),
                            ))
                            .child(build_settings_button(
                                "btn-modal-import-pick-dir",
                                "settings.modal.component_pick_dir",
                                "选择目录…",
                                None,
                                PanelBtnStyle::Secondary,
                                !submitting,
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    this.pick_component_import_path(true, window, cx);
                                }),
                            ))
                            .when(!official_for_click.is_empty(), |this| {
                                this.child(build_settings_button(
                                    "btn-modal-import-official",
                                    "settings.modal.component_official",
                                    "打开官方下载页",
                                    None,
                                    PanelBtnStyle::Ghost,
                                    true,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.open_component_official_page(
                                            official_for_click.clone(),
                                            cx,
                                        );
                                    }),
                                ))
                            }),
                    );

                let footer = h_flex()
                    .w_full()
                    .justify_end()
                    .gap(px(8.))
                    .child(build_settings_button(
                        "btn-modal-import-component-cancel",
                        "settings.modal.component_cancel",
                        "取消",
                        None,
                        PanelBtnStyle::Ghost,
                        !submitting,
                        palette,
                        cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                    ))
                    .child(build_settings_button(
                        "btn-modal-import-component-submit",
                        "settings.modal.component_submit",
                        if submitting {
                            "正在导入…"
                        } else {
                            "开始离线导入"
                        },
                        None,
                        PanelBtnStyle::Primary,
                        !submitting,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.submit_import_runtime_component(window, cx);
                        }),
                    ));

                render_modal_shell(
                    "modal-import-component",
                    "settings.modal.import_component",
                    Role::Dialog,
                    format!("离线导入运行组件 {display_name}"),
                    560.,
                    palette.border_strong,
                    format!("离线导入 · {display_name}（{comp_id}）"),
                    palette.text_primary,
                    render_settings_pill(
                        "modal-import-component-badge",
                        SemanticTone::Info,
                        "源目录只读",
                        palette,
                    ),
                    body,
                    footer,
                    palette,
                )
            }
        };

        Some(
            div()
                .id("settings-modal-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.55))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_settings_modal(cx)),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn render_modal_shell(
    modal_id: &'static str,
    a11y_id: &'static str,
    role: Role,
    aria_title: impl Into<SharedString>,
    width: f32,
    border_color: Hsla,
    title: impl Into<SharedString>,
    title_color: Hsla,
    badge: impl IntoElement,
    body: gpui_kit::Div,
    footer: gpui_kit::Div,
    palette: PanelPalette,
) -> gpui_kit::AnyElement {
    let scroll_id = SharedString::from(format!("{modal_id}-scroll"));
    v_flex()
        .id(modal_id)
        .role(role)
        .accessibility_id(a11y_id)
        .aria_label(aria_title)
        .test_support()
        .w(px(width))
        .rounded(px(8.))
        .bg(palette.surface)
        .border_1()
        .border_color(border_color)
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .w_full()
                .px(px(18.))
                .py(px(14.))
                .border_b_1()
                .border_color(palette.hairline)
                .items_center()
                .justify_between()
                .gap(px(8.))
                .flex_shrink_0()
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(gpui_kit::FontWeight::BOLD)
                        .text_color(title_color)
                        .child(title.into()),
                )
                .child(badge),
        )
        .child(
            body.w_full()
                .max_h(px(480.))
                .px(px(18.))
                .py(px(14.))
                .overflow_y_scrollbar()
                .id(scroll_id),
        )
        .child(
            footer
                .w_full()
                .px(px(18.))
                .py(px(12.))
                .border_t_1()
                .border_color(palette.hairline)
                .bg(palette.surface)
                .flex_shrink_0(),
        )
        .into_any_element()
}

fn render_settings_pill(
    id: impl Into<ElementId>,
    tone: SemanticTone,
    label: impl Into<SharedString>,
    palette: PanelPalette,
) -> impl IntoElement {
    let label = label.into();
    let (bg, fg) = match tone {
        SemanticTone::Success => (palette.success_bg, palette.success_fg),
        SemanticTone::Warning => (palette.warning_bg, palette.warning_fg),
        SemanticTone::Danger => (palette.danger_bg, palette.danger_fg),
        SemanticTone::Info => (palette.accent_soft, palette.accent_text),
        SemanticTone::Neutral => (palette.surface_subtle, palette.text_secondary),
    };
    h_flex()
        .id(id)
        .role(Role::Status)
        .aria_label(label.clone())
        .test_support()
        .h(px(22.))
        .px(px(9.))
        .gap(px(5.))
        .rounded(px(999.))
        .bg(bg)
        .items_center()
        .flex_shrink_0()
        .child(div().size(px(5.)).rounded(px(999.)).bg(fg).flex_shrink_0())
        .child(
            div()
                .text_size(px(11.))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(fg)
                .whitespace_nowrap()
                .child(label),
        )
}

#[allow(clippy::too_many_arguments)]
fn build_settings_button(
    id: impl Into<ElementId>,
    a11y_id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    a11y_label: Option<SharedString>,
    style: PanelBtnStyle,
    enabled: bool,
    palette: PanelPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let label = label.into();
    let announced = a11y_label.unwrap_or_else(|| label.clone());
    let base = Button::new(id)
        .accessibility_id(a11y_id)
        .label(label)
        .accessibility_label(announced);
    let styled = match style {
        PanelBtnStyle::Primary => base.primary(),
        PanelBtnStyle::Secondary | PanelBtnStyle::Warning => base.secondary(),
        PanelBtnStyle::Danger => base.danger(),
        PanelBtnStyle::Ghost => base.ghost(),
    };
    let border_color = match (style, enabled) {
        (PanelBtnStyle::Primary, true) => palette.primary_bg,
        (PanelBtnStyle::Primary, false) => palette.border_default,
        (PanelBtnStyle::Secondary, true) => palette.border_strong,
        (PanelBtnStyle::Secondary, false) => palette.border_default,
        (PanelBtnStyle::Warning, true) => palette.warning_border,
        (PanelBtnStyle::Warning, false) => palette.border_default,
        (PanelBtnStyle::Danger, true) => gpui_kit::transparent_black(),
        (PanelBtnStyle::Danger, false) => palette.border_default,
        (PanelBtnStyle::Ghost, _) => gpui_kit::transparent_black(),
    };

    styled
        .disabled(!enabled)
        .h(px(30.))
        .px(px(11.))
        .rounded(px(6.))
        .border_1()
        .border_color(border_color)
        .flex_shrink_0()
        .on_click(on_click)
}

fn settings_card_plain(
    id: &'static str,
    title: &'static str,
    subtitle: &str,
    palette: PanelPalette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    settings_card(id, title, subtitle, None::<gpui_kit::AnyElement>, palette)
}

fn settings_card(
    id: &'static str,
    title: &'static str,
    subtitle: &str,
    right: Option<impl IntoElement>,
    palette: PanelPalette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    v_flex()
        .id(id)
        .role(Role::Region)
        .aria_label(title)
        .w_full()
        .px(px(16.))
        .py(px(14.))
        .gap(px(12.))
        .rounded(px(8.))
        .bg(palette.surface)
        .border_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .w_full()
                .pb(px(10.))
                .border_b_1()
                .border_color(palette.hairline)
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.text_secondary)
                                .child(subtitle.to_string()),
                        ),
                )
                .when_some(right, |this, el| this.child(el)),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_raw_input_field(
    dom_id: impl Into<ElementId>,
    label: &'static str,
    a11y_id: impl Into<SharedString>,
    input: &Entity<InputState>,
    disabled: bool,
    dirty: bool,
    error_text: Option<&str>,
    palette: PanelPalette,
    cx: &App,
) -> gpui_kit::Div {
    render_raw_input_field_opts(
        dom_id, label, a11y_id, input, disabled, dirty, error_text, false, palette, cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_raw_input_field_opts(
    dom_id: impl Into<ElementId>,
    label: &'static str,
    a11y_id: impl Into<SharedString>,
    input: &Entity<InputState>,
    disabled: bool,
    dirty: bool,
    error_text: Option<&str>,
    mask_toggle: bool,
    palette: PanelPalette,
    cx: &App,
) -> gpui_kit::Div {
    let mono = cx.theme().mono_font_family.clone();
    let has_error = error_text.is_some();
    let (wrap_bg, wrap_border) = if has_error {
        (Some(palette.danger_bg), Some(palette.danger_border))
    } else if dirty {
        (Some(palette.warning_bg), Some(palette.warning_border))
    } else {
        (None, None)
    };

    let input_el = Input::new(input)
        .id(dom_id)
        .accessibility_id(a11y_id)
        .aria_label(label)
        .disabled(disabled)
        .appearance(wrap_bg.is_none())
        .w_full()
        .h(px(34.))
        .font_family(mono)
        .text_size(px(12.));
    let input_el = if mask_toggle {
        input_el
            .content_type(InputContentType::Password)
            .mask_toggle()
    } else {
        input_el
    };

    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(5.))
        .child(
            h_flex()
                .w_full()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(label),
                )
                .when(dirty && !has_error, |this| {
                    this.child(
                        div()
                            .size(px(5.))
                            .rounded(px(999.))
                            .bg(palette.warning_fg)
                            .flex_shrink_0(),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .rounded(px(6.))
                .when_some(wrap_bg, |this, bg| this.bg(bg))
                .when_some(wrap_border, |this, border| {
                    this.border_1().border_color(border)
                })
                .child(input_el),
        )
}

fn render_alert_box(
    id: &'static str,
    tone: SemanticTone,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    palette: PanelPalette,
) -> impl IntoElement {
    let (bg, accent_bar, fg) = match tone {
        SemanticTone::Success => (palette.success_bg, palette.success_fg, palette.success_fg),
        SemanticTone::Warning => (palette.warning_bg, palette.warning_fg, palette.warning_fg),
        SemanticTone::Danger => (palette.danger_bg, palette.danger_fg, palette.danger_fg),
        SemanticTone::Info => (palette.accent_soft, palette.accent, palette.accent_text),
        SemanticTone::Neutral => (
            palette.surface_subtle,
            palette.border_strong,
            palette.text_secondary,
        ),
    };
    let icon = match tone {
        SemanticTone::Warning => LucideIcon::TriangleAlert,
        SemanticTone::Danger => LucideIcon::ShieldAlert,
        SemanticTone::Success | SemanticTone::Info => LucideIcon::ShieldCheck,
        SemanticTone::Neutral => LucideIcon::Info,
    };
    let title = title.into();
    let detail = detail.into();
    h_flex()
        .id(id)
        .role(Role::Alert)
        .aria_label(title.clone())
        .test_support()
        .w_full()
        .rounded(px(8.))
        .bg(bg)
        .overflow_hidden()
        .items_stretch()
        .child(div().w(px(3.)).bg(accent_bar).flex_shrink_0())
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .px(px(12.))
                .py(px(10.))
                .gap(px(10.))
                .items_start()
                .child(
                    div()
                        .pt(px(2.))
                        .child(Icon::new(icon).size(px(15.)).text_color(fg).flex_shrink_0()),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.text_secondary)
                                .child(detail),
                        ),
                ),
        )
}
