use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AnyElement, App, Context, Window};
use shared_types::Signature;
use shared_types::split_changes::{SplitCommitRequest, SplitOutcome};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::modal_focus::ModalFocus;
use super::working_changes::commit_moment;
use super::*;
use crate::model::{DiscardRetry, DiscardSaveRequired, SplitAction, SplitModel};
use crate::organisms::{SplitHandler, SplitModal, split_modal};

pub(super) struct SplitDialog {
    model: Option<SplitModel>,
    pub(super) modal: ModalFocus,
    open: bool,
    creating: bool,
    path: PathBuf,
    sequence: u64,
}

impl SplitDialog {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            model: None,
            modal: ModalFocus::new(cx),
            open: false,
            creating: false,
            path: PathBuf::new(),
            sequence: 0,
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

    pub(super) fn open_split(&mut self, cx: &mut Context<Self>) {
        if !self.release_source(cx) {
            return;
        }
        if self.shown().mutating() {
            return push_note(&self.messages, copy::COMPOSER_BUSY, None, cx);
        }
        self.split.open = true;
        self.split.creating = false;
        self.split.model = None;
        self.split.path = self.shown_path();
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
                    Some(model) => model.relist(listing),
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
            SplitAction::Close => self.split.open = self.split.creating,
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
                    view.report_split(&outcome, cx);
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

    pub(super) fn report_split(&mut self, outcome: &SplitOutcome, cx: &mut Context<Self>) {
        if outcome.hook_changed_files {
            let paths = Some(outcome.hook_changed_paths.join("\n"));
            self.warn(copy::SPLIT_HOOK_EDITED, paths, cx);
        }
        match &outcome.stopped {
            Some(stopped) => {
                let summary = copy::split_stopped(stopped.commit_number);
                let detail = Some(stopped.detail.clone());
                self.messages.update(cx, |messages, cx| {
                    messages.push_severity(MessageSeverity::Error, summary, detail, None, cx)
                });
            }
            None => self.announce(copy::split_created(outcome.commits.len()), cx),
        }
    }

    pub(super) fn split_changes_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.split_modal_open().then(|| {
            let entity = cx.entity();
            let handler: SplitHandler = Rc::new(move |action, cx| {
                entity.update(cx, |view, cx| view.split_action(action, cx))
            });
            split_modal(
                &SplitModal {
                    model: self.split.model.as_ref(),
                    creating: self.split.creating,
                    focus: &self.split.modal.focus,
                    scroll: &self.split.modal.scroll,
                },
                &handler,
            )
        })
    }
}
