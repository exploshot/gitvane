use std::path::Path;
use std::rc::Rc;

use gpui::Context;
use store::CommitDraft;

use super::RepositoryView;
use super::write_queue::WriteQueue;
use crate::copy;
use crate::messages::push_failure;

impl RepositoryView {
    pub(super) fn load_commit_draft(&mut self, cx: &mut Context<Self>) {
        let path = self.draft_path.clone();
        if self.draft_kept || super::workers::remote_endpoint(&path).is_some() {
            return;
        }
        let loading = self.runtime.commit_draft(path.clone());
        self.spawn_restore(loading, cx, move |view, outcome, cx| match outcome {
            Ok(draft) if view.draft_path == path => view.keep_commit_drafts(draft, cx),
            Ok(_) => {}
            Err(error) => {
                push_failure(&view.messages, copy::COMMIT_DRAFT_FAILED.as_str(), &error, cx)
            }
        });
    }

    fn keep_commit_drafts(&mut self, stored: Option<CommitDraft>, cx: &mut Context<Self>) {
        self.draft_kept = true;
        self.draft_saved = stored.clone();
        if let Some(draft) = stored {
            self.composer.restore(draft);
        }
        cx.notify();
    }

    pub(super) fn persist_commit_draft(&mut self, cx: &mut Context<Self>) {
        if self.draft_path != self.shown_path() {
            return self.follow_shown_draft(cx);
        }
        self.settle_committed_draft(cx);
        let draft = self.storable_draft();
        if !self.draft_kept || draft == self.draft_saved {
            return;
        }
        self.draft_saved = draft.clone();
        let (runtime, path) = (self.runtime.clone(), self.draft_path.clone());
        let drafts = Rc::clone(&self.drafts);
        WriteQueue::spawn(
            &self.draft_save,
            draft,
            copy::COMMIT_DRAFT_FAILED.as_str(),
            self.messages.clone(),
            move |draft| {
                let saving = runtime.save_commit_draft(path.clone(), draft);
                let (drafts, path) = (Rc::clone(&drafts), path.clone());
                async move {
                    let saved = saving.await;
                    drafts.borrow_mut().note_written(&path, saved.is_ok());
                    saved
                }
            },
            cx,
        );
    }

    fn follow_shown_draft(&mut self, cx: &mut Context<Self>) {
        self.draft_path = self.shown_path();
        self.draft_kept = false;
        self.draft_saved = None;
        self.draft_save = Rc::default();
        self.cancel_commit_suggestion(cx);
        self.load_commit_draft(cx);
    }

    fn settle_committed_draft(&mut self, cx: &mut Context<Self>) {
        let path = self.shown_path();
        if self.drafts.borrow_mut().settle_committed(&path, &mut self.composer) {
            cx.notify();
        }
    }

    pub(super) fn forget_committed_message(
        &mut self,
        path: &Path,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        if self.shown_path() == path {
            self.commit_suggestion.committed(message);
            return self.settle_sent_message(message);
        }
        self.drafts.borrow_mut().note_committed(path, message, None);
        let writing = self.runtime.save_commit_draft(path.to_path_buf(), None);
        self.spawn_restore(writing, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                push_failure(&view.messages, copy::COMMIT_DRAFT_FAILED.as_str(), &error, cx);
            }
        });
    }

    pub(super) fn settle_sent_message(&mut self, message: &str) {
        if !self.composer.commit_made(message) {
            self.draft_saved = None;
        }
    }

    fn draft_is_current(&self) -> bool {
        self.draft_kept && self.draft_path == self.shown_path()
    }

    fn storable_draft(&self) -> Option<CommitDraft> {
        self.composer.stored_draft().filter(store::commit_draft_fits)
    }

    pub fn would_lose_commit_text(&self) -> bool {
        let stored = self.draft_is_current()
            && !self.drafts.borrow().unsaved(&self.draft_path)
            && self.storable_draft().is_some();
        self.commit_suggestion.can_bring_back() || self.composer.holds_text() && !stored
    }

    pub(super) fn flush_commit_draft(&self) {
        let draft = self.storable_draft();
        if self.draft_is_current()
            && let Err(error) = self.runtime.save_commit_draft_now(&self.draft_path, draft.as_ref())
        {
            tracing::warn!(%error, "the commit message could not be stored before the quit");
        }
    }
}
