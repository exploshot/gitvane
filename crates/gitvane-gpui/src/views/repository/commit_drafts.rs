use std::rc::Rc;

use gpui::Context;
use store::CommitDraft;

use super::RepositoryView;
use super::operations::push_failure;
use super::write_queue::WriteQueue;
use crate::copy;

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
            Err(error) => push_failure(&view.messages, copy::COMMIT_DRAFT_FAILED, &error, cx),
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
        let draft = self.storable_draft();
        if draft.is_none() {
            self.draft_failed.set(false);
        }
        if !self.draft_kept || self.draft_failed.get() || draft == self.draft_saved {
            return;
        }
        self.draft_saved = draft.clone();
        let (runtime, path) = (self.runtime.clone(), self.draft_path.clone());
        let failed = Rc::clone(&self.draft_failed);
        WriteQueue::spawn(
            &self.draft_save,
            draft,
            copy::COMMIT_DRAFT_FAILED,
            self.messages.clone(),
            move |draft| {
                let saving = runtime.save_commit_draft(path.clone(), draft);
                let failed = Rc::clone(&failed);
                async move {
                    let saved = saving.await;
                    failed.set(saved.is_err());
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
        self.draft_failed = Rc::default();
        self.cancel_commit_suggestion(cx);
        self.commit_suggestion.committed();
        self.load_commit_draft(cx);
    }

    fn storable_draft(&self) -> Option<CommitDraft> {
        self.composer.stored_draft().filter(store::commit_draft_fits)
    }

    pub fn would_lose_commit_text(&self) -> bool {
        let stored = self.draft_kept && !self.draft_failed.get() && self.storable_draft().is_some();
        self.commit_suggestion.can_bring_back() || self.composer.holds_text() && !stored
    }

    pub(super) fn flush_commit_draft(&self) {
        let draft = self.storable_draft();
        if self.draft_kept
            && let Err(error) = self.runtime.save_commit_draft_now(&self.draft_path, draft.as_ref())
        {
            tracing::warn!(%error, "the commit message could not be stored before the quit");
        }
    }
}
