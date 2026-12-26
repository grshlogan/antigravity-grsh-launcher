//! Native in-process control API. All mutations serialize on the project control lock.
use crate::ConfigError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
#[cfg(windows)]
#[path = "control_app.rs"]
mod app;
#[cfg(windows)]
#[path = "control_core.rs"]
mod core;
#[cfg(windows)]
#[path = "control_firefox.rs"]
pub(crate) mod firefox;
#[cfg(windows)]
#[path = "control_hotspot.rs"]
pub(crate) mod hotspot;
#[cfg(windows)]
#[path = "control_io.rs"]
pub(crate) mod io;
#[cfg(windows)]
#[path = "control_profiles.rs"]
mod profiles;
#[cfg(windows)]
#[path = "control_proxy.rs"]
mod proxy;
#[cfg(windows)]
#[path = "control_runtime.rs"]
pub(crate) mod runtime;
#[cfg(windows)]
#[path = "control_usage.rs"]
pub(crate) mod usage;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlResponse {
    pub ok: bool,
    pub message: String,
    pub data: Option<Value>,
    pub error: Option<ConfigError>,
    pub status: Option<Value>,
}
pub const ACTIONS: [&str; 67] = [
    "Status",
    "StartApp",
    "StopApp",
    "RestartLangpack",
    "StartFirefox",
    "StartProxy",
    "StopFirefox",
    "StopProxy",
    "StopAll",
    "Verify",
    "SetRoute",
    "GetSettings",
    "ValidateSettings",
    "UpdateSettings",
    "ReloadSettings",
    "GetIntegrity",
    "TrustFiles",
    "ListProfiles",
    "CreateProfile",
    "RegisterProfile",
    "SelectProfile",
    "RenameProfile",
    "DeleteProfile",
    "RelocateProfile",
    "ListProxyProfiles",
    "SelectProxyProfile",
    "RegisterProxyProfile",
    "RenameProxyProfile",
    "DeleteProxyProfile",
    "InspectProxyProfile",
    "GetHotspot",
    "StartHotspot",
    "StopHotspot",
    "SetHotspotMode",
    "ResetHotspot",
    "GetUsageDashboard",
    "GetUsageSession",
    "GetUsageOverlay",
    "GetUsageLedger",
    "ExportUsage",
    "RebuildUsageIndex",
    "SetUsageActiveAccount",
    "SaveUsageAccount",
    "DeleteUsageAccount",
    "AssignUsageSessionAccount",
    "SaveUsagePricing",
    "ProbeUsageQuotaCli",
    "BindUsageCurrentAccount",
    "AssignUsageStepsAccount",
    "BatchAssignUsageAccount",
    "SaveUsageSessionAnnotation",
    "RestoreUsageSessionAttribution",
    "ResetUsageLedger",
    "SetUsageQuotaSoloClaimed",
    "SetUsageSoloWindow",
    "RunAutoUsageQuotaProbe",
    "GetUpdateState",
    "CheckAppUpdate",
    "DismissUpdateVersion",
    "GetRuntimeComponents",
    "InstallRuntimeComponent",
    "ImportRuntimeComponent",
    "VerifyRuntimeComponents",
    "GetCliIntegration",
    "DeleteUsageQuotaSnapshot",
    "SaveUiPreferences",
    "InitializeWorkspace",
];

#[cfg(windows)]
fn is_lightweight_action(action: &str) -> bool {
    matches!(
        action,
        "GetSettings"
            | "ValidateSettings"
            | "GetIntegrity"
            | "ListProfiles"
            | "ListProxyProfiles"
            | "InspectProxyProfile"
            | "GetHotspot"
            | "GetUsageDashboard"
            | "GetUsageSession"
            | "GetUsageOverlay"
            | "GetUsageLedger"
            | "ExportUsage"
            | "GetUpdateState"
            | "CheckAppUpdate"
            | "GetRuntimeComponents"
            | "VerifyRuntimeComponents"
            | "GetCliIntegration"
            | "RebuildUsageIndex"
            | "SetUsageActiveAccount"
            | "SaveUsageAccount"
            | "DeleteUsageAccount"
            | "AssignUsageSessionAccount"
            | "SaveUsagePricing"
            | "ProbeUsageQuotaCli"
            | "BindUsageCurrentAccount"
            | "AssignUsageStepsAccount"
            | "BatchAssignUsageAccount"
            | "SaveUsageSessionAnnotation"
            | "RestoreUsageSessionAttribution"
            | "ResetUsageLedger"
            | "SetUsageQuotaSoloClaimed"
            | "SetUsageSoloWindow"
            | "RunAutoUsageQuotaProbe"
            | "DeleteUsageQuotaSnapshot"
            | "DismissUpdateVersion"
            | "SaveUiPreferences"
            | "InitializeWorkspace"
    )
}

pub fn execute_action(root: &Path, action: &str, payload: Value) -> ControlResponse {
    #[cfg(windows)]
    {
        execute_native(root, action, payload)
    }
    #[cfg(not(windows))]
    {
        let _ = (root, action, payload);
        let error = ConfigError::new(
            "PLATFORM_UNSUPPORTED",
            "platform",
            "控制内核仅支持原生 Windows。",
        );
        ControlResponse {
            ok: false,
            message: error.message.clone(),
            data: None,
            error: Some(error),
            status: None,
        }
    }
}
#[cfg(windows)]
fn execute_native(root: &Path, action: &str, payload: Value) -> ControlResponse {
    use runtime::Context;
    let result = (|| {
        if !ACTIONS.contains(&action) {
            return Err(ConfigError::new(
                "ACTION_UNKNOWN",
                "action",
                "不支持的控制动作。",
            ));
        }
        if action == "InitializeWorkspace" {
            let opts: crate::workspace_init::InitWorkspaceOptions = if payload.is_null() {
                crate::workspace_init::InitWorkspaceOptions::default()
            } else {
                serde_json::from_value(payload).map_err(|_| {
                    ConfigError::new(
                        "CONFIG_INVALID",
                        "payload",
                        "InitializeWorkspace 参数格式无效或包含未知字段。",
                    )
                })?
            };
            let report = crate::workspace_init::initialize_workspace(root, opts)?;
            return Ok(ControlResponse {
                ok: true,
                message: "工作区已初始化并校验内嵌运行脚本。".into(),
                data: Some(serde_json::to_value(report).map_err(|_| {
                    ConfigError::new("CONTROL_SERIALIZE", "report", "无法序列化初始化结果。")
                })?),
                error: None,
                status: None,
            });
        }
        let readonly = [
            "Status",
            "GetSettings",
            "ValidateSettings",
            "GetIntegrity",
            "ListProfiles",
            "ListProxyProfiles",
            "InspectProxyProfile",
            "GetHotspot",
            "GetUsageDashboard",
            "GetUsageSession",
            "GetUsageOverlay",
            "GetUsageLedger",
            "ExportUsage",
            "GetUpdateState",
            "CheckAppUpdate",
            "GetRuntimeComponents",
            "VerifyRuntimeComponents",
            "GetCliIntegration",
        ]
        .contains(&action);
        let lock = if readonly {
            None
        } else {
            let timeout = crate::load(root)
                .map(|v| v.settings.lifecycle.lock_timeout_ms)
                .unwrap_or(2000);
            let path = crate::owned_path(root, ".local/control.lock")?;
            crate::profile::reject_reparse(root, &path)?;
            Some(crate::control_lock(root, timeout)?)
        };
        // Settings and identities are first loaded here, after the mutation lock is held.
        let mut context = Context::new(root)?;
        let outcome = dispatch(&mut context, action, payload);
        let response = finish_action(&mut context, action, outcome, readonly);
        drop(lock);
        Ok(response)
    })();
    match result {
        Ok(response) => response,
        Err(error) => ControlResponse {
            ok: false,
            message: error.message.clone(),
            data: None,
            error: Some(error),
            status: if is_lightweight_action(action) {
                None
            } else {
                Context::new(root).and_then(|context| context.status()).ok()
            },
        },
    }
}
#[cfg(windows)]
fn finish_action(
    context: &mut runtime::Context,
    action: &str,
    mut outcome: crate::Result<(String, Option<Value>)>,
    readonly: bool,
) -> ControlResponse {
    if action != "Status" && is_lightweight_action(action) {
        let status = (!context.warnings.is_empty())
            .then(|| serde_json::json!({"warnings": context.warnings}));
        return match outcome {
            Ok((message, data)) => ControlResponse {
                ok: true,
                message,
                data,
                error: None,
                status,
            },
            Err(error) => ControlResponse {
                ok: false,
                message: error.message.clone(),
                data: None,
                error: Some(error),
                status,
            },
        };
    }
    let refreshed = if action == "Status" {
        false
    } else {
        match runtime::Context::new(&context.root).map(|mut fresh| {
            fresh.hotspot_system = context.hotspot_system.clone();
            fresh
        }) {
            Ok(mut fresh) => {
                fresh.warnings.append(&mut context.warnings);
                *context = fresh;
                true
            }
            Err(error) => {
                if readonly && outcome.is_ok() {
                    outcome = Err(error.clone());
                }
                context.warn_on_error("STATUS_REFRESH_FAILED", Err(error));
                false
            }
        }
    };
    let cached_processes = context.readonly_processes();
    let mut profile_refresh_err = None;
    if let Ok((_, data)) = &mut outcome {
        if action == "UpdateSettings" && refreshed {
            *data = Some(serde_json::json!({"pending_restart":context.pending_restart}));
        } else if [
            "CreateProfile",
            "RegisterProfile",
            "SelectProfile",
            "RenameProfile",
            "DeleteProfile",
            "RelocateProfile",
        ]
        .contains(&action)
            && refreshed
        {
            match &cached_processes {
                Ok(processes) => *data = Some(context.profile_list(processes)),
                Err(error) => profile_refresh_err = Some(error.clone()),
            }
        }
    }
    let status = match &cached_processes {
        Ok(processes) => match context.status_with_processes(processes) {
            Ok(status) => Some(status),
            Err(error) => {
                if readonly && outcome.is_ok() {
                    outcome = Err(error.clone());
                }
                context.warn_on_error("STATUS_REFRESH_FAILED", Err(error));
                Some(serde_json::json!({"warnings":context.warnings}))
            }
        },
        Err(error) => {
            if readonly && outcome.is_ok() {
                outcome = Err(error.clone());
            }
            context.warn_on_error("STATUS_REFRESH_FAILED", Err(error.clone()));
            Some(serde_json::json!({"warnings":context.warnings}))
        }
    };
    if let Some(error) = profile_refresh_err {
        context.warn_on_error("PROFILE_REFRESH_FAILED", Err(error));
    }
    match outcome {
        Ok((message, data)) => ControlResponse {
            ok: true,
            message,
            data,
            error: None,
            status,
        },
        Err(error) => ControlResponse {
            ok: false,
            message: error.message.clone(),
            data: None,
            error: Some(error),
            status,
        },
    }
}

#[cfg(windows)]
fn payload<T: serde::de::DeserializeOwned>(value: Value) -> crate::Result<T> {
    serde_json::from_value(if value.is_null() {
        serde_json::json!({})
    } else {
        value
    })
    .map_err(|_| {
        ConfigError::new(
            "INPUT_JSON",
            "request",
            "请求字段缺失、类型错误或包含未允许的字段。",
        )
    })
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    first_hop: String,
    second_hop: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    key: String,
    value: Value,
}
#[cfg(windows)]
fn all_scope() -> String {
    "all".into()
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    #[serde(default = "all_scope")]
    scope: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddProfile {
    id: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    name: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    id: String,
    new_name: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    id: String,
    delete_files: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Relocate {
    id: String,
    path: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyRename {
    id: String,
    name: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyDelete {
    id: String,
    delete_file: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HotspotMode {
    mode: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HotspotStart {
    #[serde(default)]
    mode: Option<String>,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UsageAccountId {
    account_id: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveUsageAccountPayload {
    account: crate::UsageAccount,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssignUsageSessionPayload {
    session_id: String,
    account_id: String,
    #[serde(default = "default_true")]
    cascade_subagents: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeUsageQuotaCliPayload {
    account_id: String,
    #[serde(default)]
    force_canary: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetUsageSoloWindowPayload {
    op: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    start_ms: Option<u64>,
    #[serde(default)]
    start_iso: Option<String>,
    #[serde(default)]
    start_mode: Option<String>,
    #[serde(default)]
    end_ms: Option<u64>,
    #[serde(default)]
    end_iso: Option<String>,
    #[serde(default)]
    unbounded: Option<bool>,
    #[serde(default)]
    note: Option<String>,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunAutoUsageQuotaProbePayload {
    #[serde(default)]
    force_canary: bool,
}
#[cfg(windows)]
fn default_true() -> bool {
    true
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindUsageCurrentAccountPayload {
    account_id: String,
    #[serde(default)]
    force: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssignUsageStepsAccountPayload {
    session_id: String,
    start_step_idx: i64,
    end_step_idx: i64,
    account_id: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchAssignUsageAccountPayload {
    account_id: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    from_ms: Option<i64>,
    #[serde(default)]
    to_ms: Option<i64>,
    #[serde(default = "default_true")]
    only_unattributed: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveUsageSessionAnnotationPayload {
    session_id: String,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    pinned: Option<bool>,
    #[serde(default)]
    exclude_from_totals: Option<bool>,
    #[serde(default)]
    cascade_subagents: Option<bool>,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveUsagePricingPayload {
    #[serde(default)]
    usd_cny_rate: Option<f64>,
    #[serde(default)]
    overrides: Option<Vec<crate::UsagePriceOverride>>,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreUsageSessionPayload {
    session_id: String,
    #[serde(default = "default_true")]
    cascade_subagents: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResetUsageLedgerPayload {
    confirm: String,
    #[serde(default = "default_true")]
    clear_quota_snapshots: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetUsageQuotaSoloClaimedPayload {
    snapshot_id: String,
    solo_claimed: bool,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetUpdateStatePayload {
    #[serde(default)]
    current_version: Option<String>,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckAppUpdatePayload {
    #[serde(default)]
    force: bool,
    #[serde(default)]
    current_version: Option<String>,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DismissUpdateVersionPayload {
    version: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallRuntimeComponentPayload {
    id: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportRuntimeComponentPayload {
    id: String,
    source_path: String,
}
#[cfg(windows)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyRuntimeComponentsPayload {
    #[serde(default)]
    id: Option<String>,
}

#[cfg(windows)]
fn assert_usage_module_enabled(context: &runtime::Context) -> crate::Result<()> {
    if !context.effective.modules.usage {
        return Err(ConfigError::new(
            "MODULE_DISABLED",
            "modules.usage",
            "用量统计模块未启用。",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn dispatch(
    context: &mut runtime::Context,
    action: &str,
    request: Value,
) -> crate::Result<(String, Option<Value>)> {
    use serde_json::json;
    if [
        "GetUsageDashboard",
        "GetUsageSession",
        "GetUsageOverlay",
        "GetUsageLedger",
        "ExportUsage",
        "RebuildUsageIndex",
        "SetUsageActiveAccount",
        "SaveUsageAccount",
        "DeleteUsageAccount",
        "AssignUsageSessionAccount",
        "SaveUsagePricing",
        "ProbeUsageQuotaCli",
        "BindUsageCurrentAccount",
        "AssignUsageStepsAccount",
        "BatchAssignUsageAccount",
        "SaveUsageSessionAnnotation",
        "RestoreUsageSessionAttribution",
        "ResetUsageLedger",
        "SetUsageQuotaSoloClaimed",
        "SetUsageSoloWindow",
        "DeleteUsageQuotaSnapshot",
    ]
    .contains(&action)
    {
        assert_usage_module_enabled(context)?;
    }
    let mut data = None;
    let message = match action {
        "SelectProxyProfile" => {
            let p: Id = payload(request)?;
            context.select_proxy(&p.id)?;
            "代理配置已选择，未自动替换出口。"
        }
        "RegisterProxyProfile" => {
            let p: crate::ProxyProfile = payload(request)?;
            context.register_proxy(p)?;
            "代理配置已登记。"
        }
        "RenameProxyProfile" => {
            let p: ProxyRename = payload(request)?;
            context.rename_proxy(&p.id, &p.name)?;
            "代理配置显示名称已保存。"
        }
        "DeleteProxyProfile" => {
            let p: ProxyDelete = payload(request)?;
            context.delete_proxy(&p.id, p.delete_file)?;
            "代理配置已按请求删除。"
        }
        "InspectProxyProfile" => {
            let p: Id = payload(request)?;
            data = Some(crate::inspect_proxy(
                &context.root,
                &context.proxy_profile(&p.id)?,
            )?);
            "已生成脱敏预览。"
        }
        "StartHotspot" => {
            let p: HotspotStart = payload(request)?;
            context.start_hotspot(p.mode.as_deref())?;
            "受控热点已启动。"
        }
        "ResetHotspot" => {
            let p: HotspotStart = payload(request)?;
            context.reset_hotspot(p.mode.as_deref())?;
            "受控热点已重置并完成网关验真。"
        }
        "SetHotspotMode" => {
            let p: HotspotMode = payload(request)?;
            context.set_hotspot_mode(&p.mode)?;
            "热点模式已保存。"
        }
        "GetUsageDashboard" => {
            let p: usage::UsageDashboardQuery = payload(request)?;
            data = Some(context.get_usage_dashboard(p)?);
            "用量总览已读取。"
        }
        "GetUsageSession" => {
            let p: usage::UsageSessionQuery = payload(request)?;
            data = Some(context.get_usage_session(p)?);
            "会话用量明细已读取。"
        }
        "GetUsageOverlay" => {
            let p: usage::UsageOverlayQuery = payload(request)?;
            data = Some(context.get_usage_overlay(p)?);
            "胶囊快照已刷新。"
        }
        "ExportUsage" => {
            let p: usage::UsageExportQuery = payload(request)?;
            data = Some(context.export_usage(p)?);
            "脱敏用量数据已导出。"
        }
        "SetUsageActiveAccount" => {
            let p: UsageAccountId = payload(request)?;
            data = Some(context.set_usage_active_account(&p.account_id)?);
            "激活账号已更新。"
        }
        "SaveUsageAccount" => {
            let p: SaveUsageAccountPayload = payload(request)?;
            data = Some(context.save_usage_account(p.account)?);
            "本地账号档案已保存。"
        }
        "DeleteUsageAccount" => {
            let p: UsageAccountId = payload(request)?;
            data = Some(context.delete_usage_account(&p.account_id)?);
            "本地账号档案已删除。"
        }
        "AssignUsageSessionAccount" => {
            let p: AssignUsageSessionPayload = payload(request)?;
            data = Some(context.assign_usage_session_account(
                &p.session_id,
                &p.account_id,
                p.cascade_subagents,
            )?);
            "会话账号归属已更新。"
        }
        "SaveUsagePricing" => {
            let p: SaveUsagePricingPayload = payload(request)?;
            data = Some(context.save_usage_pricing(p.usd_cny_rate, p.overrides)?);
            "离线参考价目与汇率已保存。"
        }
        "ProbeUsageQuotaCli" => {
            let p: ProbeUsageQuotaCliPayload = payload(request)?;
            data = Some(context.probe_usage_quota_cli(&p.account_id, p.force_canary)?);
            "已完成受控代理 CLI 额度探测。"
        }
        "BindUsageCurrentAccount" => {
            let p: BindUsageCurrentAccountPayload = payload(request)?;
            data = Some(context.bind_usage_current_account(&p.account_id, p.force)?);
            "当前登录指纹已绑定到本地账号。"
        }
        "AssignUsageStepsAccount" => {
            let p: AssignUsageStepsAccountPayload = payload(request)?;
            data = Some(context.assign_usage_steps_account(
                &p.session_id,
                p.start_step_idx,
                p.end_step_idx,
                &p.account_id,
            )?);
            "会话步骤区间账号归属已更新。"
        }
        "BatchAssignUsageAccount" => {
            let p: BatchAssignUsageAccountPayload = payload(request)?;
            data = Some(
                context.batch_assign_usage_account(usage::UsageBatchAssignQuery {
                    account_id: p.account_id,
                    project_id: p.project_id,
                    workspace: p.workspace,
                    from_ms: p.from_ms,
                    to_ms: p.to_ms,
                    only_unattributed: p.only_unattributed,
                })?,
            );
            "批量账号归属已更新。"
        }
        "SaveUsageSessionAnnotation" => {
            let p: SaveUsageSessionAnnotationPayload = payload(request)?;
            data = Some(context.save_usage_session_annotation(
                usage::UsageSessionAnnotationQuery {
                    session_id: p.session_id,
                    tags: p.tags,
                    note: p.note,
                    pinned: p.pinned,
                    exclude_from_totals: p.exclude_from_totals,
                    cascade_subagents: p.cascade_subagents,
                },
            )?);
            "会话标注已保存。"
        }
        "RestoreUsageSessionAttribution" => {
            let p: RestoreUsageSessionPayload = payload(request)?;
            data = Some(
                context.restore_usage_session_attribution(&p.session_id, p.cascade_subagents)?,
            );
            "会话账号归属已按原始指纹与基线还原。"
        }
        "ResetUsageLedger" => {
            let p: ResetUsageLedgerPayload = payload(request)?;
            data = Some(context.reset_usage_ledger(&p.confirm, p.clear_quota_snapshots)?);
            "用量账本已备份并重置，账号档案已保留。"
        }
        "SetUsageQuotaSoloClaimed" => {
            let p: SetUsageQuotaSoloClaimedPayload = payload(request)?;
            data = Some(context.set_usage_quota_solo_claimed(&p.snapshot_id, p.solo_claimed)?);
            "额度快照独用标定标记已更新。"
        }
        "DeleteUsageQuotaSnapshot" => {
            let p: Id = payload(request)?;
            data = Some(context.delete_usage_quota_snapshot(&p.id)?);
            "已删除指定的额度快照。"
        }
        "SetUsageSoloWindow" => {
            let p: SetUsageSoloWindowPayload = payload(request)?;
            data = Some(
                context.set_usage_solo_window(usage::SetUsageSoloWindowQuery {
                    op: p.op,
                    id: p.id,
                    account_id: p.account_id,
                    start_ms: p.start_ms,
                    start_iso: p.start_iso,
                    start_mode: p.start_mode,
                    end_ms: p.end_ms,
                    end_iso: p.end_iso,
                    unbounded: p.unbounded,
                    note: p.note,
                })?,
            );
            "独享标定时段已更新。"
        }
        "RunAutoUsageQuotaProbe" => {
            let p: RunAutoUsageQuotaProbePayload = payload(request)?;
            data = Some(context.run_auto_usage_quota_probe(p.force_canary)?);
            "后台定时官方额度探测调度已执行。"
        }
        "GetUpdateState" => {
            let p: GetUpdateStatePayload = payload(request)?;
            data = Some(crate::update::get_update_state(
                &context.root,
                &context.effective,
                p.current_version.as_deref(),
            )?);
            "更新状态已读取。"
        }
        "CheckAppUpdate" => {
            let p: CheckAppUpdatePayload = payload(request)?;
            let core_proxy = context.running_core_socks_proxy();
            data = Some(crate::update::check_app_update(
                &context.root,
                &context.effective,
                core_proxy,
                p.force,
                p.current_version.as_deref(),
            )?);
            "已完成上游更新检查。"
        }
        "DismissUpdateVersion" => {
            let p: DismissUpdateVersionPayload = payload(request)?;
            data = Some(crate::update::dismiss_update_version(
                &context.root,
                &context.effective,
                &p.version,
            )?);
            "已记录忽略的更新版本。"
        }
        "InstallRuntimeComponent" => {
            let p: InstallRuntimeComponentPayload = payload(request)?;
            let core_proxy = context.running_core_socks_proxy();
            let active = context.active_component_processes();
            data = Some(crate::bootstrap::install_runtime_component(
                &context.root,
                &context.effective,
                &p.id,
                core_proxy,
                &active,
            )?);
            "运行组件已通过校验并安装。"
        }
        "ImportRuntimeComponent" => {
            let p: ImportRuntimeComponentPayload = payload(request)?;
            let active = context.active_component_processes();
            data = Some(crate::bootstrap::import_runtime_component(
                &context.root,
                &context.effective,
                &p.id,
                &p.source_path,
                &active,
            )?);
            "运行组件已安全离线导入。"
        }
        "VerifyRuntimeComponents" => {
            let p: VerifyRuntimeComponentsPayload = payload(request)?;
            data = Some(crate::bootstrap::verify_runtime_components(
                &context.root,
                &context.effective,
                p.id.as_deref(),
            )?);
            "已完成运行组件完整性核验。"
        }
        "SetRoute" => {
            let p: Route = payload(request)?;
            context.set_route(&p.first_hop, &p.second_hop)?;
            "路线已保存；没有自动更换出口。"
        }
        "SaveUiPreferences" => {
            let patch = crate::ui_prefs::parse_ui_preferences_patch(request)?;
            context.assert_settings(true)?;
            let (ui, revision) = crate::ui_prefs::save_ui_preferences(&context.root, patch)?;
            context.effective.ui = ui.clone();
            data = Some(json!({
                "ui": ui,
                "revision": revision,
                "pending_restart": context.pending_restart,
            }));
            "界面偏好已原子保存。"
        }
        "UpdateSettings" => {
            let p: Update = payload(request)?;
            context.assert_settings(true)?;
            if p.key == "firefox" || p.key.starts_with("firefox.") {
                context.assert_no_firefox()?;
            }
            let document = crate::editing_document(&context.root, &p.key, &p.value)?;
            let path = context.root.join("config.toml");
            crate::profile::reject_reparse(&context.root, &path)?;
            crate::atomic_write(&path, document.as_bytes())?;
            if let Ok(loaded) = crate::load(&context.root) {
                context.effective.modules = loaded.settings.modules;
                context.effective.usage = loaded.settings.usage;
                context.effective.ui = loaded.settings.ui;
                context.effective.portable.restore_shell_host_home =
                    loaded.settings.portable.restore_shell_host_home;
                context.effective.portable.host_dir_links = loaded.settings.portable.host_dir_links;
                if p.key.starts_with("portable.")
                    && context.effective.portable.enabled
                    && let Ok(Some(home)) = context.portable_home_dir()
                    && home.is_dir()
                {
                    match crate::portable_shell::sync_shell_host_home_profiles(
                        Some(&context.root),
                        &home,
                        context.effective.portable.restore_shell_host_home,
                    ) {
                        Ok(warns) => {
                            for w in warns {
                                context.warnings.push(json!({
                                    "code": "PORTABLE_SHELL_SYNC_WARN",
                                    "message": w,
                                }));
                            }
                        }
                        Err(err) => {
                            context.warn_on_error("PORTABLE_SHELL_SYNC_FAILED", Err(err));
                        }
                    }
                    match crate::portable_shell::sync_host_dir_links(
                        Some(&context.root),
                        &home,
                        &context.effective.portable.host_dir_links,
                        None,
                    ) {
                        Ok(warns) => {
                            for w in warns {
                                context.warnings.push(json!({
                                    "code": "PORTABLE_LINK_SKIPPED",
                                    "message": w,
                                }));
                            }
                        }
                        Err(err) => {
                            context.warn_on_error("PORTABLE_LINK_SYNC_FAILED", Err(err));
                        }
                    }
                }
                let sync = context.sync_langpack_runtime_if_present();
                context.warn_on_error("LANGPACK_SYNC_FAILED", sync);
            }
            "设置已原子保存。"
        }
        "GetIntegrity" | "TrustFiles" => {
            let p: Scope = payload(request)?;
            context.assert_settings(true)?;
            if action == "TrustFiles" {
                context.trust_files(&p.scope)?;
                "已完成必要静态检查并登记文件指纹；未断言外网验证通过。"
            } else {
                data = Some(json!(crate::scan_integrity(
                    &context.root,
                    &context.effective,
                    &p.scope
                )?));
                "已读取文件指纹差异。"
            }
        }
        "CreateProfile" | "RegisterProfile" => {
            let p: AddProfile = payload(request)?;
            context.add_profile(&p.id, &p.path, &p.name, action == "CreateProfile")?;
            "配置目录已登记；未切换账号。"
        }
        "SelectProfile" => {
            let p: Id = payload(request)?;
            context.select_profile(&p.id)?;
            "已选择下次启动使用的配置目录。"
        }
        "RenameProfile" => {
            let p: Rename = payload(request)?;
            context.rename_profile(&p.id, &p.new_name)?;
            "目录及登记已改名，账号数据和启动快照保持不变。"
        }
        "DeleteProfile" => {
            let p: Delete = payload(request)?;
            context.delete_profile(&p.id, p.delete_files)?;
            "配置目录已按请求删除；启动快照保持不变。"
        }
        "RelocateProfile" => {
            let p: Relocate = payload(request)?;
            context.relocate_profile(&p.id, &p.path)?;
            "登记已重定向；原目录未移动或删除。"
        }
        _ => {
            let _: Empty = payload(request)?;
            match action {
                "Status" => "状态已读取。",
                "ListProxyProfiles" => {
                    data = Some(context.proxy_profiles());
                    "代理配置列表已读取。"
                }
                "GetHotspot" => {
                    data = Some(context.hotspot_status());
                    "热点状态已读取。"
                }
                "GetRuntimeComponents" => {
                    data = Some(crate::bootstrap::get_runtime_components(
                        &context.root,
                        &context.effective,
                    )?);
                    "运行组件清单与状态已读取。"
                }
                "GetCliIntegration" => {
                    data = Some(context.get_cli_integration()?);
                    "CLI 集成与认证状态已读取。"
                }
                "StopHotspot" => {
                    context.stop_hotspot()?;
                    "受控热点已停止。"
                }
                "GetUsageLedger" => {
                    data = Some(context.get_usage_ledger()?);
                    "用量账本已读取。"
                }
                "RebuildUsageIndex" => {
                    data = Some(context.rebuild_usage_index()?);
                    "用量增量索引已重建。"
                }
                "GetSettings" => {
                    let mut value = json!({"requested":context.requested,"effective":context.effective,"error":context.settings_error,"pending_restart":context.pending_restart});
                    redact_settings(&mut value);
                    data = Some(value);
                    "设置已读取。"
                }
                "ValidateSettings" => {
                    let mut value = json!(crate::load(&context.root)?);
                    redact_settings(&mut value);
                    data = Some(value);
                    "设置有效；目录健康状态单独报告。"
                }
                "ReloadSettings" => {
                    context.assert_settings(true)?;
                    data = Some(json!({"pending_restart":context.pending_restart}));
                    "设置已重载；活动实例保留原路径和端口。"
                }
                "ListProfiles" => {
                    context.assert_settings(true)?;
                    let processes = context.readonly_processes()?;
                    data = Some(context.profile_list(&processes));
                    "配置目录状态已读取。"
                }
                "StartProxy" => {
                    context.start_proxy()?;
                    "专用核心已启动。"
                }
                "StopProxy" => {
                    context.stop_proxy()?;
                    "专用核心已停止。"
                }
                "StartApp" | "StartFirefox" => {
                    if action == "StartApp" {
                        context.assert_app_module_enabled()?;
                    } else {
                        context.assert_firefox_module_enabled()?;
                        context.assert_selected_profile()?;
                    }
                    let existing = context.recorded_by_pid(runtime::Kind::Core).is_some();
                    context.start_proxy()?;
                    let result = if action == "StartApp" {
                        context.start_app()
                    } else {
                        context.start_firefox()
                    };
                    if result.is_err() && !existing {
                        let cleanup = (|| {
                            let processes = context.project_processes()?;
                            if context.all_app(&processes).is_empty()
                                && context.all_firefox(&processes).is_empty()
                            {
                                context.stop_proxy()?;
                            }
                            Ok(())
                        })();
                        context.warn_on_error("CORE_ROLLBACK_FAILED", cleanup);
                    }
                    result?;
                    if action == "StartApp" {
                        "App 及已启用汉化已通过专用代理启动。"
                    } else {
                        "所选 Firefox 配置目录已通过专用代理启动。"
                    }
                }
                "StopApp" => {
                    context.stop_app()?;
                    "App 已正常关闭，核心保持运行。"
                }
                "StopFirefox" => {
                    context.stop_firefox()?;
                    "Firefox 已正常关闭，核心保持运行。"
                }
                "RestartLangpack" => {
                    if !context.effective.modules.langpack {
                        return Err(ConfigError::new(
                            "MODULE_DISABLED",
                            "modules.langpack",
                            "汉化模块未启用。",
                        ));
                    }
                    context.assert_settings(false)?;
                    context.stop_langpack()?;
                    context.start_langpack()?;
                    "汉化宿主已重新连接。"
                }
                "StopAll" => {
                    let mut first_error = None;
                    for result in [
                        context.stop_app(),
                        context.stop_firefox_unchecked(),
                        context.stop_proxy_hotspot(),
                        context.stop_proxy(),
                    ] {
                        if let Err(error) = result {
                            if first_error.is_none() {
                                first_error = Some(error);
                            } else {
                                context.warn_on_error("STOP_COMPONENT_FAILED", Err(error));
                            }
                        }
                    }
                    if let Some(error) = first_error {
                        return Err(error);
                    }
                    "受管理组件已全部正常停止。"
                }
                "Verify" => {
                    context.verify()?;
                    "设置和所选路线已通过静态检查；这不等同于外网链路验收。"
                }
                _ => {
                    return Err(ConfigError::new(
                        "ACTION_UNKNOWN",
                        "action",
                        "不支持的控制动作。",
                    ));
                }
            }
        }
    };
    Ok((message.into(), data))
}

#[cfg(windows)]
fn redact_settings(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(secret) = map.remove("passphrase") {
                map.insert(
                    "passphrase_configured".into(),
                    Value::Bool(secret.as_str().is_some_and(|v| !v.is_empty())),
                );
            }
            if let Some(proxy_url) = map.get_mut("proxy_url")
                && let Some(raw) = proxy_url.as_str()
            {
                *proxy_url = Value::String(crate::redact_proxy_url(raw));
            }
            for value in map.values_mut() {
                redact_settings(value);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_settings),
        _ => {}
    }
}

#[cfg(all(test, windows))]
mod regression_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn r03_committed_settings_and_profile_keep_success_when_refresh_fails() {
        for (action, payload) in [
            (
                "UpdateSettings",
                json!({"key":"monitor.status_interval_ms","value":1234}),
            ),
            ("CreateProfile", json!({"id":"committed"})),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            crate::initialize(root).unwrap();
            let mut context = runtime::Context::new(root).unwrap();
            let outcome = dispatch(&mut context, action, payload);
            assert!(outcome.is_ok(), "{action}: {outcome:?}");
            let committed = std::fs::read(root.join("config.toml")).unwrap();
            std::fs::write(
                root.join(".local/runtime-settings.json"),
                b"broken snapshot",
            )
            .unwrap();
            let response = finish_action(&mut context, action, outcome, false);
            assert!(
                response.ok,
                "committed {action} changed to failure: {:?}",
                response.error
            );
            assert!(
                response.status.unwrap()["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["code"] == "STATUS_REFRESH_FAILED")
            );
            assert_eq!(std::fs::read(root.join("config.toml")).unwrap(), committed);
            if action == "UpdateSettings" {
                assert!(
                    response.data.is_none(),
                    "failed refresh must not manufacture a stale pending_restart value"
                );
            }
        }
    }

    #[test]
    fn r03_primary_error_is_not_replaced_by_cleanup_or_refresh_failure() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        crate::initialize(root).unwrap();
        let mut context = runtime::Context::new(root).unwrap();
        context.warn_on_error(
            "ROLLBACK_FAILED",
            Err(ConfigError::new("CLEANUP", "test", "cleanup")),
        );
        std::fs::write(
            root.join(".local/runtime-settings.json"),
            b"broken snapshot",
        )
        .unwrap();
        let response = finish_action(
            &mut context,
            "StartApp",
            Err(ConfigError::new("PRIMARY", "test", "primary")),
            false,
        );
        assert_eq!(response.error.unwrap().code, "PRIMARY");
        let status = response.status.unwrap();
        let warnings = status["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|row| row["code"] == "ROLLBACK_FAILED"));
        assert!(
            warnings
                .iter()
                .any(|row| row["code"] == "STATUS_REFRESH_FAILED")
        );
    }

    #[test]
    fn b08_lightweight_actions_skip_full_status_while_preserving_warnings_and_lifecycle_status() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        crate::initialize(root).unwrap();

        for action in [
            "GetSettings",
            "GetUsageLedger",
            "GetCliIntegration",
            "RunAutoUsageQuotaProbe",
        ] {
            let resp = execute_action(root, action, json!({}));
            assert!(resp.ok, "{action}: {:?}", resp.error);
            assert!(
                resp.status.is_none(),
                "{action} must skip full status rebuild when no warnings exist"
            );
        }

        let missing_del = execute_action(
            root,
            "DeleteUsageQuotaSnapshot",
            json!({"id": "nonexistent"}),
        );
        assert!(!missing_del.ok);
        assert_eq!(missing_del.error.unwrap().code, "USAGE_SNAPSHOT_NOT_FOUND");
        assert!(missing_del.status.is_none());

        // When a lightweight action records a warning, status carries only {"warnings": [...]}.
        let mut context = runtime::Context::new(root).unwrap();
        context.warn_on_error(
            "USAGE_CLAIM_DEFERRED",
            Err(ConfigError::new("DEFERRED", "usage", "deferred")),
        );
        let warned = finish_action(
            &mut context,
            "GetUsageLedger",
            Ok(("ok".into(), Some(json!({})))),
            true,
        );
        let st = warned.status.unwrap();
        let obj = st.as_object().unwrap();
        assert_eq!(obj.len(), 1);
        assert_eq!(obj["warnings"][0]["code"], "USAGE_CLAIM_DEFERRED");

        // Status and lifecycle/settings mutations still return full status snapshots.
        let status_resp = execute_action(root, "Status", json!({}));
        assert!(status_resp.ok);
        assert!(status_resp.status.unwrap().get("proxy_running").is_some());

        let update_resp = execute_action(
            root,
            "UpdateSettings",
            json!({"key": "monitor.status_interval_ms", "value": 2500}),
        );
        assert!(update_resp.ok);
        assert!(update_resp.status.unwrap().get("proxy_running").is_some());
    }
}
