use crate::messages::push_severity;
use crate::views::bind;
use std::path::{Path, PathBuf};

use gitvane_core::split_suggestion::PreparedSplitSuggestion;
use gpui::{AnyElement, App, Context, Window};
use shared_types::Signature;
use shared_types::split_changes::{SplitCommitRequest, SplitOutcome};
use tokio::sync::watch;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::modal_focus::ModalFocus;
use super::working_changes::commit_moment;
use super::*;
use crate::model::{
    AskFlow, AskPhase, DiscardRetry, DiscardSaveRequired, SplitAction, SplitModel, SplitPlans,
};
use crate::organisms::{SplitModal, ai_help_consent_dialog, split_modal};
use texts::Label;

pub(super) struct SplitDialog {
    pub(super) model: Option<SplitModel>,
    kept: SplitPlans,
    pub(super) modal: ModalFocus,
    open: bool,
    pub(super) creating: bool,
    pub(super) path: PathBuf,
    sequence: u64,
    pub(super) ask: AskFlow,
    pub(super) prepared: Option<PreparedSplitSuggestion>,
    pub(super) cancel: Option<watch::Sender<bool>>,
}

impl SplitDialog {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            model: None,
            kept: SplitPlans::default(),
            modal: ModalFocus::new(cx),
            open: false,
            creating: false,
            path: PathBuf::new(),
            sequence: 0,
            ask: AskFlow::default(),
            prepared: None,
            cancel: None,
        }
    }

    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut App) {
        self.modal.take_focus(window, cx);
    }
}

impl RepositoryView {
    pub(super) fn split_modal_open(&self) -> bool {
        self.split.open && matches!(self.state, RepositoryState::Ready(_))
    }

    pub fn open_split(&mut self, cx: &mut Context<Self>) {
        if self.shown().stored_at().is_some() {
            return;
        }
        if self.composer.amend() {
            return push_note(&self.messages, copy::SPLIT_NOT_WHILE_AMENDING, None, cx);
        }
        if let Some(kind) = self.unfinished_operation() {
            let job = kind.job_label();
            let line = Label::sentence(move || copy::split_waits(job));
            return push_note(&self.messages, line, None, cx);
        }
        if !self.release_source(cx) {
            return;
        }
        if self.split.creating || self.shown().mutating() {
            return push_note(&self.messages, copy::COMPOSER_BUSY, None, cx);
        }
        self.cancel_split_suggestion();
        self.split.open = true;
        self.split.creating = false;
        let worktree = self.shown_path();
        self.split.kept.keep(&self.split.path, self.split.model.take());
        self.split.model = self.split.kept.resume(&worktree);
        self.split.path = worktree;
        self.split.sequence += 1;
        self.split.modal.open();
        self.load_split(cx);
        cx.notify();
    }

    pub(super) fn reopen_split(&mut self, prompt: &DiscardSaveRequired) {
        let DiscardRetry::Mutation(mutation) = &prompt.retry else {
            return;
        };
        let asked_to_split = mutation.operations.iter().any(|operation| {
            matches!(operation.guarded(), MutationOperation::CreateSplitCommits { .. })
        });
        if asked_to_split && self.split.model.is_some() {
            self.split.open = true;
            self.split.modal.open();
        }
    }

    fn load_split(&mut self, cx: &mut Context<Self>) {
        let sequence = self.split.sequence;
        let listing = self.runtime.read_operation(
            self.split.path.clone(),
            ReadOperation::ListSplitBlocks {},
            ReadResult::into_list_split_blocks,
        );
        self.spawn_tracked(copy::JOB_LISTING_SPLIT, listing, cx, move |view, outcome, cx| {
            if view.split.sequence != sequence || !view.split.open {
                return;
            }
            match outcome {
                Ok(listing) => match &mut view.split.model {
                    Some(model) => {
                        if model.relist(listing) {
                            push_note(&view.messages, copy::SPLIT_PLAN_RESET, None, cx);
                        }
                    }
                    None => {
                        view.split.model = Some(SplitModel::new(listing, view.composer.snapshot()));
                    }
                },
                Err(error) => {
                    view.split.open = false;
                    view.report_operation_error(copy::SPLIT_LIST_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    fn split_action(&mut self, action: SplitAction, cx: &mut Context<Self>) {
        match action {
            SplitAction::Close => {
                self.cancel_split_suggestion();
                self.split.open = self.split.creating;
            }
            SplitAction::Suggest => self.start_split_suggestion(cx),
            SplitAction::AllowSuggestion => self.allow_split_suggestion(cx),
            SplitAction::CancelSuggestion => self.cancel_split_suggestion(),
            SplitAction::Create => self.create_split(cx),
            action => {
                if let Some(model) = &mut self.split.model
                    && !self.split.creating
                {
                    model.apply(action);
                }
            }
        }
        cx.notify();
    }

    fn create_split(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.split.model.as_ref().filter(|_| !self.split.creating) else {
            return;
        };
        let plan = match model.plan() {
            Ok(plan) => plan,
            Err(error) => return self.report_operation_error(copy::SPLIT_FAILED, &error, cx),
        };
        let author = match self.composer.author(self.identity.as_ref()) {
            Ok(author) => author,
            Err(refusal) => return push_note(&self.messages, refusal.line(), None, cx),
        };
        let moment = commit_moment();
        let author = Signature {
            name: author.name,
            email: author.email,
            timestamp: moment.timestamp,
            offset_minutes: moment.offset_minutes,
        };
        let no_verify = self.composer.skip_hooks();
        self.cancel_split_suggestion();
        self.split.creating = true;
        let sequence = self.split.sequence;
        let operation = MutationOperation::CreateSplitCommits {
            request: SplitCommitRequest { plan, author, no_verify },
        };
        let path = self.split.path.clone();
        let creating = self.runtime.mutation_operation(
            path.clone(),
            operation.clone(),
            MutationResult::into_create_split_commits,
        );
        self.spawn_tracked(copy::JOB_SPLITTING, creating, cx, move |view, outcome, cx| {
            let current = view.split.sequence == sequence;
            if current {
                view.split.creating = false;
            }
            match outcome {
                Ok(outcome) => {
                    if current {
                        view.split.open = false;
                    }
                    view.report_split(&path, &outcome, cx);
                }
                Err(error) => {
                    let prompt = save_required_mutation(
                        &error,
                        copy::JOB_SPLITTING,
                        copy::SPLIT_FAILED,
                        &[operation],
                        None,
                        path,
                    );
                    match prompt {
                        Some(prompt) if current && view.discard_prompt.is_none() => {
                            view.split.open = false;
                            view.open_discard_prompt(prompt, cx)
                        }
                        _ => {
                            view.report_operation_error(copy::SPLIT_FAILED, &error, cx);
                            if current {
                                view.load_split(cx);
                            }
                        }
                    }
                }
            }
            view.reload(cx);
            cx.notify();
        });
    }

    fn settle_split_plan(&mut self, worktree: &Path, outcome: &SplitOutcome) {
        let plan = if self.split.path == worktree {
            self.split.model.take()
        } else {
            self.split.kept.resume(worktree)
        };
        if outcome.stopped.is_some()
            && let Some(mut plan) = plan
        {
            plan.committed(outcome.commits.len());
            self.split.kept.keep(worktree, Some(plan));
        }
    }

    pub(super) fn report_split(
        &mut self,
        worktree: &Path,
        outcome: &SplitOutcome,
        cx: &mut Context<Self>,
    ) {
        self.settle_split_plan(worktree, outcome);
        if outcome.hook_changed_files {
            let paths = Some(outcome.hook_changed_paths.join("\n"));
            self.warn(copy::SPLIT_HOOK_EDITED, paths, cx);
        }
        match &outcome.stopped {
            Some(stopped) => {
                let number = stopped.commit_number;
                let summary = Label::sentence(move || copy::split_stopped(number));
                let detail = Some(stopped.detail.clone());
                push_severity(&self.messages, MessageSeverity::Error, summary, detail, None, cx);
            }
            None => self.announce(
                {
                    let count = outcome.commits.len();
                    Label::sentence(move || copy::split_created(count))
                },
                cx,
            ),
        }
    }

    pub(super) fn split_consent_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prepared = self.split.prepared.as_ref().filter(|_| self.split_modal_open())?;
        Some(ai_help_consent_dialog(
            prepared.request.details(),
            &self.commit_suggestion_focus,
            &self.commit_suggestion_file_scroll,
            &bind(&cx.entity(), Self::split_action),
            SplitAction::AllowSuggestion,
            SplitAction::CancelSuggestion,
        ))
    }

    pub(super) fn split_changes_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.split_modal_open().then(|| {
            let handler = bind(&cx.entity(), Self::split_action);
            split_modal(
                &SplitModal {
                    model: self.split.model.as_ref(),
                    creating: self.split.creating,
                    suggesting: (self.ai_help_off == Some(false))
                        .then(|| self.split.ask.phase() != AskPhase::Idle),
                    focus: &self.split.modal.focus,
                    scroll: &self.split.modal.scroll,
                },
                &handler,
            )
        })
    }
}
