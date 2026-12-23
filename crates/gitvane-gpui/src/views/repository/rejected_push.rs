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
    protected: Option<bool>,
}

impl RejectedPushState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self { modal: ModalFocus::new(cx), pending: None, report: None, protected: None }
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
                view.rejected_push.report = Some(outcome.map(|(report, protection)| {
                    view.rejected_push.protected = match protection {
                        Ok(protected) => protected,
                        Err(error) => {
                            view.warn(
                                copy::REJECTED_PUSH_PROTECTION_FAILED,
                                Some(error.to_string()),
                                cx,
                            );
                            None
                        }
                    };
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
        pending.plan.overwrite(report, self.rejected_push.protected == Some(true))
    }

    fn retry_rejected_push(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        if self.commands.running().is_some() {
            return;
        }
        let Some(pending) = self.rejected_push.pending.clone() else { return };
        let plans = if overwrite {
            let Some(Ok(report)) = self.rejected_push.report.as_ref() else { return };
            let Some(plan) = self.commands.overwrite(
                &pending.plan,
                report,
                self.rejected_push.protected == Some(true),
            ) else {
                return;
            };
            vec![plan]
        } else {
            if !matches!(&self.rejected_push.report, Some(Ok(report)) if report.remote_oid.is_some())
            {
                return;
            }
            let Some((remotes, _)) = self.command_context() else { return };
            let mut pull =
                match self.commands.run(CommandKind::Pull, &remotes, pending.plan.branch()) {
                    Ok(plan) => plan,
                    Err(refusal) => {
                        self.warn(refusal.line(), None, cx);
                        return;
                    }
                };
            pull.use_branch_pull_policy = true;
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

    pub(super) fn rejected_push_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.rejected_push.pending.as_ref()?;
        let TransportOperation::PushRefspec { request } = &pending.plan.operation else {
            return None;
        };
        let summary;
        let mut rows = Vec::new();
        let mut lost = None;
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
                    )
                };
                own = *lost_total == 0;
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
            Some(Ok(_)) => summary = copy::REJECTED_PUSH_UNKNOWN.to_owned(),
            Some(Err(error)) => summary = error.to_string(),
        }
        let close = cx.entity();
        let pull = cx.entity();
        let overwrite = cx.entity();
        let escape = cx.entity();
        let enabled = self.commands.running().is_none();
        let can_pull =
            matches!(&self.rejected_push.report, Some(Ok(report)) if report.remote_oid.is_some());
        let pull_row = div()
            .flex_none()
            .h(px(theme::BUTTON_H_PX))
            .flex()
            .items_center()
            .gap_3()
            .children(can_pull.then(|| {
                button(
                    if own { ButtonKind::Secondary } else { ButtonKind::Primary },
                    "rejected-push-pull",
                    copy::REJECTED_PUSH_PULL,
                    press_if(enabled, move |_, _, cx| {
                        pull.update(cx, |view, cx| view.retry_rejected_push(false, cx))
                    }),
                )
            }))
            .children((can_pull && own).then(|| muted_text(copy::REJECTED_PUSH_PULL_OWN)));
        let can_overwrite = self.overwrite_shown_push().is_some();
        let overwrite_row = div()
            .flex_none()
            .h(px(theme::BUTTON_H_PX))
            .flex()
            .items_center()
            .gap_3()
            .children(can_overwrite.then(|| {
                button(
                    ButtonKind::Danger,
                    "rejected-push-overwrite",
                    copy::REJECTED_PUSH_OVERWRITE,
                    press_if(enabled, move |_, _, cx| {
                        overwrite.update(cx, |view, cx| view.retry_rejected_push(true, cx))
                    }),
                )
            }))
            .children(lost.filter(|_| can_overwrite).map(muted_text))
            .children((can_pull && self.rejected_push.protected == Some(true)).then(|| {
                muted_text(copy::rejected_push_protected(
                    &request.remote_name,
                    &request.destination_branch,
                ))
            }));
        let (first, second) =
            if own { (overwrite_row, pull_row) } else { (pull_row, overwrite_row) };
        let actions = v_flex()
            .flex_none()
            .h(px(theme::REJECTED_PUSH_ACTIONS_HEIGHT_PX))
            .p_3()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(first.flex_1().min_w_0())
                    .child(button(
                        ButtonKind::Secondary,
                        "rejected-push-close",
                        copy::MANAGE_CLOSE,
                        press(move |_, _, cx| {
                            close.update(cx, |view, cx| {
                                view.rejected_push.pending = None;
                                cx.notify();
                            })
                        }),
                    )),
            )
            .child(second);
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
