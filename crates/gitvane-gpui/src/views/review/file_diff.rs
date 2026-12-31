use super::*;

use crate::messages::push_note;

impl ReviewView {
    pub(super) fn load_local_diff(&mut self, cx: &mut Context<Self>) {
        let linked = self.linked.as_ref().map(|linked| linked.path.clone());
        let Some((base, head, file, previous)) = self.model.local_diff_request() else {
            if let Some(path) = linked {
                self.load_sources(path, DiffSlot::Request, cx);
            }
            return;
        };
        let Some(path) = linked else {
            if self.repository_unlinked() && !self.model.shows_drawing_text() {
                let line = copy::REVIEW_IMAGE_UNLINKED.to_owned();
                self.notice_once(REVIEW_IMAGE_UNLINKED_GROUP, line, cx);
            }
            return;
        };
        let generation = self.model.diff.generation();
        let loading = self.runtime.review_file_diff(path.clone(), base, head, file, previous);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_DIFF.as_str(),
            loading,
            cx,
            move |view, outcome, cx| match view.model.apply_local_diff(generation, outcome) {
                Ok(DiffEffect::Applied) => {
                    view.apply_pending_jump();
                    view.load_images(path.clone(), generation, DiffSlot::Request, cx);
                    view.load_uassets(path.clone(), generation, DiffSlot::Request, cx);
                    view.load_sounds(path.clone(), generation, DiffSlot::Request, cx);
                    view.load_sources(path, DiffSlot::Request, cx);
                }
                Ok(DiffEffect::Failed(detail)) => {
                    push_note(&view.messages, copy::REVIEW_DIFF_FAILED, Some(detail), cx)
                }
                Ok(_) => {}
                Err(error) => {
                    view.apply_pending_jump();
                    view.report(copy::REVIEW_DIFF_FAILED.as_str(), &error, cx)
                }
            },
        );
    }

    pub(super) fn load_sources(&mut self, path: PathBuf, slot: DiffSlot, cx: &mut Context<Self>) {
        let requests = self.slot_diff_mut(slot).source_requests();
        if requests.is_empty() {
            return;
        }
        let loading = self.runtime.diff_sources(path, requests);
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this, cx| {
            let label = copy::JOB_LOADING_HIGHLIGHTING;
            let outcome =
                track_routine(&jobs, &messages, label, loading, |_| JobOutcome::Finished, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if let DiffEffect::Failed(detail) =
                        view.slot_diff_mut(slot).apply_sources(outcome)
                    {
                        push_note(&messages, copy::HIGHLIGHT_SOURCE_FAILED, Some(detail), cx);
                    }
                    view.model.recolor_threads();
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl DiffMediaHost for ReviewView {
    type Slot = DiffSlot;

    fn media_diff(&self, slot: DiffSlot) -> &DiffModel {
        self.slot_diff(slot)
    }

    fn media_diff_mut(&mut self, slot: DiffSlot) -> &mut DiffModel {
        self.slot_diff_mut(slot)
    }

    fn media_path(&self, _slot: DiffSlot) -> Option<PathBuf> {
        self.linked.as_ref().map(|linked| linked.path.clone())
    }

    fn media_services(
        &self,
    ) -> (&RepositoryRuntime, &Entity<BackgroundJobs>, &Entity<MessageCentre>) {
        (&self.runtime, &self.jobs, &self.messages)
    }

    fn lfs_consent_slot(&mut self) -> &mut Option<crate::organisms::LfsConsent> {
        &mut self.lfs_consent
    }

    fn lfs_text_found(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        match slot {
            DiffSlot::Request => self.load_local_diff(cx),
            DiffSlot::Commit => {
                if let Some(index) = self.commits.shown().and_then(|shown| shown.selected()) {
                    self.select_commit_file(index, cx)
                }
            }
        }
    }
}
