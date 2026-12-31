use super::*;
use crate::messages::push_failure;
use crate::runtime::keychain_answer_count;

impl ReviewView {
    pub(crate) fn reload_if_unavailable(&mut self, cx: &mut Context<Self>) {
        let unavailable = self.model.availability() == ReviewAvailability::Unavailable;
        if !self.loading && (self.blocked.is_some() || unavailable) {
            self.load(cx);
        }
    }

    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        self.ownership_subscription = None;
        self.ownership.reset();
        let generation = self.model.begin();
        self.files_settled = false;
        self.load_drafts(cx);
        self.loading = true;
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED.as_str(), cx) else {
            self.loading = false;
            self.model.fail(generation);
            return;
        };
        let answered = keychain_answer_count();
        let loading = self.runtime.provider_review(repository, self.model.target().number);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if view.model.admits(generation) {
                    view.loading = false;
                    view.blocked = match &outcome {
                        Err(Error::CredentialStoreUnavailable { reason }) => Some(*reason),
                        _ => None,
                    };
                    if view.blocked.is_some() && keychain_answer_count() != answered {
                        view.load(cx);
                        return;
                    }
                }
                match outcome {
                    Ok(detail) => {
                        let diagnostics: Vec<String> = detail
                            .diagnostics
                            .iter()
                            .map(|diagnostic| diagnostic.message.clone())
                            .collect();
                        let applied = view.model.apply(generation, detail);
                        if !matches!(applied, Ok(false)) {
                            view.report_diagnostics(
                                REVIEW_DIAGNOSTICS_GROUP,
                                copy::REVIEW_DIAGNOSTICS,
                                &diagnostics,
                                cx,
                            );
                        }
                        match applied {
                            Ok(true) => {
                                view.refresh_check_detail(cx);
                                view.select(0, cx);
                                view.sync_blame(cx);
                                view.constellation.set_drawable(HashSet::new());
                                view.absorb_files(0, cx);
                                view.settle_drafts_if_behind(cx);
                                view.reconcile_constellation_head(cx);
                                view.load_comments(generation, cx);
                                view.load_review_marks(false, cx);
                                view.load_stored_issues(generation, cx);
                                view.load_linked_repository(cx);
                                view.load_status(generation, 0, cx);
                                view.refresh_merge_options(true, cx);
                            }
                            Ok(false) => {}
                            Err(error) => {
                                view.report(copy::REVIEW_DIFF_FAILED.as_str(), &error, cx)
                            }
                        }
                    }
                    Err(error) => {
                        if view.model.fail(generation) {
                            view.report(copy::REVIEW_LOAD_FAILED.as_str(), &error, cx);
                        }
                    }
                }
            },
        );
        cx.notify();
    }

    pub(super) fn retry_sign_in(&mut self, cx: &mut Context<Self>) {
        let asking = self.runtime.ask_keychain_again();
        self.spawn_tracked(copy::JOB_LOADING_REVIEW.as_str(), asking, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report(copy::ACCOUNTS_LOAD_FAILED.as_str(), &error, cx);
            }
        });
    }

    fn load_status(&mut self, generation: u64, attempt: u32, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED.as_str(), cx) else {
            return;
        };
        let loading = self.runtime.provider_review_status(repository, self.model.target().number);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_STATUS.as_str(),
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(status) => {
                    let (checks_failures, diagnostics) = split_status_diagnostics(&status);
                    match view.model.apply_status(generation, status) {
                        StatusEffect::Applied => {
                            view.refresh_check_detail(cx);
                            view.report_checks_failure(&checks_failures, cx);
                            view.report_diagnostics(
                                REVIEW_STATUS_DIAGNOSTICS_GROUP,
                                copy::REVIEW_DIAGNOSTICS,
                                &diagnostics,
                                cx,
                            );
                        }
                        StatusEffect::Superseded => {}
                        StatusEffect::HeadMoved if attempt < STATUS_RELOAD_LIMIT => {
                            view.load_status(generation, attempt + 1, cx);
                        }
                        StatusEffect::HeadMoved => {
                            let moved = Error::Validation {
                                reason: copy::REVIEW_STATUS_HEAD_MOVED.to_owned(),
                            };
                            view.report(copy::REVIEW_LOAD_FAILED.as_str(), &moved, cx);
                        }
                    }
                }
                Err(error) => {
                    if view.model.admits(generation) {
                        view.report(copy::REVIEW_LOAD_FAILED.as_str(), &error, cx);
                    }
                }
            },
        );
    }

    pub(super) fn reload_drafts_if_pending(&mut self, cx: &mut Context<Self>) {
        if self.drafts.take_reload() {
            self.load_drafts(cx);
        }
    }

    pub(crate) fn pull_requests_synced(&mut self, cx: &mut Context<Self>) {
        if self.drafts.count() > 0 && !self.drafts.inline_open() {
            self.load_drafts(cx);
        }
    }

    pub(super) fn report_lost_edits(&mut self, lost: Vec<String>, cx: &mut Context<Self>) {
        for text in lost {
            let reason = format!("{}: {text}", copy::REVIEW_DRAFT_EDIT_GONE.as_str());
            self.report(
                copy::REVIEW_DRAFT_EDIT_DROPPED.as_str(),
                &Error::Validation { reason },
                cx,
            );
        }
    }

    fn settle_drafts_if_behind(&mut self, cx: &mut Context<Self>) {
        if self.current_head().is_some_and(|head| self.drafts.needs_placing(&head)) {
            self.load_drafts(cx);
        }
    }

    pub(crate) fn load_waiting(&mut self, cx: &mut Context<Self>) {
        let target = self.model.target();
        let listing = self.runtime.outbox_entries(
            target.connection_id.clone(),
            target.remote_id.clone(),
            target.number,
        );
        self.spawn_tracked(None, listing, cx, |view, outcome, cx| match outcome {
            Ok(entries) => {
                view.model.form.waiting = review_waits(&entries);
                cx.notify();
            }
            Err(Error::RecordNotFound { .. }) => {}
            Err(error) => view.report(copy::OUTBOX_LOAD_FAILED.as_str(), &error, cx),
        });
    }

    pub(super) fn load_drafts(&mut self, cx: &mut Context<Self>) {
        self.load_waiting(cx);
        let Some(generation) = self.drafts.begin_load() else {
            return;
        };
        let review = self.model.target().workspace_review();
        let loading = self.runtime.load_review_drafts(review, self.current_head());
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_DRAFTS.as_str(),
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(mut snapshot) => {
                    let unsettled = snapshot.unsettled.take();
                    if view.drafts.new_failure(unsettled.as_ref())
                        && let Some(error) = unsettled
                    {
                        view.report(copy::REVIEW_DRAFT_PLACE_FAILED.as_str(), &error, cx);
                    }
                    match view.drafts.apply(generation, snapshot) {
                        Ok(lost) => {
                            view.report_lost_edits(lost, cx);
                            view.drafts_changed();
                        }
                        Err(error) => {
                            view.drafts.fail(generation);
                            view.report(copy::REVIEW_DRAFT_MARKS_FAILED.as_str(), &error, cx);
                        }
                    }
                }
                Err(error) => {
                    if view.drafts.fail(generation) {
                        view.report(copy::REVIEW_DRAFTS_LOAD_FAILED.as_str(), &error, cx);
                    }
                }
            },
        );
        cx.notify();
    }

    fn load_remaining_files(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.model.pending_files_cursor().is_none() {
            self.files_settled = true;
            self.load_dependencies(cx);
            if self.snapshot_key.is_none() {
                self.stream_snapshot_checks(generation, cx);
            }
            return;
        }
        if self.linked.is_some() {
            self.model.mark_files_capped();
            self.files_settled = true;
            self.load_dependencies(cx);
            if self.snapshot_key.is_none() {
                self.stream_snapshot_checks(generation, cx);
            }
            return;
        }
        self.stream_snapshot_files(generation, cx);
    }

    fn stream_snapshot_files(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED.as_str(), cx) else {
            self.files_settled = true;
            self.load_dependencies(cx);
            return;
        };
        let opening = self.runtime.open_review_stream(
            repository,
            self.model.target().number,
            self.snapshot_priority(),
        );
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let job = jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_LOADING_REVIEW_FILES, cx));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut following = None;
            let outcome = match opening.await {
                Ok(mut stream) => match this.upgrade() {
                    Some(view) => {
                        view.update(cx, |view, cx| {
                            if let Some(previous) = view.snapshot_key.replace(stream.key.clone()) {
                                view.close_snapshot_stream(&previous, cx);
                            }
                        });
                        let followed = Self::follow_snapshot(
                            &this,
                            &runtime,
                            &mut stream,
                            generation,
                            job,
                            cx,
                        )
                        .await;
                        following = Some(stream);
                        followed
                    }
                    None => {
                        if let Err(error) = runtime.close_review_stream(&stream.key) {
                            push_failure(&messages, copy::REVIEW_FILES_FAILED, &error, cx);
                        }
                        Ok(None)
                    }
                },
                Err(error) => Err(error),
            };
            let finished = if outcome.is_ok() { JobOutcome::Finished } else { JobOutcome::Failed };
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.model.admits(generation) {
                        view.settle_streamed_files(outcome, cx);
                    }
                    cx.notify();
                });
            }
            settle(&jobs, &messages, job, finished, cx);
            if let Some(mut stream) = following {
                Self::follow_external_writes(&this, &runtime, &mut stream, generation, cx).await;
            }
        })
        .detach();
    }

    fn stream_snapshot_checks(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.checks_opening == Some(generation) {
            return;
        }
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED.as_str(), cx) else {
            return;
        };
        let opening = self.runtime.open_review_stream(
            repository,
            self.model.target().number,
            self.snapshot_priority(),
        );
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        self.checks_opening = Some(generation);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let opened = opening.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.checks_opening == Some(generation) {
                        view.checks_opening = None;
                    }
                    if let Ok(stream) = &opened
                        && let Some(previous) = view.snapshot_key.replace(stream.key.clone())
                    {
                        view.close_snapshot_stream(&previous, cx);
                    }
                });
            }
            let followed = match opened {
                Ok(mut stream) => {
                    if this.upgrade().is_none() {
                        runtime.close_review_stream(&stream.key)
                    } else {
                        Self::follow_checks(&this, &runtime, &mut stream, generation, cx).await
                    }
                }
                Err(error) => Err(error),
            };
            if let Err(error) = followed {
                push_failure(&messages, copy::REVIEW_LOAD_FAILED, &error, cx);
            }
        })
        .detach();
    }

    async fn follow_checks(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        stream: &mut ReviewStream,
        generation: u64,
        cx: &mut AsyncApp,
    ) -> shared_errors::Result<()> {
        loop {
            if !Self::reload_snapshot_checks(this, runtime, &stream.key, generation, cx).await? {
                return Ok(());
            }
            if matches!(
                Self::await_sync_change(&mut stream.events, &stream.key).await,
                Ok(SnapshotWake::Closed)
            ) {
                return Ok(());
            }
        }
    }

    async fn reload_snapshot_checks(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        key: &PullRequestSnapshotKey,
        generation: u64,
        cx: &mut AsyncApp,
    ) -> shared_errors::Result<bool> {
        let checks = runtime.review_snapshot_checks(key.clone()).await?;
        let Some(view) = this.upgrade() else { return Ok(false) };
        Ok(view.update(cx, |view, cx| {
            let admitted = view.model.admits(generation);
            if admitted {
                view.apply_snapshot_checks(&checks, cx);
                view.load_commits(cx);
            }
            admitted
        }))
    }

    async fn follow_snapshot(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        stream: &mut ReviewStream,
        generation: u64,
        job: u64,
        cx: &mut AsyncApp,
    ) -> shared_errors::Result<Option<String>> {
        let mut settled = None;
        loop {
            let admitted =
                Self::reload_snapshot_files(this, runtime, &stream.key, generation, Some(job), cx)
                    .await?;
            if !admitted {
                return Ok(None);
            }
            match settled {
                Some(SnapshotWake::Synced) => {
                    return runtime.review_snapshot_head(stream.key.clone()).await;
                }
                Some(_) => return Ok(None),
                None => {}
            }
            let wake = Self::await_sync_change(&mut stream.events, &stream.key).await?;
            settled = Some(wake).filter(|wake| *wake != SnapshotWake::Changed);
        }
    }

    async fn follow_external_writes(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        stream: &mut ReviewStream,
        generation: u64,
        cx: &mut AsyncApp,
    ) {
        loop {
            let outcome = match Self::await_sync_change(&mut stream.events, &stream.key).await {
                Ok(SnapshotWake::Closed) => return,
                Ok(_) => {
                    Self::reload_snapshot_files(this, runtime, &stream.key, generation, None, cx)
                        .await
                }
                Err(error) => Err(error),
            };
            match outcome {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    let Some(view) = this.upgrade() else { return };
                    let admitted = view.update(cx, |view, cx| {
                        let admitted = view.model.admits(generation);
                        if admitted && files_failure_reportable(&error, view.model.file_count()) {
                            view.report(copy::REVIEW_FILES_FAILED.as_str(), &error, cx);
                        }
                        admitted
                    });
                    if !admitted {
                        return;
                    }
                }
            }
        }
    }

    async fn reload_snapshot_files(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        key: &PullRequestSnapshotKey,
        generation: u64,
        job: Option<u64>,
        cx: &mut AsyncApp,
    ) -> shared_errors::Result<bool> {
        let head = this.upgrade().and_then(|view| {
            view.read_with(cx, |view, _| view.model.head_oid().map(str::to_owned))
        });
        let Some(head) = head else { return Ok(false) };
        let files = runtime.review_snapshot_files(key.clone(), head).await?;
        let Some(view) = this.upgrade() else { return Ok(false) };
        let known: HashSet<String> =
            view.read_with(cx, |view, _| view.model.file_paths().into_iter().collect());
        let prepared = cx.background_spawn(async move { prepare_files(known, files) }).await;
        let admitted = view.update(cx, |view, cx| {
            let outcome =
                prepared.and_then(|prepared| view.model.append_files(generation, prepared))?;
            let admitted = outcome.is_some();
            if let Some((drawable, errors)) = outcome {
                view.show_readability(drawable, errors, cx);
                if let Some(job) = job {
                    view.report_files_progress(job, view.model.files_progress(), cx);
                }
                cx.notify();
            }
            Ok::<_, Error>(admitted)
        })?;
        if admitted {
            Self::reload_snapshot_checks(this, runtime, key, generation, cx).await
        } else {
            Ok(false)
        }
    }

    async fn await_sync_change(
        events: &mut broadcast::Receiver<SyncEvent>,
        key: &PullRequestSnapshotKey,
    ) -> shared_errors::Result<SnapshotWake> {
        loop {
            match events.recv().await {
                Ok(SyncEvent::Synced(synced)) if &synced == key => {
                    return Ok(SnapshotWake::Synced);
                }
                Ok(SyncEvent::SnapshotChanged(changed)) if &changed == key => {
                    return Ok(SnapshotWake::Changed);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    return Ok(SnapshotWake::Changed);
                }
                Ok(SyncEvent::Failed { key: failed, error }) if &failed == key => {
                    return Err(Error::clone(&error));
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => return Ok(SnapshotWake::Closed),
            }
        }
    }

    fn report_files_progress(
        &self,
        job: u64,
        progress: shared_errors::Result<(u32, Option<u32>)>,
        cx: &mut Context<Self>,
    ) {
        let reported = progress.and_then(|(loaded, total)| {
            self.jobs.update(cx, |jobs, cx| jobs.report(job, loaded, total, cx))
        });
        if let Err(error) = reported {
            self.report(copy::REVIEW_FILES_FAILED.as_str(), &error, cx);
        }
    }

    pub(super) fn repository_unlinked(&self) -> bool {
        self.linked.is_none()
            && matches!(self.stack, ReviewStackNav::Unlinked | ReviewStackNav::Found { .. })
    }

    pub(super) fn notice_once(
        &mut self,
        prefix: &'static str,
        line: String,
        cx: &mut Context<Self>,
    ) {
        if self.noticed.insert(prefix) {
            self.report_diagnostics(prefix, copy::REVIEW_DIAGNOSTICS, &[line], cx);
        }
    }

    fn settle_streamed_files(
        &mut self,
        outcome: shared_errors::Result<Option<String>>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(Some(head)) if self.model.head_oid().is_some_and(|shown| shown != head) => {
                if self.reloaded_head.as_ref() != Some(&head) {
                    self.reloaded_head = Some(head);
                    let line = copy::REVIEW_HEAD_MOVED_RELOADING.to_owned();
                    let summary = copy::REVIEW_DIAGNOSTICS;
                    self.report_diagnostics(REVIEW_DIAGNOSTICS_GROUP, summary, &[line], cx);
                    return self.refresh(cx);
                }
                let moved = Error::Validation { reason: copy::REVIEW_FILES_HEAD_MOVED.to_owned() };
                self.report(copy::REVIEW_FILES_FAILED.as_str(), &moved, cx);
            }
            Ok(_) => self.complete_streamed_files(cx),
            Err(error) if files_failure_reportable(&error, self.model.file_count()) => {
                self.report(copy::REVIEW_FILES_FAILED.as_str(), &error, cx);
            }
            Err(_) => {}
        }
        self.files_settled = true;
        self.load_dependencies(cx);
    }

    fn complete_streamed_files(&mut self, cx: &mut Context<Self>) {
        let loaded = self.model.file_count() as u64;
        if self.model.changed_file_total().is_some_and(|total| total > loaded) {
            self.model.mark_files_capped();
            self.complete_capped_files(cx);
        }
    }

    fn complete_capped_files(&mut self, cx: &mut Context<Self>) {
        let local = self
            .linked
            .as_ref()
            .map(|linked| linked.path.clone())
            .and_then(|path| self.model.take_local_inventory().map(|range| (path, range)));
        match local {
            Some((path, (base, head))) => self.load_local_files(path, base, head, cx),
            None if self.model.files_capped()
                && (self.linked.is_some() || self.repository_unlinked()) =>
            {
                self.notice_files_capped(cx)
            }
            None => {}
        }
    }

    fn notice_files_capped(&mut self, cx: &mut Context<Self>) {
        let loaded = self.model.file_count() as u64;
        let missing = match self.model.changed_file_total() {
            Some(total) if total <= loaded => return,
            total => total.map(|total| total - loaded),
        };
        let line = copy::review_files_capped(missing, GITHUB_REVIEW_FILES_PAGE_CEILING);
        self.notice_once(REVIEW_FILES_CAPPED_GROUP, line, cx);
    }

    fn load_local_files(
        &mut self,
        path: PathBuf,
        base: String,
        head: String,
        cx: &mut Context<Self>,
    ) {
        let generation = self.model.generation();
        let review = self.model.target().workspace_review();
        let preparing = self.runtime.review_comparison(review, base, head.clone());
        let runtime = self.runtime.clone();
        let loading = async move {
            let base = preparing.await?;
            let files = runtime.review_files(path, base.clone(), head).await?;
            Ok((base, files))
        };
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_FILES.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                let from = view.model.file_count();
                match outcome.and_then(|(base, files)| {
                    view.model.append_local_files(generation, base, files)
                }) {
                    Ok(true) => view.absorb_files(from, cx),
                    Ok(false) => {}
                    Err(error)
                        if view.model.admits(generation)
                            && view.model.pending_files_cursor().is_some() =>
                    {
                        tracing::warn!(%error, "{LOCAL_REVIEW_FILES_FALLBACK}");
                        view.stream_snapshot_files(generation, cx)
                    }
                    Err(error) => view.report(copy::REVIEW_FILES_FAILED.as_str(), &error, cx),
                }
            },
        );
    }

    pub(super) fn spawn_model_tracked<T: 'static>(
        &self,
        label: impl Into<Option<&'static str>>,
        generation: u64,
        work: impl std::future::Future<Output = shared_errors::Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, shared_errors::Result<T>, &mut Context<Self>) + 'static,
    ) {
        self.spawn_tracked(label, work, cx, move |view, outcome, cx| {
            if !view.model.admits(generation) {
                return;
            }
            apply(view, outcome, cx);
        });
    }

    fn load_linked_repository(&mut self, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        let loading = self.runtime.review_repository_path(self.model.target().workspace_review());
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_REPOSITORY.as_str(),
            generation,
            loading,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(Some(linked)) => {
                        let path = linked.path.clone();
                        if view.linked.as_ref().is_none_or(|current| current.path != path) {
                            view.reset_blame();
                        }
                        view.linked = Some(linked);
                        view.load_review_hotspots(path.clone(), cx);
                        view.load_review_stack(Some(path.clone()), cx);
                        view.load_agent_runs(path.clone(), cx);
                        view.load_ownership_gaps(path, cx);
                        view.load_dependencies(cx);
                        view.load_automatic_review(cx);
                    }
                    Ok(None) => {
                        view.reset_blame();
                        view.linked = None;
                        view.notes = None;
                        if !matches!(view.stack, ReviewStackNav::Found { .. }) {
                            view.stack = ReviewStackNav::Unlinked;
                        }
                        view.load_review_stack(None, cx);
                        view.agent_runs.clear();
                        view.ownership.reset();
                    }
                    Err(error) => {
                        view.reset_blame();
                        view.linked = None;
                        view.stack = ReviewStackNav::Failed;
                        view.agent_runs.clear();
                        view.ownership.reset();
                        view.report(copy::REVIEW_REPOSITORY_LOAD_FAILED.as_str(), &error, cx);
                    }
                }
                view.load_remaining_files(generation, cx);
                view.complete_capped_files(cx);
                view.load_local_diff(cx);
            },
        );
    }

    pub(super) fn load_automatic_review(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            return;
        };
        let key = self.model.target().key();
        let loading = self.runtime.automatic_review(path, self.model.target());
        self.spawn_tracked(
            copy::JOB_LOADING_NOTES.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if view.model.target().key() != key {
                    return;
                }
                match outcome {
                    Ok(notes) => view.notes = notes,
                    Err(error) => view.report(copy::NOTES_LOAD_FAILED.as_str(), &error, cx),
                }
                cx.notify();
            },
        );
    }

    pub(super) fn note_action(&mut self, action: NoteAction, cx: &mut Context<Self>) {
        match action {
            NoteAction::GoTo { path, side, line } => {
                self.open_in_files(&path, Some((side, line)), cx)
            }
            NoteAction::ReviewAgain => {
                let reviews =
                    cx.try_global::<SharedReviewFeed>().map(|shared| Arc::clone(&shared.reviews));
                let (Some(linked), Some(notes), Some(reviews)) =
                    (&self.linked, &self.notes, reviews)
                else {
                    return;
                };
                let reopening = self.runtime.review_note_again(
                    linked.path.clone(),
                    notes.pull_request.clone(),
                    reviews,
                );
                self.spawn_tracked(
                    copy::JOB_REOPENING_REVIEW.as_str(),
                    reopening,
                    cx,
                    |view, outcome, cx| match outcome {
                        Ok(()) => announce_review_change(cx),
                        Err(error) => view.report(copy::REVIEW_AGAIN_FAILED.as_str(), &error, cx),
                    },
                );
            }
            NoteAction::NotUseful(finding) => {
                let (Some(linked), Some(notes)) = (&self.linked, &self.notes) else {
                    return;
                };
                let hiding = self.runtime.mark_review_note_not_useful(
                    linked.path.clone(),
                    notes.pull_request.clone(),
                    finding,
                );
                self.spawn_tracked(
                    copy::JOB_HIDING_NOTE.as_str(),
                    hiding,
                    cx,
                    |view, outcome, cx| match outcome {
                        Ok(()) => announce_review_change(cx),
                        Err(error) => view.report(copy::NOTE_HIDE_FAILED.as_str(), &error, cx),
                    },
                );
            }
        }
    }

    fn load_review_stack(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        let local = path.map(|path| self.runtime.read_stack_listing(path));
        let remote = self.runtime.review_stacks(self.model.target().workspace_review());
        let loading = async move {
            let local = match local {
                Some(listing) => Some(listing.await?),
                None => None,
            };
            Ok((local, remote.await))
        };
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_STACK.as_str(),
            generation,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok((local, remote)) => {
                    let remote = match remote {
                        Ok(stacks) => stacks,
                        Err(error) => {
                            view.report(copy::REVIEW_STACK_LOAD_FAILED.as_str(), &error, cx);
                            Vec::new()
                        }
                    };
                    view.stack = ReviewStackNav::from_sources(
                        local.as_ref().map(|listing| listing.stacks.as_slice()),
                        &remote,
                        view.model.target(),
                        &view.stack,
                    );
                    view.load_join_gate(cx);
                }
                Err(error) => {
                    view.stack = ReviewStackNav::Failed;
                    view.report(copy::REVIEW_STACK_LOAD_FAILED.as_str(), &error, cx);
                }
            },
        );
    }

    fn load_agent_runs(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(head) = self.current_head() else {
            return;
        };
        let generation = self.model.generation();
        let loading = self.runtime.pull_request_runs(
            path,
            PullRequestRef::Head(head),
            self.agent_runs.stamp(),
        );
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_RUNS.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if !view.model.admits(generation) {
                    return;
                }
                match outcome {
                    Ok(None) => {}
                    Ok(Some(found)) => {
                        if let Some(count) = view.agent_runs.settle(found) {
                            view.messages.update(cx, |messages, cx| {
                                let text = copy::review_runs_unreadable(count);
                                messages.push_severity(
                                    MessageSeverity::Warning,
                                    text,
                                    None,
                                    None,
                                    cx,
                                )
                            });
                        }
                    }
                    Err(error) => {
                        view.agent_runs.clear();
                        view.report(copy::REVIEW_RUNS_LOAD_FAILED.as_str(), &error, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    pub(super) fn load_join_gate(&self, cx: &mut Context<Self>) {
        let (Some(linked), Some(stack)) = (&self.linked, self.stack.awaited_gate()) else {
            return;
        };
        let generation = self.model.generation();
        let wanted = Some(stack.as_str().to_owned());
        let loading = self.runtime.read_stacks(linked.path.clone(), wanted);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_STACK.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if !view.model.admits(generation) {
                    return;
                }
                match outcome {
                    Ok(read) => view.stack.apply_gate(&stack, &read, view.model.target()),
                    Err(error) => view.report(copy::REVIEW_STACK_LOAD_FAILED.as_str(), &error, cx),
                }
            },
        );
    }

    fn load_ownership_gaps(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let generation = self.ownership.begin();
        let (subscription, loading) =
            self.runtime.ownership_gaps(path.clone(), ownership_window_start());
        self.ownership_subscription = Some(subscription);
        self.spawn_tracked(
            copy::JOB_LOADING_OWNERSHIP.as_str(),
            loading,
            cx,
            move |view, outcome, cx| match view.ownership.apply(generation, outcome) {
                OwnershipEffect::Stale | OwnershipEffect::Settled | OwnershipEffect::Building => {}
                OwnershipEffect::Unavailable(reason) => view.messages.update(cx, |messages, cx| {
                    messages.report_ownership_unavailable(&path, reason, cx);
                }),
            },
        );
    }
}
