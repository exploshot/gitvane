use std::path::PathBuf;

use gpui::{AnyElement, Context};
use shared_errors::{Error, SwitchMutationRefusal};
use shared_types::{SwitchChangesChoice, SwitchWithChangesRequest};

use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::copy;
use crate::model::{SwitchDialogAction, SwitchDialogOperation, SwitchDialogState};
use crate::organisms::{SwitchDialogHandler, switch_dialog};
use crate::views::bind;

impl RepositoryView {
    pub(super) fn spawn_switch(
        &mut self,
        target: String,
        reveal: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let (expected_head_oid, expected_branch) = match &self.state {
            RepositoryState::Ready(data) => {
                (data.head_oid(&self.path), data.head_branch().map(|branch| branch.name.clone()))
            }
            _ => {
                self.warn(copy::REFUSAL_TARGET_CHANGED, None, cx);
                return;
            }
        };
        self.run_switch(
            SwitchWithChangesRequest {
                target,
                choice: SwitchChangesChoice::Unspecified,
                include_untracked: false,
                expected_head_oid,
                expected_branch,
            },
            reveal,
            cx,
        );
    }

    pub(super) fn switch_dialog_action(
        &mut self,
        action: SwitchDialogAction,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.switch_dialog.as_mut() else {
            return;
        };
        if dialog.busy {
            return;
        }
        match action {
            SwitchDialogAction::ToggleUntrackedConsent => {
                dialog.agree_stash_untracked = !dialog.agree_stash_untracked;
            }
            SwitchDialogAction::Choose(choice) => {
                if !dialog.choice_enabled(choice) {
                    return;
                }
                dialog.busy = true;
                let request = SwitchWithChangesRequest {
                    target: dialog.target.clone(),
                    choice,
                    include_untracked: dialog.agree_stash_untracked,
                    expected_head_oid: dialog.head_oid.clone(),
                    expected_branch: dialog.head_branch.clone(),
                };
                let reveal = dialog.reveal.clone();
                match dialog.operation.clone() {
                    SwitchDialogOperation::Checkout => self.run_switch(request, reveal, cx),
                    SwitchDialogOperation::Merge(mut plan) => {
                        plan.operations = plan
                            .operations
                            .into_iter()
                            .map(|operation| {
                                workspace_runtime::mutations::MutationOperation::MergeWithChanges {
                                    request: request.clone(),
                                    operation: Box::new(operation),
                                }
                            })
                            .collect();
                        self.switch_dialog = None;
                        self.spawn_plan(*plan, cx);
                    }
                    SwitchDialogOperation::Pull(mut plan, _) => {
                        let pull = match plan.operation {
                            workspace_runtime::transport::TransportOperation::Pull { request }
                            | workspace_runtime::transport::TransportOperation::PullWithChanges {
                                request,
                                ..
                            } => request,
                            _ => return,
                        };
                        plan.operation =
                            workspace_runtime::transport::TransportOperation::PullWithChanges {
                                request: pull,
                                changes: request,
                            };
                        self.switch_dialog = None;
                        self.spawn_command_at(self.path.clone(), vec![*plan], None, cx);
                    }
                }
            }
            SwitchDialogAction::Cancel => self.switch_dialog = None,
        }
        cx.notify();
    }

    fn run_switch(
        &mut self,
        request: SwitchWithChangesRequest,
        reveal: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let reload_on_refusal = request.choice != SwitchChangesChoice::Unspecified;
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let working = async move {
            let outcome = runtime.switch_with_changes(path.clone(), request.clone()).await;
            if request.choice == SwitchChangesChoice::Unspecified
                && let Err(Error::SwitchMutationRefused {
                    reason: SwitchMutationRefusal::StaleHead,
                    context,
                    ..
                }) = &outcome
                && (context.head_branch.is_some() || request.expected_branch.is_none())
            {
                return runtime
                    .switch_with_changes(
                        path,
                        SwitchWithChangesRequest {
                            expected_head_oid: context.head_oid.clone(),
                            expected_branch: context.head_branch.clone(),
                            ..request
                        },
                    )
                    .await;
            }
            outcome
        };
        self.ref_mutations += 1;
        let selected = self.graph_selected.clone();
        self.spawn_tracked(
            copy::JOB_CONTEXT_CHECKOUT.as_str(),
            working,
            cx,
            move |view, outcome, cx| {
                view.ref_mutations = view.ref_mutations.saturating_sub(1);
                match outcome {
                    Ok(result) => {
                        view.switch_dialog = None;
                        view.load_recoverable(cx);
                        view.reload(cx);
                        view.announce(copy::job_finished(copy::JOB_CONTEXT_CHECKOUT), cx);
                        if let Some(returned) = &result.switch_return {
                            view.announce_local_changes(returned, cx);
                        }
                        if let Some(warning) = result.post_checkout_warning {
                            view.warn(warning, None, cx);
                        }
                        if view.graph_selected == selected
                            && let Some(sha) = &reveal
                        {
                            view.select_revealed(sha, cx);
                        }
                    }
                    Err(error) => {
                        if reload_on_refusal {
                            view.reload(cx);
                        }
                        if !view.switch_blocked(reveal, &error, cx) {
                            view.switch_dialog = None;
                            view.report_operation_error(copy::CHECKOUT_FAILED, &error, cx);
                        }
                    }
                }
            },
        );
    }

    pub(super) fn switch_blocked(
        &mut self,
        reveal: Option<String>,
        error: &Error,
        cx: &mut Context<Self>,
    ) -> bool {
        let Error::SwitchMutationRefused { reason, context, .. } = error else {
            return false;
        };
        let mut dialog = SwitchDialogState {
            operation: SwitchDialogOperation::Checkout,
            target: context.target.clone(),
            reveal,
            head_oid: context.head_oid.clone(),
            head_branch: context.head_branch.clone(),
            tracked: Vec::new(),
            untracked: Vec::new(),
            ignored: Vec::new(),
            carry_available: false,
            head_moved: matches!(reason, SwitchMutationRefusal::StaleHead)
                || self.switch_dialog.as_ref().is_some_and(|state| state.head_moved),
            agree_stash_untracked: false,
            busy: false,
        };
        match reason {
            SwitchMutationRefusal::StaleHead => {}
            SwitchMutationRefusal::FilesInTheWay {
                tracked,
                untracked,
                ignored,
                carry_available,
            } => {
                dialog.tracked = tracked.clone();
                dialog.untracked = untracked.clone();
                dialog.ignored = ignored.clone();
                dialog.carry_available = *carry_available;
            }
            SwitchMutationRefusal::UntrackedConsentRequired { paths } => {
                if let Some(previous) = &self.switch_dialog {
                    dialog.tracked = previous.tracked.clone();
                }
                dialog.untracked = paths.clone();
            }
            SwitchMutationRefusal::CheckedOutElsewhere { branch_name, worktree_path } => {
                self.switch_dialog = None;
                let path = PathBuf::from(worktree_path);
                let action =
                    self.retry_action(copy::OPEN_THAT_WORKTREE.as_str(), cx, move |_view, cx| {
                        cx.emit(RepositoryEvent::Open(path.clone()));
                    });
                self.report_operation_error_with_action(
                    copy::switch_checked_out_elsewhere(branch_name),
                    error,
                    Some(action),
                    cx,
                );
                return true;
            }
            _ => return false,
        }
        self.switch_dialog = Some(dialog);
        self.switch_dialog_focus_pending = true;
        cx.notify();
        true
    }

    pub(super) fn integration_blocked(
        &mut self,
        operation: SwitchDialogOperation,
        error: &Error,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.switch_blocked(None, error, cx) {
            return false;
        }
        if let Some(dialog) = &mut self.switch_dialog {
            dialog.operation = operation;
        }
        true
    }

    pub(super) fn switch_dialog_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.switch_dialog.as_ref()?;
        let on_action: SwitchDialogHandler = bind(&cx.entity(), Self::switch_dialog_action);
        Some(switch_dialog(dialog, &self.switch_dialog_focus, &on_action))
    }
}
