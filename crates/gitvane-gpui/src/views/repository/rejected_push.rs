use std::{path::PathBuf, rc::Rc};

use crate::model::lost_unlisted;
use gpui::{AnyElement, App, Context, div, prelude::*, px};
use gpui_base::{h_flex, v_flex};
use shared_errors::{Error, Result};
use shared_types::{PullPolicy, PullTarget, RejectedPush, RemoteCommitLoss};
use workspace_runtime::transport::TransportOperation;

use super::{RepositoryView, modal_focus::ModalFocus};
use crate::atoms::{ButtonKind, ScrollRegion, button, muted_text, press, press_if};
use crate::model::{CommandKind, CommandPlan, CommandReport, short_oid};
use crate::molecules::{Segment, segmented_control};
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};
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
    configured_policy: Result<Option<PullPolicy>>,
    loading: bool,
    selected_policy: PullPolicy,
    list_limit: usize,
    failure: Option<String>,
    pulling: bool,
}

impl RejectedPushState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            modal: ModalFocus::new(cx),
            pending: None,
            report: None,
            protection: Err(copy::REJECTED_PUSH_LOADING.to_owned()),
            confirming: false,
            configured_policy: Ok(None),
            loading: false,
            selected_policy: PullPolicy::Merge,
            list_limit: git_engine::PUSH_LOSS_LIST_LIMIT,
            failure: None,
            pulling: false,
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
        self.close_panels_keeping_conflicts();
        let pending = Rc::new(PendingPush { path, plan });
        self.rejected_push = RejectedPushState::new(cx);
        self.rejected_push.pending = Some(pending);
        self.rejected_push.modal.open();
        self.load_rejected_push(cx);
    }

    fn load_rejected_push(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.rejected_push.pending.clone() else { return };
        let TransportOperation::PushRefspec { request } = &pending.plan.operation else { return };
        let list_limit = self.rejected_push.list_limit;
        let loading = self.runtime.rejected_push(pending.path.clone(), request.clone(), list_limit);
        self.rejected_push.loading = true;
        self.rejected_push.confirming = false;
        self.spawn_restore(loading, cx, move |view, outcome, cx| {
            if view.rejected_push.pending.as_ref().is_some_and(|shown| Rc::ptr_eq(shown, &pending))
                && view.rejected_push.list_limit == list_limit
            {
                if let Err(error) = &outcome {
                    view.warn(copy::REJECTED_PUSH_UNKNOWN, Some(error.to_string()), cx);
                }
                view.rejected_push.loading = false;
                view.rejected_push.report = Some(outcome.map(|(report, protection, policy)| {
                    view.rejected_push.protection = protection.map_err(|error| match error {
                        Error::Validation { reason } => reason,
                        error => error.to_string(),
                    });
                    view.rejected_push.configured_policy = policy;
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
        if self.commands.running().is_some()
            || self.rejected_push.pulling
            || self.rejected_push.loading
        {
            return;
        }
        if overwrite && self.overwrite_shown_push().is_none() {
            return;
        }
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
            let policy = match &self.rejected_push.configured_policy {
                Ok(Some(policy)) => *policy,
                Ok(None) => self.rejected_push.selected_policy,
                Err(_) => return,
            };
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
            request.policy = policy;
            self.rejected_push.pulling = true;
            self.rejected_push.failure = None;
            let mut push = pending.plan.clone();
            if let TransportOperation::PushRefspec { request } = &mut push.operation {
                request.expected_remote_oid = None;
                request.expected_local_oid = None;
            }
            vec![pull, push]
        };
        if overwrite {
            self.rejected_push.pending = None;
        }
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
            branch_name: report.branch_name.clone(),
            expected_oid: report.remote_oid.clone()?,
        })
    }

    pub(super) fn finish_rejected_pull(
        &mut self,
        plan: &CommandPlan,
        outcome: &Result<CommandReport>,
        stopped: bool,
        remote_changed: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.rejected_push.pulling || plan.kind != CommandKind::Pull {
            return;
        }
        self.rejected_push.pulling = false;
        if stopped {
            self.rejected_push.failure = Some(match outcome {
                Ok(report) => report.summary.clone(),
                Err(error) => error.to_string(),
            });
            if remote_changed {
                self.load_rejected_push(cx);
            }
        } else {
            self.rejected_push.pending = None;
        }
        cx.notify();
    }

    pub(super) fn rejected_push_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.rejected_push.pending.as_ref()?;
        let TransportOperation::PushRefspec { request } = &pending.plan.operation else {
            return None;
        };
        let mut summary;
        let mut rows = Vec::new();
        let mut own = false;
        let mut default_branch = None;
        let mut needs_expand = false;
        let mut has_comparison = false;
        match &self.rejected_push.report {
            None => summary = copy::REJECTED_PUSH_LOADING.to_owned(),
            Some(Ok(report)) if report.remote_oid.is_none() => {
                summary =
                    copy::rejected_push_deleted(&request.remote_name, &request.destination_branch);
            }
            Some(Ok(RejectedPush {
                comparison: RemoteCommitLoss::Known { commits, total, lost_total },
                is_default_branch,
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
                has_comparison = true;
                default_branch = *is_default_branch;
                needs_expand = lost_unlisted(commits, *lost_total);
                if !needs_expand && *lost_total > git_engine::PUSH_LOSS_EXPANDED_LIMIT {
                    summary.push(' ');
                    summary
                        .push_str(&copy::rejected_push_limit(git_engine::PUSH_LOSS_EXPANDED_LIMIT));
                }
                rows = commits
                    .iter()
                    .map(|commit| {
                        muted_text(copy::rejected_push_commit(&short_oid(&commit.oid), commit))
                            .into_any_element()
                    })
                    .collect();
                if *total > commits.len()
                    && self.rejected_push.list_limit < git_engine::PUSH_LOSS_EXPANDED_LIMIT
                {
                    let expand = cx.entity();
                    rows.push(
                        button(
                            ButtonKind::Ghost,
                            "rejected-push-more",
                            copy::rejected_push_more(*total, commits.len()),
                            press_if(!self.rejected_push.pulling, move |_, _, cx| {
                                expand.update(cx, |view, cx| {
                                    view.rejected_push.list_limit =
                                        git_engine::PUSH_LOSS_EXPANDED_LIMIT;
                                    view.load_rejected_push(cx);
                                });
                            }),
                        )
                        .into_any_element(),
                    );
                }
            }
            Some(Ok(RejectedPush { comparison: RemoteCommitLoss::Cut { at_least }, .. })) => {
                summary = copy::rejected_push_cut(
                    &request.remote_name,
                    &request.destination_branch,
                    *at_least,
                );
            }
            Some(Ok(_)) => summary = copy::REJECTED_PUSH_UNKNOWN.to_owned(),
            Some(Err(error)) => summary = error.to_string(),
        }
        let close = cx.entity();
        let escape = cx.entity();
        let confirm_overwrite = cx.entity();
        let cancel_confirm = cx.entity();
        let busy_free = self.commands.running().is_none()
            && !self.rejected_push.pulling
            && !self.rejected_push.loading;
        let enabled = busy_free && !self.rejected_push.confirming;
        let can_pull = self.rejected_pull_target().is_some();
        let can_overwrite = self.overwrite_shown_push().is_some();
        let retry = |overwrite: bool, cx: &mut Context<Self>| {
            let (kind, id, label, available) = if overwrite {
                (
                    ButtonKind::Danger,
                    "rejected-push-overwrite",
                    copy::REJECTED_PUSH_OVERWRITE,
                    can_overwrite,
                )
            } else {
                let kind = if own { ButtonKind::Secondary } else { ButtonKind::Primary };
                (kind, "rejected-push-pull", copy::REJECTED_PUSH_PULL, can_pull)
            };
            let entity = cx.entity();
            available.then(|| {
                button(
                    kind,
                    id,
                    label,
                    press_if(
                        enabled && (overwrite || self.rejected_push.configured_policy.is_ok()),
                        move |_, _, cx| {
                            entity.update(cx, |view, cx| view.retry_rejected_push(overwrite, cx))
                        },
                    ),
                )
            })
        };
        let actions = if self.rejected_push.confirming {
            modal_footer()
                .flex_none()
                .h(px(theme::REJECTED_PUSH_ACTIONS_HEIGHT_PX))
                .child(h_flex().flex_1())
                .child(button(
                    ButtonKind::Secondary,
                    "rejected-push-overwrite-cancel",
                    copy::CANCEL,
                    press_if(busy_free, move |_, _, cx| {
                        cancel_confirm.update(cx, |view, cx| {
                            view.rejected_push.confirming = false;
                            cx.notify();
                        })
                    }),
                ))
                .child(button(
                    ButtonKind::Danger,
                    "rejected-push-overwrite-confirm",
                    copy::REJECTED_PUSH_OVERWRITE,
                    press_if(busy_free, move |_, _, cx| {
                        confirm_overwrite.update(cx, |view, cx| view.retry_rejected_push(true, cx))
                    }),
                ))
        } else {
            modal_footer()
                .flex_none()
                .h(px(theme::REJECTED_PUSH_ACTIONS_HEIGHT_PX))
                .child(h_flex().flex_1().children(retry(true, cx)))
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
                ))
                .children(retry(false, cx))
        };
        let notice = if self.rejected_push.loading {
            Some(copy::REJECTED_PUSH_LOADING.to_owned())
        } else if let Some(reason) = &self.rejected_push.failure {
            Some(reason.clone())
        } else if self.rejected_push.protection == Ok(true) {
            Some(copy::rejected_push_protected(&request.remote_name, &request.destination_branch))
        } else if has_comparison && default_branch == Some(true) {
            Some(copy::rejected_push_default_branch(
                &request.remote_name,
                &request.destination_branch,
            ))
        } else if has_comparison && default_branch.is_none() {
            Some(copy::REJECTED_PUSH_DEFAULT_BRANCH_UNKNOWN.to_owned())
        } else if has_comparison && !own && needs_expand {
            Some(copy::REJECTED_PUSH_EXPAND_FIRST.to_owned())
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
        let policy = match &self.rejected_push.configured_policy {
            Err(error) => muted_text(error.to_string()).into_any_element(),
            Ok(Some(policy)) => muted_text(if *policy == PullPolicy::FastForwardOnly {
                copy::REJECTED_PUSH_FF_ONLY.to_owned()
            } else {
                copy::rejected_push_policy(crate::model::policy_label(*policy))
            })
            .into_any_element(),
            Ok(None) => h_flex()
                .gap_3()
                .child(muted_text(copy::REJECTED_PUSH_PULL_WITH))
                .child(segmented_control(
                    [
                        (PullPolicy::Merge, "rejected-push-merge", copy::REJECTED_PUSH_MERGE),
                        (PullPolicy::Rebase, "rejected-push-rebase", copy::REJECTED_PUSH_REBASE),
                    ]
                    .into_iter()
                    .map(|(policy, id, label)| {
                        let select = cx.entity();
                        Segment {
                            id: id.into(),
                            label: label.into(),
                            active: self.rejected_push.selected_policy == policy,
                            focus: None,
                            on_click: press_if(
                                enabled && self.rejected_push.report.is_some(),
                                move |_, _, cx| {
                                    select.update(cx, |view, cx| {
                                        view.rejected_push.selected_policy = policy;
                                        cx.notify();
                                    });
                                },
                            ),
                        }
                    })
                    .collect(),
                ))
                .into_any_element(),
        };
        let row = |id: &'static str, content: Option<AnyElement>| {
            div()
                .flex_none()
                .h(px(theme::REJECTED_PUSH_TEXT_HEIGHT_PX))
                .child(div().size_full().px_3().py_2().children(content).scroll_y(id))
        };
        let text = |text: String| muted_text(text).into_any_element();
        let list_section = v_flex().gap_2().p_3().children(rows).into_any_element();
        let body = crate::atoms::scroll_column("rejected-push-body")
            .child(row("rejected-push-summary", Some(text(summary))))
            .child(row("rejected-push-notice", notice.map(text)))
            .child(row("rejected-push-policy", Some(policy)))
            .child(list_section);
        Some(modal_shell(
            &ModalShell {
                selector: "rejected-push-modal",
                width_px: theme::REJECTED_PUSH_WIDTH_PX,
                height_px: theme::REJECTED_PUSH_HEIGHT_PX,
                focus: &self.rejected_push.modal.focus,
            },
            ModalSections {
                header: modal_bar().flex_none().child(copy::REJECTED_PUSH_TITLE),
                toolbar: div(),
                body: v_flex().flex_1().min_h_0().child(body),
                footer: actions,
            },
            move |_, _, cx| {
                escape.update(cx, |view, cx| {
                    if std::mem::take(&mut view.rejected_push.confirming) {
                        cx.notify();
                        return;
                    }
                    view.rejected_push.pending = None;
                    cx.notify();
                })
            },
        ))
    }
}
