use std::{path::PathBuf, rc::Rc};

use gpui::{AnyElement, App, Context, div, prelude::*, px};
use gpui_base::v_flex;
use shared_errors::Result;
use shared_types::{RejectedPush, RemoteCommitLoss};
use workspace_runtime::transport::TransportOperation;

use super::{RepositoryView, modal_focus::ModalFocus};
use crate::atoms::{ButtonKind, ScrollRegion, button, muted_text, press, press_if};
use crate::model::{CommandKind, CommandPlan, short_oid};
use crate::molecules::option_row;
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_shell};
use crate::{copy, theme};

pub(super) struct PendingPush {
    path: PathBuf,
    plan: CommandPlan,
}

pub(super) struct RejectedPushState {
    pub(super) modal: ModalFocus,
    pub(super) pending: Option<Rc<PendingPush>>,
    report: Option<Result<RejectedPush>>,
}

impl RejectedPushState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self { modal: ModalFocus::new(cx), pending: None, report: None }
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
        self.rejected_push.pending = Some(pending.clone());
        self.rejected_push.report = None;
        self.rejected_push.modal.open();
        self.spawn_restore(loading, cx, move |view, outcome, cx| {
            if view.rejected_push.pending.as_ref().is_some_and(|shown| Rc::ptr_eq(shown, &pending))
            {
                view.rejected_push.report = Some(outcome);
                cx.notify();
            }
        });
        cx.notify();
    }

    fn overwrite_shown_push(&self) -> Option<CommandPlan> {
        let pending = self.rejected_push.pending.as_ref()?;
        let report = self.rejected_push.report.as_ref()?.as_ref().ok()?;
        let protected =
            pending.plan.branch().is_none_or(|branch| self.management.branch_protected(branch));
        pending.plan.overwrite(report, protected)
    }

    fn retry_rejected_push(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        if self.commands.running().is_some() {
            return;
        }
        let Some(pending) = self.rejected_push.pending.clone() else { return };
        let plans = if overwrite {
            let Some(plan) = self.overwrite_shown_push() else { return };
            vec![plan]
        } else {
            let Some((remotes, _)) = self.command_context() else { return };
            let pull = match self.commands.run(CommandKind::Pull, &remotes, pending.plan.branch()) {
                Ok(plan) => plan,
                Err(refusal) => {
                    self.warn(refusal.line(), None, cx);
                    return;
                }
            };
            let mut push = pending.plan.clone();
            if let TransportOperation::PushRefspec { request } = &mut push.operation {
                request.expected_remote_oid = None;
            }
            vec![pull, push]
        };
        self.rejected_push.pending = None;
        self.spawn_command_at(pending.path.clone(), plans, None, cx);
        cx.notify();
    }

    pub(super) fn rejected_push_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.rejected_push.pending.as_ref()?;
        let TransportOperation::PushRefspec { request } = &pending.plan.operation else {
            return None;
        };
        let mut summary = copy::REJECTED_PUSH_UNKNOWN.to_owned();
        let mut rows = Vec::new();
        let mut lost = None;
        match &self.rejected_push.report {
            None => summary = copy::REJECTED_PUSH_LOADING.to_owned(),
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
                    )
                };
                lost = Some(copy::rejected_push_lost(*lost_total));
                let mut commits = commits.iter().collect::<Vec<_>>();
                commits.sort_by_key(|commit| !commit.would_be_lost);
                rows = commits
                    .into_iter()
                    .map(|commit| {
                        option_row(
                            copy::rejected_push_commit(&short_oid(&commit.oid), &commit.subject),
                            muted_text(copy::rejected_push_author(
                                &commit.author,
                                commit.would_be_lost,
                            )),
                        )
                    })
                    .collect();
            }
            Some(Ok(_)) | Some(Err(_)) => {}
        }
        let close = cx.entity();
        let pull = cx.entity();
        let overwrite = cx.entity();
        let escape = cx.entity();
        let enabled = self.commands.running().is_none();
        let actions = v_flex()
            .flex_none()
            .h(px(theme::REJECTED_PUSH_ACTIONS_HEIGHT_PX))
            .p_3()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(button(
                        ButtonKind::Primary,
                        "rejected-push-pull",
                        copy::REJECTED_PUSH_PULL,
                        press_if(enabled, move |_, _, cx| {
                            pull.update(cx, |view, cx| view.retry_rejected_push(false, cx))
                        }),
                    ))
                    .child(button(
                        ButtonKind::Secondary,
                        "rejected-push-close",
                        copy::REJECTED_PUSH_CLOSE,
                        press(move |_, _, cx| {
                            close.update(cx, |view, cx| {
                                view.rejected_push.pending = None;
                                cx.notify();
                            })
                        }),
                    )),
            )
            .children(self.overwrite_shown_push().map(|_| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(button(
                        ButtonKind::Danger,
                        "rejected-push-overwrite",
                        copy::REJECTED_PUSH_OVERWRITE,
                        press_if(enabled, move |_, _, cx| {
                            overwrite.update(cx, |view, cx| view.retry_rejected_push(true, cx))
                        }),
                    ))
                    .children(lost.map(muted_text))
            }));
        Some(modal_shell(
            &ModalShell {
                selector: "rejected-push-modal",
                width_px: theme::REJECTED_PUSH_WIDTH_PX,
                height_px: theme::REJECTED_PUSH_HEIGHT_PX,
                focus: &self.rejected_push.modal.focus,
            },
            ModalSections {
                header: modal_bar().flex_none().child(copy::REJECTED_PUSH_TITLE),
                toolbar: div()
                    .flex_none()
                    .h(px(theme::REJECTED_PUSH_SUMMARY_HEIGHT_PX))
                    .p_3()
                    .overflow_hidden()
                    .child(summary),
                body: div().flex().flex_col().flex_1().min_h_0().child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .gap_2()
                        .p_3()
                        .children(rows)
                        .scroll_y("rejected-push-commits"),
                ),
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
