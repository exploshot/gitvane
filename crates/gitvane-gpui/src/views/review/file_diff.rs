use super::*;

impl ReviewView {
    pub(super) fn load_local_diff(&mut self, cx: &mut Context<Self>) {
        let linked = self.linked.as_ref().map(|linked| linked.path.clone());
        let Some((base, head, file, previous)) = self.model.local_diff_request() else {
            if let Some(path) = linked {
                self.load_sources(path, cx);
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
        let generation = self.model.diff().generation();
        let loading = self.runtime.review_file_diff(path.clone(), base, head, file, previous);
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_DIFF, loading, cx, move |view, outcome, cx| {
            match view.model.apply_local_diff(generation, outcome) {
                Ok(DiffEffect::Applied) => {
                    view.apply_pending_jump();
                    view.load_images(path.clone(), generation, (), cx);
                    view.load_uassets(path.clone(), generation, (), cx);
                    view.load_sources(path, cx);
                }
                Ok(DiffEffect::Failed(detail)) => view.messages.update(cx, |messages, cx| {
                    messages.push(copy::REVIEW_DIFF_FAILED, Some(detail), cx)
                }),
                Ok(_) => {}
                Err(error) => {
                    view.apply_pending_jump();
                    view.report(copy::REVIEW_DIFF_FAILED, &error, cx)
                }
            }
        });
    }

    pub(super) fn load_sources(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let requests = self.shown_diff_mut().source_requests();
        let commit = self.commits.shown().map(|shown| shown.request.clone());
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
                    if view.commits.shown().map(|shown| &shown.request) != commit.as_ref() {
                        return;
                    }
                    if let DiffEffect::Failed(detail) = view.shown_diff_mut().apply_sources(outcome)
                    {
                        messages.update(cx, |messages, cx| {
                            messages.push(copy::HIGHLIGHT_SOURCE_FAILED, Some(detail), cx)
                        });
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
    type Slot = ();

    fn media_diff(&self, (): ()) -> &DiffModel {
        self.shown_diff()
    }

    fn media_diff_mut(&mut self, (): ()) -> &mut DiffModel {
        self.shown_diff_mut()
    }

    fn media_path(&self) -> Option<PathBuf> {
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

    fn lfs_text_found(&mut self, (): (), cx: &mut Context<Self>) {
        match self.commits.shown().and_then(|shown| shown.selected()) {
            Some(index) => self.select_commit_file(index, cx),
            None => self.load_local_diff(cx),
        }
    }
}
