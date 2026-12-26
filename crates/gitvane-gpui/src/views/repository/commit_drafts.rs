use gpui::Context;
use store::CommitDraft;

use super::RepositoryView;
use super::operations::push_failure;
use super::write_queue::WriteQueue;
use crate::copy;

impl RepositoryView {
    pub(super) fn load_commit_draft(&mut self, cx: &mut Context<Self>) {
        if self.draft_kept || super::workers::remote_endpoint(&self.path).is_some() {
            return;
        }
        let loading = self.runtime.commit_draft(self.path.clone());
        self.spawn_restore(loading, cx, |view, outcome, cx| match outcome {
            Ok(draft) => view.keep_commit_drafts(draft, cx),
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
        let draft = self.composer.stored_draft();
        if !self.draft_kept || draft == self.draft_saved {
            return;
        }
        self.draft_saved = draft.clone();
        let (runtime, path) = (self.runtime.clone(), self.path.clone());
        WriteQueue::spawn(
            &self.draft_save,
            draft,
            copy::COMMIT_DRAFT_FAILED,
            self.messages.clone(),
            move |draft| runtime.save_commit_draft(path.clone(), draft),
            cx,
        );
    }

    fn store_commit_draft_now(&self) -> bool {
        let draft = self.composer.stored_draft();
        self.draft_kept && self.runtime.save_commit_draft_now(&self.path, draft.as_ref()).is_ok()
    }

    pub fn would_lose_commit_text(&self) -> bool {
        self.commit_suggestion.can_bring_back()
            || self.composer.holds_text() && !self.store_commit_draft_now()
    }

    pub(super) fn flush_commit_draft(&self) {
        if self.draft_kept && !self.store_commit_draft_now() {
            tracing::warn!("the commit message could not be stored before the quit");
        }
    }
}
