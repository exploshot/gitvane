use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AnyElement, Context};
use shared_errors::{Error, SwitchMutationRefusal};
use shared_types::SwitchChangesChoice;

use super::{RepositoryEvent, RepositoryView};
use crate::copy;
use crate::model::{SwitchDialogAction, SwitchDialogState};
use crate::organisms::{SwitchDialogHandler, switch_dialog};

impl RepositoryView {
    pub(super) fn spawn_switch(
        &mut self,
        target: String,
        reveal: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let resolving = self.runtime.resolve_head_state(self.path.clone());
        self.spawn_restore(resolving, cx, move |view, resolved, cx| match resolved {
            Ok((head_oid, head_branch)) => view.run_switch(
                target,
                SwitchChangesChoice::Unspecified,
                false,
                reveal,
                head_oid,
                head_branch,
                cx,
            ),
            Err(error) => view.report_operation_error(copy::CHECKOUT_FAILED, &error, cx),
        });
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
                let target = dialog.target.clone();
                let reveal = dialog.reveal.clone();
                let head_oid = dialog.head_oid.clone();
                let head_branch = dialog.head_branch.clone();
                let include_untracked = dialog.agree_stash_untracked;
                self.run_switch(
                    target,
                    choice,
                    include_untracked,
                    reveal,
                    head_oid,
                    head_branch,
                    cx,
                );
            }
            SwitchDialogAction::Cancel => self.switch_dialog = None,
        }
        cx.notify();
    }

    fn run_switch(
        &mut self,
        target: String,
        choice: SwitchChangesChoice,
        include_untracked: bool,
        reveal: Option<String>,
        head_oid: Option<String>,
        head_branch: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let path = self.path.clone();
        let working = self.runtime.switch_with_changes(
            path,
            target,
            choice,
            include_untracked,
            head_oid,
            head_branch,
        );
        self.ref_mutations += 1;
        let selected = self.graph_selected.clone();
        let reload_on_refusal = choice != SwitchChangesChoice::Unspecified;
        self.spawn_tracked(copy::JOB_CONTEXT_CHECKOUT, working, cx, move |view, outcome, cx| {
            view.ref_mutations = view.ref_mutations.saturating_sub(1);
            match outcome {
                Ok(result) => {
                    view.switch_dialog = None;
                    view.load_recoverable(cx);
                    view.reload(cx);
                    view.announce(copy::job_finished(copy::JOB_CONTEXT_CHECKOUT), cx);
                    if let Some(detail) = copy::switch_success_detail(&result) {
                        view.announce(detail, cx);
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
        });
    }

    pub(super) fn switch_blocked(
        &mut self,
        reveal: Option<String>,
        error: &Error,
        cx: &mut Context<Self>,
    ) -> bool {
        let Error::SwitchMutationRefused { reason, target, head_oid, head_branch, .. } = error
        else {
            return false;
        };
        match reason {
            SwitchMutationRefusal::StaleHead => {
                self.spawn_switch(target.clone(), reveal, cx);
                true
            }
            SwitchMutationRefusal::FilesInTheWay {
                tracked,
                untracked,
                ignored,
                carry_available,
            } => {
                self.switch_dialog = Some(SwitchDialogState {
                    target: target.clone(),
                    reveal,
                    head_oid: head_oid.clone(),
                    head_branch: head_branch.clone(),
                    tracked: tracked.clone(),
                    untracked: untracked.clone(),
                    ignored: ignored.clone(),
                    carry_available: *carry_available,
                    agree_stash_untracked: false,
                    busy: false,
                });
                self.switch_dialog_focus_pending = true;
                cx.notify();
                true
            }
            SwitchMutationRefusal::CheckedOutElsewhere { branch_name, worktree_path } => {
                let path = PathBuf::from(worktree_path);
                let action = self.retry_action(copy::OPEN_THAT_WORKTREE, cx, move |_view, cx| {
                    cx.emit(RepositoryEvent::Open(path.clone()));
                });
                self.report_operation_error_with_action(
                    copy::switch_checked_out_elsewhere(branch_name),
                    error,
                    Some(action),
                    cx,
                );
                true
            }
            _ => false,
        }
    }

    pub(super) fn switch_dialog_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.switch_dialog.as_ref()?;
        let entity = cx.entity();
        let on_action: SwitchDialogHandler = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.switch_dialog_action(action, cx))
        });
        Some(switch_dialog(dialog, &self.switch_dialog_focus, &on_action))
    }
}
