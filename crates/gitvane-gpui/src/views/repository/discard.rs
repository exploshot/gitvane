use std::path::PathBuf;

use gpui::{AnyElement, Context, SharedString};
use shared_types::DiscardCaptureOutcome;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

use super::RepositoryView;
use super::guarded_destructive_overlay;
use super::operations::push_note;
use crate::copy;
use crate::element_ids::DISCARD_SAVE_REQUIRED_CONFIRMATION;
use crate::messages::{MessageSeverity, ToastAction};
use crate::model::{ConsequenceView, DiscardRetry, DiscardSaveRequired, ManagementConfirmation};
use crate::organisms::consequence_confirmation_without_shortcut;

impl RepositoryView {
    pub(super) fn open_discard_prompt(
        &mut self,
        prompt: DiscardSaveRequired,
        cx: &mut Context<Self>,
    ) {
        self.discard_prompt = Some(prompt);
        self.discard_prompt_modal.open();
        cx.notify();
    }

    fn discard_prompt_checkout_current(&self, prompt: &DiscardSaveRequired) -> bool {
        match &prompt.retry {
            DiscardRetry::Plan(_) => self.path == prompt.path,
            DiscardRetry::Mutation(_) => self.shown_path() == prompt.path,
        }
    }

    fn confirm_discard_prompt(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self.discard_prompt.take() {
            if !self.discard_prompt_checkout_current(&prompt) {
                self.messages.update(cx, |messages, cx| {
                    messages.push_severity(
                        MessageSeverity::Warning,
                        copy::DISCARD_PROMPT_STALE.to_owned(),
                        None,
                        None,
                        cx,
                    )
                });
                cx.notify();
                return;
            }
            match prompt.retry {
                DiscardRetry::Plan(plan) => self.spawn_plan(plan, cx),
                DiscardRetry::Mutation(mutation) => self.run_mutation(mutation, None, cx),
            }
        }
        cx.notify();
    }

    fn cancel_discard_prompt(&mut self, cx: &mut Context<Self>) {
        self.discard_prompt = None;
        cx.notify();
    }

    pub(super) fn discard_prompt_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entity = cx.entity();
        self.discard_prompt.as_ref().map(|prompt| {
            let confirm = entity.clone();
            let cancel = entity;
            let text = ManagementConfirmation {
                title: copy::DISCARD_SAVE_REQUIRED_TITLE,
                warning: copy::DISCARD_SAVE_REQUIRED_WARNING,
                confirm: copy::DISCARD_WITHOUT_BACKUP,
                subject: prompt.reason.clone(),
            };
            let consequence = ConsequenceView {
                lines: prompt.paths.iter().cloned().map(SharedString::from).collect(),
                ..ConsequenceView::none()
            };
            let panel = consequence_confirmation_without_shortcut(
                DISCARD_SAVE_REQUIRED_CONFIRMATION,
                &text,
                &consequence,
                Box::new(move |_, _, cx| {
                    confirm.update(cx, |view, cx| view.confirm_discard_prompt(cx))
                }),
                Box::new(move |_, _, cx| {
                    cancel.update(cx, |view, cx| view.cancel_discard_prompt(cx))
                }),
            );
            guarded_destructive_overlay(
                panel,
                &self.discard_prompt_modal.focus,
                cx,
                |view, _, cx| view.cancel_discard_prompt(cx),
            )
        })
    }

    pub(super) fn announce_discard(
        &mut self,
        summary: String,
        outcome: &DiscardCaptureOutcome,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        match (&outcome.discard_id, outcome.not_saved) {
            (Some(id), _) => {
                let action = self.restore_discard_action(id.clone(), path, cx);
                let evicted =
                    (outcome.evicted > 0).then(|| copy::discard_evicted_detail(outcome.evicted));
                self.messages.update(cx, |messages, cx| {
                    messages.push_severity(
                        MessageSeverity::Info,
                        summary,
                        evicted,
                        Some(action),
                        cx,
                    )
                });
            }
            (None, Some(reason)) => {
                self.messages.update(cx, |messages, cx| {
                    messages.push_severity(
                        MessageSeverity::Warning,
                        summary,
                        Some(copy::discard_not_saved_detail(reason).to_owned()),
                        None,
                        cx,
                    )
                });
            }
            (None, None) => self.announce(summary, cx),
        }
        if !outcome.unsaved_paths.is_empty() {
            self.messages.update(cx, |messages, cx| {
                messages.push_lines(
                    MessageSeverity::Warning,
                    copy::DISCARD_UNSAVED_PATHS,
                    &outcome.unsaved_paths,
                    cx,
                )
            });
        }
    }

    pub(super) fn restore_discard_action(
        &self,
        id: String,
        path: PathBuf,
        cx: &Context<Self>,
    ) -> ToastAction {
        let view = cx.entity().downgrade();
        let messages = self.messages.clone();
        let action = ToastAction::new(copy::ACTION_RESTORE, move |_, cx| {
            let (id, path) = (id.clone(), path.clone());
            if view.update(cx, |view, cx| view.restore_discard(id, path, cx)).is_err() {
                let messages = messages.clone();
                cx.defer(move |cx| push_note(&messages, copy::RETRY_UNAVAILABLE, None, cx));
            }
        });
        action.tracked(self.jobs.clone(), copy::JOB_RESTORING_DISCARD)
    }

    pub(super) fn restore_discard(&mut self, id: String, path: PathBuf, cx: &mut Context<Self>) {
        let restoring = self
            .runtime
            .mutate_all(path, vec![MutationOperation::RestoreDiscard { id: id.clone() }]);
        self.spawn_tracked(copy::JOB_RESTORING_DISCARD, restoring, cx, move |view, outcome, cx| {
            match outcome {
                Ok(results) => {
                    let restored = results.into_iter().find_map(|result| match result {
                        MutationResult::RestoreDiscard(outcome) => Some(outcome),
                        _ => None,
                    });
                    match restored {
                        Some(restored) => {
                            let summary = copy::discard_restore_summary(&restored);
                            if restored.conflicted_paths.is_empty() {
                                view.announce(summary, cx);
                            } else {
                                let lines: Vec<String> = restored
                                    .conflicted_paths
                                    .iter()
                                    .map(copy::discard_conflict_line)
                                    .collect();
                                view.messages.update(cx, |messages, cx| {
                                    messages.push_lines(
                                        MessageSeverity::Warning,
                                        summary,
                                        &lines,
                                        cx,
                                    )
                                });
                            }
                            view.reload(cx);
                        }
                        None => push_note(&view.messages, copy::RESTORE_DISCARD_FAILED, None, cx),
                    }
                }
                Err(error) => view.report_operation_error(copy::RESTORE_DISCARD_FAILED, &error, cx),
            }
            cx.notify();
        });
    }
}
