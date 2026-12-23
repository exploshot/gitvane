use std::{path::PathBuf, rc::Rc};

use gpui::{AnyElement, App, Context, div, prelude::*, px};
use gpui_base::v_flex;
use shared_errors::Result;
use shared_types::{PullTarget, RejectedPush, RemoteCommitLoss};
use workspace_runtime::transport::TransportOperation;

use super::{RepositoryView, modal_focus::ModalFocus};
use crate::atoms::{ButtonKind, ScrollRegion, button, muted_text, press, press_if};
use crate::model::{CommandKind, CommandPlan, short_oid};
use crate::organisms::{ModalSections, ModalShell, discard_confirmation, modal_bar, modal_shell};
use crate::{copy, theme};

pub(super) struct PendingPush {
    path: PathBuf,
    plan: CommandPlan,
}

pub(super) struct RejectedPushState {
    pub(super) modal: ModalFocus,
    pub(super) pending: Option<Rc<PendingPush>>,
    report: Option<Result<RejectedPush>>,
    protection: std::result::Result<bool, String>,
    confirming: bool,
}

impl RejectedPushState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            modal: ModalFocus::new(cx),
            pending: None,
            report: None,
            protection: Err(copy::REJECTED_PUSH_LOADING.to_owned()),
            confirming: false,
        }
    }
}

impl RepositoryView {
    pub(super) fn explain_rejected_push(
        &mut self,
        path: PathBuf,
        plan: CommandPlan,
        cx: &mut Context<Self>,
    ) {
        let TransportOperation::PushRefspec { request } = &plan.operation else { return };
        let loading = self.runtime.rejected_push(path.clone(), request.clone());
        self.close_panels();
        let pending = Rc::new(PendingPush { path, plan });
        self.rejected_push = RejectedPushState::new(cx);
        self.rejected_push.pending = Some(pending.clone());
        self.rejected_push.modal.open();
        self.spawn_restore(loading, cx, move |view, outcome, cx| {
            if view.rejected_push.pending.as_ref().is_some_and(|shown| Rc::ptr_eq(shown, &pending))
            {
                if let Err(error) = &outcome {
                    view.warn(copy::REJECTED_PUSH_UNKNOWN, Some(error.to_string()), cx);
                }
                view.rejected_push.report = Some(outcome.map(|(report, protection)| {
                    view.rejected_push.protection = protection.map_err(|error| {
                        view.warn(
                            copy::REJECTED_PUSH_PROTECTION_FAILED,
                            Some(error.to_string()),
                            cx,
                        );
                        error.to_string()
                    });
                    report
                }));
                cx.notify();
            }
        });
        cx.notify();
    }

    fn overwrite_shown_push(&self) -> Option<CommandPlan> {
        let pending = self.rejected_push.pending.as_ref()?;
        let report = self.rejected_push.report.as_ref()?.as_ref().ok()?;
        pending.plan.overwrite(report, self.rejected_push.protection == Ok(true))
    }

    fn retry_rejected_push(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        if overwrite && self.rejected_push.protection.is_err() && !self.rejected_push.confirming {
            self.rejected_push.confirming = true;
            cx.notify();
            return;
        }
        let Some(pending) = self.rejected_push.pending.clone() else { return };
        let plans = if overwrite {
            let Some(Ok(report)) = self.rejected_push.report.as_ref() else { return };
            let Some(plan) = self.commands.overwrite(
                &pending.plan,
                report,
                self.rejected_push.protection == Ok(true),
            ) else {
                return;
            };
            vec![plan]
        } else {
            let Some(target) = self.rejected_pull_target() else { return };
            let Some((remotes, _)) = self.command_context() else { return };
            let mut pull =
                match self.commands.run(CommandKind::Pull, &remotes, pending.plan.branch()) {
                    Ok(plan) => plan,
                    Err(refusal) => {
                        self.warn(refusal.line(), None, cx);
                        return;
                    }
                };
            let TransportOperation::Pull { request } = &mut pull.operation else { return };
            request.target = Some(target);
            let mut push = pending.plan.clone();
            if let TransportOperation::PushRefspec { request } = &mut push.operation {
                request.expected_remote_oid = None;
                request.expected_local_oid = None;
            }
            vec![pull, push]
        };
        self.rejected_push.pending = None;
        self.spawn_command_at(pending.path.clone(), plans, None, cx);
        cx.notify();
    }

    fn rejected_pull_target(&self) -> Option<PullTarget> {
        let pending = self.rejected_push.pending.as_ref()?;
        let TransportOperation::PushRefspec { request } = &pending.plan.operation else {
            return None;
        };
        let report = self.rejected_push.report.as_ref()?.as_ref().ok()?;
        if request.remote_name.is_empty() || request.destination_branch.is_empty() {
            return None;
        }
        Some(PullTarget {
            remote_name: request.remote_name.clone(),
            branch_name: request.destination_branch.clone(),
            expected_oid: report.remote_oid.clone()?,
        })
    }

    pub(super) fn rejected_push_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.rejected_push.pending.as_ref()?;
        let TransportOperation::PushRefspec { request } = &pending.plan.operation else {
            return None;
        };
        let summary;
        let mut rows = Vec::new();
        let mut own = false;
        match &self.rejected_push.report {
            None => summary = copy::REJECTED_PUSH_LOADING.to_owned(),
            Some(Ok(report)) if report.remote_oid.is_none() => {
                summary =
                    copy::rejected_push_deleted(&request.remote_name, &request.destination_branch);
            }
            Some(Ok(RejectedPush {
                comparison: RemoteCommitLoss::Known { commits, total, lost_total },
                ..
            })) => {
                summary = if *lost_total == 0 {
                    copy::REJECTED_PUSH_OWN.to_owned()
                } else {
                    copy::rejected_push_count(
                        &request.remote_name,
                        &request.destination_branch,
                        *total,
                        *lost_total,
                    )
                };
                own = *lost_total == 0;
                rows = commits
                    .iter()
                    .map(|commit| {
                        muted_text(copy::rejected_push_commit(&short_oid(&commit.oid), commit))
                            .into_any_element()
                    })
                    .collect();
                if *total > commits.len() {
                    rows.push(
                        muted_text(copy::rejected_push_more(total - commits.len()))
                            .into_any_element(),
                    );
                }
            }
            Some(Ok(_)) => summary = copy::REJECTED_PUSH_UNKNOWN.to_owned(),
            Some(Err(error)) => summary = error.to_string(),
        }
        let close = cx.entity();
        let escape = cx.entity();
        let enabled = self.commands.running().is_none() && !self.rejected_push.confirming;
        let can_pull = self.rejected_pull_target().is_some();
        let can_overwrite = self.overwrite_shown_push().is_some();
        let actions = v_flex()
            .relative()
            .flex_none()
            .p_3()
            .gap_3()
            .h(px(theme::REJECTED_PUSH_ACTIONS_HEIGHT_PX))
            .children([own, !own].into_iter().map(|overwrite| {
                let available = if overwrite { can_overwrite } else { can_pull };
                let entity = cx.entity();
                let (kind, id, label) = if overwrite {
                    (ButtonKind::Danger, "rejected-push-overwrite", copy::REJECTED_PUSH_OVERWRITE)
                } else {
                    (ButtonKind::Primary, "rejected-push-pull", copy::REJECTED_PUSH_PULL)
                };
                div().flex_none().h(px(theme::BUTTON_H_PX)).children(available.then(|| {
                    button(
                        kind,
                        id,
                        label,
                        press_if(enabled, move |_, _, cx| {
                            entity.update(cx, |view, cx| view.retry_rejected_push(overwrite, cx))
                        }),
                    )
                }))
            }))
            .child(div().absolute().right_3().top_3().child(button(
                ButtonKind::Secondary,
                "rejected-push-close",
                copy::MANAGE_CLOSE,
                press(move |_, _, cx| {
                    close.update(cx, |view, cx| {
                        view.rejected_push.pending = None;
                        cx.notify();
                    })
                }),
            )));
        let body = if self.rejected_push.confirming {
            let confirm = cx.entity();
            let cancel = cx.entity();
            discard_confirmation(
                crate::element_ids::DISCARD_CONFIRMATION,
                copy::REJECTED_PUSH_OVERWRITE,
                &summary,
                copy::REJECTED_PUSH_PROTECTION_UNKNOWN,
                copy::REJECTED_PUSH_OVERWRITE,
                Box::new(move |_, _, cx| {
                    confirm.update(cx, |view, cx| view.retry_rejected_push(true, cx))
                }),
                Box::new(move |_, _, cx| {
                    cancel.update(cx, |view, cx| {
                        view.rejected_push.confirming = false;
                        cx.notify();
                    })
                }),
            )
            .into_any_element()
        } else {
            v_flex().gap_2().p_3().children(rows).into_any_element()
        };
        let body = crate::atoms::scroll_column("rejected-push-body").child(body);
        let notice = if self.rejected_push.protection == Ok(true) {
            Some(copy::rejected_push_protected(&request.remote_name, &request.destination_branch))
        } else if can_overwrite && self.rejected_push.protection.is_err() {
            self.rejected_push
                .protection
                .as_ref()
                .err()
                .map(|reason| copy::rejected_push_protection_unknown(reason))
        } else if !can_pull {
            Some(copy::REJECTED_PUSH_NO_TARGET.to_owned())
        } else if own {
            Some(copy::REJECTED_PUSH_PULL_OWN.to_owned())
        } else {
            None
        };
        Some(modal_shell(
            &ModalShell {
                selector: "rejected-push-modal",
                width_px: theme::REJECTED_PUSH_WIDTH_PX,
                height_px: theme::REJECTED_PUSH_HEIGHT_PX,
                focus: &self.rejected_push.modal.focus,
            },
            ModalSections {
                header: modal_bar().flex_none().child(copy::REJECTED_PUSH_TITLE),
                toolbar: v_flex().flex_none().children(
                    [(Some(summary), "rejected-push-summary"), (notice, "rejected-push-notice")]
                        .into_iter()
                        .map(|(text, id)| {
                            div()
                                .flex_none()
                                .h(px(theme::REJECTED_PUSH_TEXT_HEIGHT_PX))
                                .p_3()
                                .children(text.map(muted_text))
                                .scroll_y(id)
                        }),
                ),
                body: v_flex().flex_1().min_h_0().child(body),
                footer: actions,
            },
            move |_, _, cx| {
                escape.update(cx, |view, cx| {
                    view.rejected_push.pending = None;
                    cx.notify();
                })
            },
        ))
    }
}
