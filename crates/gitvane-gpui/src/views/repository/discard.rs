use std::path::PathBuf;

use gpui::{AnyElement, AppContext, Context, Entity, SharedString};
use shared_types::DiscardCaptureOutcome;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

use super::RepositoryView;
use super::guarded_destructive_overlay;
use crate::copy;
use crate::element_ids::DISCARD_SAVE_REQUIRED_CONFIRMATION;
use crate::jobs::BackgroundJobs;
use crate::messages::{MessageCentre, MessageSeverity, ToastAction, push_note, push_severity};
use crate::model::{ConsequenceView, DiscardRetry, DiscardSaveRequired, ManagementConfirmation};
use crate::organisms::consequence_confirmation;

pub(crate) fn push_discard<C: AppContext>(
    messages: &Entity<MessageCentre>,
    summary: String,
    outcome: &DiscardCaptureOutcome,
    action: Option<ToastAction>,
    cx: &mut C,
) {
    let (severity, detail) = match (&outcome.discard_id, outcome.not_saved) {
        (Some(_), _) => (
            MessageSeverity::Info,
            (outcome.evicted > 0).then(|| copy::discard_evicted_detail(outcome.evicted)),
        ),
        (None, Some(reason)) => {
            (MessageSeverity::Warning, Some(copy::discard_not_saved_detail(reason).to_owned()))
        }
        (None, None) => (MessageSeverity::Info, None),
    };
    messages.update(cx, |messages, cx| {
        messages.push_severity(severity, summary, detail, action, cx);
        if !outcome.unsaved_paths.is_empty() {
            messages.push_lines(
                MessageSeverity::Warning,
                copy::DISCARD_UNSAVED_PATHS,
                &outcome.unsaved_paths,
                cx,
            );
        }
        if outcome.cleanup_warning.is_some() {
            messages.push_severity(
                MessageSeverity::Warning,
                copy::DISCARD_CLEANUP_WARNING,
                outcome.cleanup_warning.clone(),
                None,
                cx,
            );
        }
    });
}

pub(crate) fn push_restored<C: AppContext>(
    messages: &Entity<MessageCentre>,
    results: Vec<MutationResult>,
    cx: &mut C,
) -> bool {
    let restored = results.into_iter().find_map(|result| match result {
        MutationResult::RestoreDiscard(outcome) => Some(outcome),
        _ => None,
    });
    let Some(restored) = restored else {
        push_note(messages, copy::RESTORE_DISCARD_FAILED, None, cx);
        return false;
    };
    let summary = copy::discard_restore_summary(&restored);
    let lines: Vec<String> =
        restored.conflicted_paths.iter().map(copy::discard_conflict_line).collect();
    messages.update(cx, |messages, cx| {
        if lines.is_empty() {
            messages.push_severity(MessageSeverity::Info, summary, None, None, cx);
        } else {
            messages.push_lines(MessageSeverity::Warning, summary, &lines, cx);
        }
    });
    true
}

pub(crate) fn restore_discard_action<V: 'static>(
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    id: String,
    path: PathBuf,
    restore: fn(&mut V, String, PathBuf, &mut Context<V>),
    cx: &Context<V>,
) -> ToastAction {
    let view = cx.entity().downgrade();
    let action = ToastAction::new(copy::ACTION_RESTORE.as_str(), move |_, cx| {
        let (id, path) = (id.clone(), path.clone());
        if view.update(cx, |view, cx| restore(view, id, path, cx)).is_err() {
            let messages = messages.clone();
            cx.defer(move |cx| push_note(&messages, copy::RETRY_UNAVAILABLE, None, cx));
        }
    });
    action.tracked(jobs, copy::JOB_RESTORING_DISCARD)
}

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
            DiscardRetry::Plan(_) => [&self.path, &self.shown_path()].contains(&&prompt.path),
            DiscardRetry::Mutation(_) => self.shown_path() == prompt.path,
        }
    }

    fn confirm_discard_prompt(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self.discard_prompt.take() {
            if !self.discard_prompt_checkout_current(&prompt) {
                push_severity(
                    &self.messages,
                    MessageSeverity::Warning,
                    copy::DISCARD_PROMPT_STALE.to_owned(),
                    None,
                    None,
                    cx,
                );
                cx.notify();
                return;
            }
            match prompt.retry {
                DiscardRetry::Plan(plan) => self.spawn_plan_at(prompt.path, plan, cx),
                DiscardRetry::Mutation(mutation) => self.run_mutation(mutation, prompt.action, cx),
            }
        }
        cx.notify();
    }

    fn cancel_discard_prompt(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self.discard_prompt.take()
            && self.discard_prompt_checkout_current(&prompt)
        {
            self.reopen_split(&prompt);
        }
        cx.notify();
    }

    pub(super) fn discard_prompt_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entity = cx.entity();
        self.discard_prompt.as_ref().map(|prompt| {
            let confirm = entity.clone();
            let cancel = entity;
            let text = ManagementConfirmation {
                title: prompt.title.as_str(),
                warning: prompt.warning.as_str(),
                confirm: prompt.confirm.as_str(),
                subject: prompt.reason.clone(),
            };
            let consequence = ConsequenceView {
                lines: prompt.paths.iter().cloned().map(SharedString::from).collect(),
                ..ConsequenceView::none()
            };
            let panel = consequence_confirmation(
                DISCARD_SAVE_REQUIRED_CONFIRMATION,
                &text,
                &consequence,
                false,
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
        let action = outcome.discard_id.clone().map(|id| {
            let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
            restore_discard_action(messages, jobs, id, path, Self::restore_discard, cx)
        });
        push_discard(&self.messages, summary, outcome, action, cx);
    }

    pub(super) fn restore_discard(&mut self, id: String, path: PathBuf, cx: &mut Context<Self>) {
        let restoring =
            self.runtime.mutate_all(path, vec![MutationOperation::RestoreDiscard { id }]);
        self.spawn_tracked(
            copy::JOB_RESTORING_DISCARD.as_str(),
            restoring,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(results) => {
                        if push_restored(&view.messages, results, cx) {
                            view.reload(cx);
                        }
                    }
                    Err(error) => {
                        view.report_operation_error(copy::RESTORE_DISCARD_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }
}
