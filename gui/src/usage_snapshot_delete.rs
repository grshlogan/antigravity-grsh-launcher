use crate::{
    async_runtime::spawn_blocking,
    model::UsageLedger,
    panel::{ControlPanelView, PanelBtnStyle},
    state::Page,
    theme::PanelPalette,
    usage_settings::usage_btn,
};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    component::{h_flex, v_flex},
    div,
    prelude::FluentBuilder as _,
    px,
};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) enum SnapshotDelete {
    #[default]
    Idle,
    Confirm {
        id: String,
        error: Option<String>,
    },
    Submitting(String),
    Succeeded,
}

impl SnapshotDelete {
    pub(crate) fn is_submitting(&self) -> bool {
        matches!(self, Self::Submitting(_))
    }

    pub(crate) fn succeeded(&self) -> bool {
        matches!(self, Self::Succeeded)
    }
}

fn delete_result(reply: Result<Value, String>, id: &str) -> Result<UsageLedger, String> {
    const INDETERMINATE: &str = "未能确认删除结果，请刷新账本后重试。";
    let mut reply = reply.map_err(|_| INDETERMINATE.to_string())?;
    if reply["ok"].as_bool() != Some(true) {
        return Err(match reply.pointer("/error/code").and_then(Value::as_str) {
            Some("USAGE_SNAPSHOT_NOT_FOUND") => "此快照已不存在，请刷新账本。",
            Some("CONFIG_INVALID") => "快照编号无效，请刷新账本。",
            _ => INDETERMINATE,
        }
        .into());
    }
    if reply.pointer("/data/deleted_id").and_then(Value::as_str) != Some(id) {
        return Err(INDETERMINATE.into());
    }
    reply
        .pointer_mut("/data/ledger")
        .map(Value::take)
        .filter(|ledger| ledger["quota_snapshots"].is_array())
        .and_then(|ledger| serde_json::from_value::<UsageLedger>(ledger).ok())
        .filter(|ledger| {
            !ledger
                .quota_snapshots
                .iter()
                .any(|snapshot| snapshot.id == id)
        })
        .ok_or_else(|| INDETERMINATE.to_string())
}

impl ControlPanelView {
    fn can_delete_snapshot(&self) -> bool {
        !self.state.startup_error && !self.usage.is_busy() && !self.usage.accounts_quiet_refreshing
    }

    fn confirm_snapshot_delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.can_delete_snapshot()
            || !matches!(&self.usage.snapshot_delete, SnapshotDelete::Confirm { id: pending, .. } if pending == id)
            || !self
                .usage
                .ledger
                .quota_snapshots
                .iter()
                .any(|snapshot| snapshot.id == id)
        {
            return;
        }
        let id = id.to_string();
        self.usage.snapshot_delete = SnapshotDelete::Submitting(id.clone());
        self.usage.action_busy = true;
        cx.notify();
        let dispatcher = self.settings_dispatcher.clone();
        let request_id = id.clone();
        let query = self.usage.query_filters();
        let speed_mode = self.usage.speed_mode.clone();
        cx.spawn(async move |this, cx| {
            let result = spawn_blocking(cx.background_executor(), move || {
                delete_result(
                    dispatcher("DeleteUsageQuotaSnapshot", json!({"id": request_id})),
                    &request_id,
                )
            })
            .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |panel, cx| {
                    panel.usage.action_busy = false;
                    panel.usage.snapshot_delete = match result {
                        Ok(ledger) => {
                            panel.usage.apply_refreshed_ledger(ledger);
                            panel.sync_usage_ttl_timer(cx);
                            SnapshotDelete::Succeeded
                        }
                        Err(error) => SnapshotDelete::Confirm {
                            id,
                            error: Some(error),
                        },
                    };
                    // A range change during deletion cannot start a dashboard fetch until
                    // the enriched ledger has arrived, so fetch the new range now.
                    if panel.state.page == Page::Usage
                        && (panel.usage.query_filters() != query
                            || panel.usage.speed_mode != speed_mode)
                    {
                        panel.reload_usage_dashboard(false, cx);
                    }
                    panel.clear_close_notice_if_idle();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn render_snapshot_delete(
        &self,
        id: &str,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let confirming = matches!(&self.usage.snapshot_delete, SnapshotDelete::Confirm { id: pending, .. } if pending == id);
        let submitting = matches!(&self.usage.snapshot_delete, SnapshotDelete::Submitting(pending) if pending == id);
        let error = match &self.usage.snapshot_delete {
            SnapshotDelete::Confirm { id: pending, error } if pending == id => error.clone(),
            _ => None,
        };
        let enabled = self.can_delete_snapshot();
        let id = id.to_string();
        let request_id = id.clone();
        v_flex()
            .gap(px(4.))
            .when(!confirming && !submitting, |row| {
                row.child(usage_btn(
                    SharedString::from(format!("btn-usage-delete-snapshot-{id}")),
                    SharedString::from(format!("usage.snapshot.{id}.delete")),
                    "删除快照…",
                    PanelBtnStyle::Ghost,
                    enabled,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        if this.can_delete_snapshot() {
                            this.usage.snapshot_delete = SnapshotDelete::Confirm {
                                id: request_id.clone(),
                                error: None,
                            };
                            cx.notify();
                        }
                    }),
                ))
            })
            .when(submitting, |row| {
                row.child(
                    div()
                        .id("usage-snapshot-delete-pending")
                        .role(Role::Status)
                        .aria_label("正在删除额度快照")
                        .child("正在删除…"),
                )
            })
            .when(confirming, |row| {
                row.child(
                    h_flex()
                        .gap(px(6.))
                        .flex_wrap()
                        .items_center()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .child("删除这条快照及其关联标定记录？"),
                        )
                        .child(usage_btn(
                            "btn-usage-cancel-snapshot-delete",
                            "usage.snapshot.delete.cancel",
                            "取消",
                            PanelBtnStyle::Secondary,
                            true,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.usage.snapshot_delete = SnapshotDelete::Idle;
                                cx.notify();
                            }),
                        ))
                        .child(usage_btn(
                            "btn-usage-confirm-snapshot-delete",
                            "usage.snapshot.delete.confirm",
                            "确认删除",
                            PanelBtnStyle::Danger,
                            enabled,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.confirm_snapshot_delete(&id, cx)
                            }),
                        )),
                )
                .when_some(error, |row, error| {
                    row.child(
                        div()
                            .id("usage-snapshot-delete-error")
                            .test_support()
                            .role(Role::Alert)
                            .aria_label(error.clone())
                            .text_size(px(11.5))
                            .text_color(palette.danger_fg)
                            .child(error),
                    )
                })
            })
    }
}
