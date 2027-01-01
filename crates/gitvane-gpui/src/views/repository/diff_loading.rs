use super::*;
use texts::Caption;

use crate::messages::dismiss_group;

pub(super) struct DiffReading {
    pub(super) checkout: PathBuf,
    pub(super) files: RuntimeFuture<Vec<DiffFile>>,
}

impl DiffReading {
    pub(super) fn new(
        checkout: PathBuf,
        read: impl FnOnce(PathBuf) -> RuntimeFuture<Vec<DiffFile>>,
    ) -> Self {
        Self { files: read(checkout.clone()), checkout }
    }
}

impl RepositoryView {
    pub(super) fn load_detail(&mut self, sha: &str, cx: &mut Context<Self>) {
        let Some((node, _)) = self.graph.detail(sha) else {
            self.detail_mut().mark_commit_missing(sha);
            self.settle_commit_diff(DiffModel::fail);
            return;
        };
        let parents = node.parents.clone();
        let header = CommitHeader {
            change_id: self.graph.mark(sha).map(|mark| mark.change_id.clone()),
            picture: self.graph.picture_of(&node.author.email),
            ..CommitHeader::new(node)
        };
        let generation = self.detail_mut().begin(header);
        self.detail_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let loading = self.runtime.commit_files(self.path.clone(), sha.to_owned(), parents.clone());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let sha = sha.to_owned();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_DETAIL, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_detail(generation, outcome, cx));
            }
            let mut stats = None;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, _| {
                    stats = view
                        .detail
                        .is_ready_for(generation)
                        .then(|| view.runtime.commit_stats(view.path.clone(), sha, parents));
                });
            }
            if let Some(loading) = stats {
                let outcome =
                    track_read(&jobs, &messages, copy::JOB_LOADING_STATS, loading, cx).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.apply_stats(generation, outcome, cx));
                }
            }
        })
        .detach();
    }

    pub(super) fn apply_stats(
        &mut self,
        generation: u64,
        outcome: Result<Vec<shared_types::DiffFileStats>>,
        cx: &mut Context<Self>,
    ) {
        if let DetailEffect::Failed(detail) = self.detail_mut().apply_stats(generation, outcome) {
            push_note(&self.messages, copy::DETAIL_STATS_FAILED, Some(detail), cx);
        }
        cx.notify();
    }

    pub(super) fn detail_mut(&mut self) -> &mut DetailModel {
        Rc::make_mut(&mut self.detail)
    }

    pub(super) fn detail_intent(&mut self, intent: DetailIntent, cx: &mut Context<Self>) {
        match intent {
            DetailIntent::Navigate(sha) => match self.graph.detail(&sha) {
                Some((node, _)) => {
                    let parents = node.parents.clone();
                    self.choose_commit(&sha, parents, SelectionGesture::Replace, cx);
                }
                None => {
                    self.detail_mut().inspection.mark_outside_window();
                    cx.notify();
                }
            },
            DetailIntent::Explain(sha) => self.explain_commit(&sha, cx),
            DetailIntent::ExplainFile { sha, path } => {
                self.explain_file_history_entry(sha, path, cx);
            }
            DetailIntent::OpenAgentRun(run) => cx.emit(RepositoryEvent::OpenAgentRun(run)),
            DetailIntent::ToggleInspector => {
                self.inspector.toggle();
                cx.notify();
            }
            DetailIntent::ToggleTree => {
                self.detail_mut().toggle_tree();
                cx.notify();
            }
            DetailIntent::ToggleDirectory(path) => {
                self.detail_mut().toggle_directory(&path);
                cx.notify();
            }
        }
    }

    pub(super) fn apply_detail(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFileSummary>>,
        cx: &mut Context<Self>,
    ) {
        match self.detail_mut().apply(generation, outcome) {
            DetailEffect::Failed(detail) => {
                self.settle_commit_diff(DiffModel::fail);
                push_note(&self.messages, copy::DETAIL_LOAD_FAILED, Some(detail), cx)
            }
            DetailEffect::Unavailable(reason) => {
                self.settle_commit_diff(DiffModel::mark_unavailable);
                if let Unavailable::Repository(reason) = reason {
                    self.push_repository_unavailable(reason, cx);
                } else {
                    push_note(&self.messages, reason.line(), Some(reason.detail().to_owned()), cx)
                }
            }
            DetailEffect::Applied if !self.comparing() => {
                self.load_dependencies(DiffSlot::History, cx);
                self.show_first_commit_file(cx);
            }
            DetailEffect::Stale | DetailEffect::Applied => {}
        }
        cx.notify();
    }

    pub(super) fn push_repository_unavailable(
        &self,
        reason: RepositoryUnavailableReason,
        cx: &mut Context<Self>,
    ) {
        let group = self.notice_group(REPOSITORY_UNAVAILABLE_GROUP);
        let code = unavailable_line(reason);
        let key = MessageKey {
            group: group.clone(),
            kind: MessageKind::RepositoryUnavailable,
            code: Some(code.to_owned()),
        };
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group_except(&group, &[code.as_str()], cx);
            messages.push_keyed_in(
                key,
                MessageSeverity::Error,
                repository,
                copy::COMMON_REPOSITORY_UNAVAILABLE,
                Some(code.to_owned()),
                cx,
            )
        });
    }

    fn settle_commit_diff(&mut self, settle: fn(&mut DiffModel)) {
        if !self.comparing() {
            settle(&mut self.diff);
        }
    }

    fn show_first_commit_file(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.detail_mut().select(0) else {
            let generation = self.diff.generation();
            self.diff.apply(generation, Ok(Vec::<DiffFile>::new()));
            return;
        };
        let path = file.path.to_string();
        self.load_commit_file(path, cx);
    }

    pub(super) fn load_commit_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(sha) = self.graph_selected.clone() else {
            self.diff.fail();
            return;
        };
        let Some((node, _)) = self.graph.detail(&sha) else {
            self.diff.fail();
            return;
        };
        let parents = node.parents.clone();
        let short = short_oid(&sha);
        if self.diff.mode == DiffMode::File && self.revision_file().is_some() {
            self.load_file_view(path.clone(), sha.clone(), cx);
        }
        let reading =
            self.scoped_diff(self.path.clone(), commit_diff_target(&sha, &parents), Some(path));
        self.load_diff_with(&short, reading, DiffSlot::History, cx);
    }

    pub(super) fn revision_file(&self) -> Option<(String, String)> {
        let revision = self.graph_selected.clone().filter(|_| self.shown_stash.is_none())?;
        Some((self.detail.selected_path()?.to_owned(), revision))
    }

    pub(super) fn load_file_view(
        &mut self,
        path: String,
        revision: String,
        cx: &mut Context<Self>,
    ) {
        let generation = self.file_gate.begin();
        self.file_content = FileState::default();
        let loading = self.runtime.file_at_revision(self.path.clone(), path, revision);
        self.spawn_tracked(copy::JOB_LOADING_FILE_VIEW, loading, cx, move |view, outcome, cx| {
            if view.file_gate.admits(generation)
                && let Some(error) = view.file_content.settle(outcome)
            {
                push_note(&view.messages, copy::FILE_VIEW_FAILED, Some(error.to_string()), cx);
            }
            cx.notify();
        });
    }

    pub(super) fn set_diff_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.detail_mut().inspection.close();
        self.diff.mode = mode;
        self.sync_blame(cx);
        match (mode, self.revision_file()) {
            (DiffMode::File, Some((path, revision))) => self.load_file_view(path, revision, cx),
            _ => {
                self.file_gate.begin();
                self.file_content = FileState::default();
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        let width = flow_width_px(&self.diff_scroll);
        let before = self.shown_diff().row_heights(width);
        self.shown_diff_mut().toggle_wrap();
        let after = self.shown_diff().row_heights(width);
        keep_top(&self.diff_scroll, &before, &after);
        cx.notify();
    }

    pub(super) fn toggle_whitespace(&mut self, cx: &mut Context<Self>) {
        self.diff.toggle_ignore_whitespace();
        self.reload_open_diff(cx);
        cx.notify();
    }

    pub(super) fn select_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.release_source(cx) {
            return;
        }
        let Some(file) = self.detail_mut().select(index) else {
            return;
        };
        let path = file.path.clone();
        self.detail_mut().inspection.close();
        self.dismiss_blame_card();
        self.dismiss_issue_card();
        self.sync_blame(cx);
        self.open_diff(cx);
        if self.comparing() {
            match self.range_files().and_then(|range| range.position(&path)) {
                Some(index) => self.select_compare_file(index, cx),
                None => self.scroll_to_file(&path, cx),
            }
        } else if self.diff.scope() == DiffScope::Scrolling
            && matches!(self.shown_diff_mut().reveal_file(&path), FileLocation::Row(_))
        {
            self.scroll_to_file(&path, cx);
        } else {
            self.pending_file = Some(path.clone());
            self.load_commit_file(path.to_string(), cx);
        }
        self.select_dependency_file();
        cx.notify();
    }

    pub(super) fn load_diff(&mut self, sha: &str, parents: Vec<String>) {
        let short = short_oid(sha);
        self.dependencies_mut(DiffSlot::History).set_commit(sha, &parents);
        self.dismiss_dependency_card();
        self.shown_compare = None;
        self.compare_files.cancel();
        self.diff.begin(&short);
    }

    pub(super) fn load_diff_with(
        &mut self,
        subject: &str,
        reading: DiffReading,
        slot: DiffSlot,
        cx: &mut Context<Self>,
    ) {
        let generation = self.slot_diff_mut(slot).begin(subject);
        self.slot_diff_mut(slot).bind_checkout(reading.checkout);
        self.diff_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.spawn_single_flight(
            LoadKind::Diff { review: slot == DiffSlot::Review },
            copy::JOB_LOADING_DIFF,
            reading.files,
            cx,
            move |view, outcome, cx| view.apply_diff(generation, outcome, slot, cx),
        );
    }

    pub(super) fn apply_diff(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFile>>,
        slot: DiffSlot,
        cx: &mut Context<Self>,
    ) {
        let missing = match &outcome {
            Err(Error::ContentNotCloned) => self.shown_contents(slot),
            _ => None,
        };
        match self.slot_diff_mut(slot).apply(generation, outcome) {
            DiffEffect::Applied => self.after_diff_applied(slot, cx),
            DiffEffect::Failed(detail) => match missing {
                Some(contents) => self.report_missing_files(copy::DIFF_LOAD_FAILED, contents, cx),
                None => push_note(&self.messages, copy::DIFF_LOAD_FAILED, Some(detail), cx),
            },
            DiffEffect::Stale | DiffEffect::Unchanged | DiffEffect::TooLarge => {}
        }
        cx.notify();
    }

    fn shown_contents(&self, slot: DiffSlot) -> Option<MissingContents> {
        if slot == DiffSlot::Review {
            return None;
        }
        if let Some(preview) = &self.shown_stash {
            return Some(MissingContents::Diff { target: preview.target() });
        }
        if self.comparing() {
            let target = self.compare_files.target().cloned()?;
            return Some(MissingContents::Diff { target });
        }
        let revision = self.graph_selected.clone()?;
        Some(MissingContents::Commit { revision })
    }

    fn after_diff_applied(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        if slot == DiffSlot::History {
            self.load_code_notes(cx);
            self.show_untracked_when_tracked_empty(cx);
            if let Some(path) = self.pending_file.take() {
                self.scroll_to_file(&path, cx);
            }
        } else {
            self.local_review.select_file(self.review_diff.focused());
        }
        if !self.detail_sources_dependencies(slot) {
            self.load_dependencies(slot, cx);
        }
        if let Some(checkout) = self.media_path(slot) {
            let generation = self.slot_diff(slot).generation();
            self.load_images(checkout.clone(), generation, slot, cx);
            self.load_uassets(checkout.clone(), generation, slot, cx);
            self.load_sounds(checkout, generation, slot, cx);
        }
        self.load_sources(slot, cx);
        if slot != DiffSlot::History {
            self.refresh_review_coupling(cx);
        }
    }

    pub(super) fn context_intent(
        &mut self,
        file: usize,
        gap: usize,
        intent: ContextIntent,
        cx: &mut Context<Self>,
    ) {
        let refused = match intent {
            ContextIntent::Less => self.shown_diff_mut().less_context(file, gap),
            ContextIntent::Fold
            | ContextIntent::FoldAll
            | ContextIntent::WholeLine { .. }
            | ContextIntent::ShowTable(_)
            | ContextIntent::TableRows => {
                self.shown_diff_mut().fold(file, gap, intent);
                Ok(())
            }
            ContextIntent::Expand(direction) => self
                .shown_diff_mut()
                .begin_context(file, gap, direction)
                .map(|load| self.load_context(load, cx)),
        };
        self.load_table(file, intent, self.shown_slot(), cx);
        if let Err(error) = refused {
            push_note(&self.messages, copy::DIFF_CONTEXT_FAILED, Some(error.to_string()), cx);
        }
        cx.notify();
    }

    pub(super) fn less_all_context(&mut self, cx: &mut Context<Self>) {
        self.shown_diff_mut().less_all_context();
        cx.notify();
    }

    fn load_context(&mut self, load: ContextLoad, cx: &mut Context<Self>) {
        let Some(checkout) = self.media_path(self.shown_slot()) else {
            let error = Error::Validation { reason: copy::DIFF_CONTEXT_FAILED.to_owned() };
            self.apply_context(&load, Err(error), cx);
            return;
        };
        let loading = self.runtime.diff_context(checkout, load.request.clone());
        self.spawn_tracked(copy::JOB_LOADING_CONTEXT, loading, cx, move |view, outcome, cx| {
            view.apply_context(&load, outcome, cx)
        });
    }

    fn apply_context(
        &mut self,
        load: &ContextLoad,
        outcome: Result<Vec<DiffLine>>,
        cx: &mut Context<Self>,
    ) {
        if let DiffEffect::Failed(detail) = self.shown_diff_mut().apply_context(load, outcome) {
            push_note(&self.messages, copy::DIFF_CONTEXT_FAILED, Some(detail), cx);
        }
        cx.notify();
    }

    fn load_sources(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        let Some(checkout) = self.media_path(slot) else {
            return;
        };
        let requests = self.slot_diff_mut(slot).source_requests();
        if requests.is_empty() {
            return;
        }
        let loading = self.runtime.diff_sources(checkout, requests);
        self.spawn_single_flight(
            LoadKind::Highlight { review: slot == DiffSlot::Review },
            copy::JOB_LOADING_HIGHLIGHTING,
            loading,
            cx,
            move |view, outcome, cx| {
                if let DiffEffect::Failed(detail) = view.slot_diff_mut(slot).apply_sources(outcome)
                {
                    push_note(&view.messages, copy::HIGHLIGHT_SOURCE_FAILED, Some(detail), cx);
                }
            },
        );
    }

    pub(super) fn show_loaded_file(&mut self, path: &str, cx: &mut Context<Self>) {
        self.scroll_to_file(path, cx);
        self.load_sources(self.shown_slot(), cx);
    }

    fn scroll_to_file(&mut self, path: &str, cx: &mut Context<Self>) {
        match self.shown_diff_mut().reveal_file(path) {
            FileLocation::Row(row) => {
                let heights = self.shown_diff().row_heights(flow_width_px(&self.diff_scroll));
                jump_to_row(&self.diff_scroll, &heights, row)
            }
            FileLocation::Pending => {}
            FileLocation::Missing => {
                let name = engine_git::shown_path(path);
                push_note(&self.messages, copy::DETAIL_FILE_NOT_IN_DIFF, Some(name), cx)
            }
        }
    }

    pub(super) fn load_working(
        &mut self,
        target: WorkingTarget,
        named: Option<BTreeSet<PathBuf>>,
        cx: &mut Context<Self>,
    ) {
        if self.coalesced(LoadKind::Working) {
            if target == WorkingTarget::Current {
                self.working.forget_listed();
            }
            return;
        }
        let listed = match target {
            WorkingTarget::Current => self.working.take_listed(),
            WorkingTarget::Inspected => None,
        };
        let (generation, path, lane) = match target {
            WorkingTarget::Current => {
                (self.working.begin(), self.path.clone(), JobLane::Interactive)
            }
            WorkingTarget::Inspected => {
                (self.inspected_working.begin(), self.shown_path(), JobLane::Background)
            }
        };
        let mut request = std::mem::replace(&mut self.status_request, StatusRequest::Passive);
        if matches!(request, StatusRequest::Passive)
            && let Some(paths) = named
            && let Some(previous) = listed
        {
            request = StatusRequest::Named { previous, paths, merged: Default::default() };
        }
        let named = match &request {
            StatusRequest::Named { paths, merged, .. } => Some((paths.clone(), merged.clone())),
            StatusRequest::Passive | StatusRequest::Explicit => None,
        };
        let loading = self.runtime.status(path, lane, request);
        self.spawn_single_flight(
            LoadKind::Working,
            copy::JOB_LOADING_WORKING,
            loading,
            cx,
            move |view, outcome, cx| view.apply_working(generation, target, named, outcome, cx),
        );
    }

    pub(super) fn load_working_stats(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        named: Option<&BTreeSet<PathBuf>>,
        cx: &mut Context<Self>,
    ) {
        if self.coalesced(LoadKind::Stats) {
            return;
        }
        let path = match target {
            WorkingTarget::Current => self.path.clone(),
            WorkingTarget::Inspected => self.shown_path(),
        };
        let lore = self.kind().is_lore();
        let model = self.working_model_mut(target);
        let only = model.counts_for(named);
        let listed = if lore { model.unstaged_files() } else { Vec::new() };
        let single = match only {
            Some(only) if only.is_empty() => return,
            Some(only) => Some((DiffTarget::WorkdirToIndex, only)),
            None => (lore && listed.is_empty()).then_some((DiffTarget::IndexToHead, Vec::new())),
        };
        if let Some((diff, only)) = single {
            let loading = self.runtime.diff_stats(path.clone(), diff.clone(), only.clone());
            self.spawn_single_flight(
                LoadKind::Stats,
                copy::JOB_LOADING_STATS,
                loading,
                cx,
                move |view, outcome, cx| {
                    let only = Some(only.as_slice()).filter(|only| !only.is_empty());
                    let outcomes = [(diff, outcome)];
                    view.apply_working_stats(generation, target, &path, only, outcomes, cx);
                    cx.notify();
                },
            );
            return;
        }
        let staged = self.runtime.diff_stats(path.clone(), DiffTarget::IndexToHead, Vec::new());
        let unstaged = self.runtime.diff_stats(path.clone(), DiffTarget::WorkdirToIndex, listed);
        let loading = both_started(staged, unstaged);
        self.spawn_single_flight(
            LoadKind::Stats,
            copy::JOB_LOADING_STATS,
            loading,
            cx,
            move |view, outcome, cx| {
                let outcomes = match outcome {
                    Ok((Err(error), Err(_))) | Err(error) => [Err(error.clone()), Err(error)],
                    Ok((staged, unstaged)) => [staged, unstaged],
                };
                let [staged, unstaged] = outcomes;
                let outcomes =
                    [(DiffTarget::IndexToHead, staged), (DiffTarget::WorkdirToIndex, unstaged)];
                view.apply_working_stats(generation, target, &path, None, outcomes, cx);
                cx.notify();
            },
        );
    }

    fn apply_working_stats<const COUNT: usize>(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        path: &Path,
        only: Option<&[String]>,
        outcomes: [(DiffTarget, Result<Vec<shared_types::DiffFileStats>>); COUNT],
        cx: &mut Context<Self>,
    ) {
        let group = format!("{}{WORKING_STATS_GROUP_SUFFIX}", path.display());
        let mut applied = 0;
        for (diff, outcome) in outcomes {
            match self.working_model_mut(target).apply_stats(generation, &diff, only, outcome) {
                WorkingEffect::Applied => applied += 1,
                WorkingEffect::Failed(error) => {
                    let key = MessageKey {
                        group: group.clone(),
                        kind: MessageKind::WorkingStatsFailed,
                        code: None,
                    };
                    let repository = Some(self.repository_label.clone());
                    self.messages.update(cx, |messages, cx| {
                        messages.push_keyed_in(
                            key,
                            MessageSeverity::Error,
                            repository,
                            copy::DETAIL_STATS_FAILED,
                            Some(error.to_string()),
                            cx,
                        )
                    });
                }
                _ => {}
            }
        }
        if applied == COUNT {
            dismiss_group(&self.messages, &group, cx);
        }
    }

    pub(super) fn show_last_status(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.last_status(self.path.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            let Some(view) = this.upgrade() else { return };
            view.update(cx, |view, cx| match outcome {
                Ok(Some(last)) => {
                    if view.working.show_stored(&last.status, last.read_at_millis) {
                        cx.notify();
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    let detail = Some(error.to_string());
                    push_note(&view.messages, copy::STORED_COPY_READ_FAILED, detail, cx);
                }
            });
        })
        .detach();
    }

    fn keep_status(&mut self, status: RepositoryStatus, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        WriteQueue::spawn(
            &self.status_save,
            status,
            copy::STORED_COPY_WRITE_FAILED,
            self.messages.clone(),
            move |status| runtime.remember_status(path.clone(), status),
            cx,
        );
    }

    fn apply_working(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        named: Option<(BTreeSet<PathBuf>, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
        outcome: Result<RepositoryStatus>,
        cx: &mut Context<Self>,
    ) {
        let named = named.and_then(|(paths, merged)| {
            merged.load(std::sync::atomic::Ordering::Acquire).then_some(paths)
        });
        let path = match target {
            WorkingTarget::Current => self.path.clone(),
            WorkingTarget::Inspected => self.shown_path(),
        };
        let path_text = path.display().to_string();
        let previous_head = (target == WorkingTarget::Current)
            .then(|| self.working.head_sha().map(str::to_owned))
            .flatten();
        let summary_for_preview = (target == WorkingTarget::Current)
            .then(|| outcome.as_ref().ok().map(open_summary_from_status))
            .flatten();
        let status_to_keep = (target == WorkingTarget::Current
            && workers::remote_endpoint(&path).is_none())
        .then(|| outcome.as_ref().ok().cloned())
        .flatten();
        if target == WorkingTarget::Current {
            self.follow_workspace(outcome.as_ref().ok(), cx);
        }
        match self.working_model_mut(target).apply(generation, outcome) {
            WorkingEffect::Failed(error) => {
                let failure = WorktreeFailure::classify(&error);
                if let Some(reason) = failure.unavailable_reason() {
                    self.working_model_mut(target).mark_unavailable(reason);
                }
                let repository = self.repository_label.clone();
                self.messages.update(cx, |messages, cx| {
                    messages.report_worktree_status(repository, &path_text, &failure, cx)
                });
            }
            WorkingEffect::Applied => {
                if target == WorkingTarget::Inspected
                    && let Some(counts) = self.inspected_working.change_counts()
                {
                    self.worktree_counts.insert(path_text.clone(), WorktreeReadout::Counts(counts));
                    self.worktree_touched
                        .insert(path_text.clone(), self.inspected_working.touched_paths());
                }
                if target == WorkingTarget::Inspected {
                    self.select_first_inspected(cx);
                } else {
                    self.sync_operation_job(cx);
                }
                self.dismiss_worktree_messages(&[path_text], cx);
                self.load_working_stats(generation, target, named.as_ref(), cx);
                if target == WorkingTarget::Current {
                    self.expect_head_move(previous_head, cx);
                    self.forget_ended_conflicts(cx);
                    if named.is_some() {
                        self.read_when_quiet(cx);
                    } else {
                        self.refresh_coupling(cx);
                        self.load_ownership_gaps(cx);
                    }
                    if let Some(summary) = summary_for_preview {
                        self.save_open_summary(summary, cx);
                    }
                    if let Some(status) = status_to_keep {
                        self.keep_status(status, cx);
                    }
                }
                self.refresh_amend_notices(cx);
            }
            WorkingEffect::Unavailable => self.dismiss_worktree_messages(&[path_text], cx),
            WorkingEffect::Stale => return,
        }
        self.sync_graph_worktrees();
        cx.notify();
    }

    pub(super) fn refresh_working(&mut self, cx: &mut Context<Self>) {
        self.load_undo_steps(cx);
        self.load_working(self.working_target(), None, cx);
        self.refresh_shown_working_diff(cx);
    }

    pub(super) fn refresh_named(&mut self, paths: BTreeSet<PathBuf>, cx: &mut Context<Self>) {
        self.load_working(WorkingTarget::Current, Some(paths), cx);
        self.refresh_shown_working_diff(cx);
    }

    fn read_when_quiet(&mut self, cx: &mut Context<Self>) {
        self.quiet_reads =
            Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(theme::WORKING_QUIET_INTERVAL).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| {
                        view.load_undo_steps(cx);
                        view.refresh_coupling(cx);
                        view.load_ownership_gaps(cx);
                    });
                }
            }));
    }

    fn refresh_shown_working_diff(&mut self, cx: &mut Context<Self>) {
        if let Some(side) = self.working_side
            && !self.coalesced(LoadKind::Diff { review: false })
        {
            self.refresh_working_diff(side, cx);
        }
    }

    pub(super) fn refresh_working_diff(&mut self, side: WorkingGroup, cx: &mut Context<Self>) {
        if self.diff.reloads_in_place() {
            self.reload_working_diff(side, cx);
        } else {
            self.load_working_diff(side, cx);
        }
    }

    fn reload_working_diff(&mut self, side: WorkingGroup, cx: &mut Context<Self>) {
        let reading = self.scoped_working_diff(side);
        self.refresh_diff(copy::JOB_LOADING_WORKING_DIFF, reading, DiffSlot::History, cx);
    }

    fn refresh_diff(
        &mut self,
        label: impl Into<Caption>,
        reading: DiffReading,
        slot: DiffSlot,
        cx: &mut Context<Self>,
    ) {
        let label: Caption = label.into();
        let DiffReading { checkout, files } = reading;
        let generation = self.slot_diff(slot).generation();
        self.spawn_single_flight(
            LoadKind::Diff { review: slot == DiffSlot::Review },
            label,
            files,
            cx,
            move |view, outcome, cx| {
                let width = flow_width_px(&view.diff_scroll);
                let before = view.slot_diff(slot).row_heights(width);
                match view.slot_diff_mut(slot).refresh(generation, outcome) {
                    DiffEffect::Applied => {
                        view.slot_diff_mut(slot).bind_checkout(checkout);
                        if slot == view.shown_slot() {
                            let after = view.slot_diff(slot).row_heights(width);
                            keep_top(&view.diff_scroll, &before, &after);
                        }
                        view.after_diff_applied(slot, cx);
                    }
                    DiffEffect::Failed(detail) => {
                        push_note(&view.messages, copy::DIFF_LOAD_FAILED, Some(detail), cx)
                    }
                    DiffEffect::Unchanged | DiffEffect::TooLarge => {
                        view.slot_diff_mut(slot).bind_checkout(checkout)
                    }
                    DiffEffect::Stale => {}
                }
                cx.notify();
            },
        );
    }

    pub(super) fn reload_shown_diff(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        let range = self.range_files().zip(self.compare_file);
        let reading = if slot == DiffSlot::Review {
            let Some(record) = self.local_review.record().cloned() else { return };
            DiffReading::new(self.path.clone(), |path| self.runtime.local_review_diff(path, record))
        } else if let Some((target, file)) = range.and_then(|(range, at)| range.request(at)) {
            let ignore_whitespace = self.diff.ignore_whitespace();
            DiffReading::new(self.path.clone(), |path| {
                self.runtime.file_diff(path, target, file, ignore_whitespace)
            })
        } else if self.comparing() {
            let Some(compare) =
                self.shown_compare.as_ref().and_then(|shown| shown.workdir.as_ref())
            else {
                return;
            };
            self.workdir_compare_diff(compare)
        } else if let Some(preview) = &self.shown_stash {
            DiffReading::new(self.path.clone(), |path| {
                self.runtime.working_diff(path, preview.target())
            })
        } else if let Some(side) = self.working_side.filter(|_| self.diff.reloads_in_place()) {
            self.scoped_working_diff(side)
        } else {
            let Some((path, sha)) = self.revision_file() else { return };
            let Some((node, _)) = self.graph.detail(&sha) else { return };
            let target = commit_diff_target(&sha, &node.parents);
            self.scoped_diff(self.path.clone(), target, Some(path))
        };
        self.refresh_diff(copy::JOB_LOADING_DIFF, reading, slot, cx);
    }
}

impl DiffMediaHost for RepositoryView {
    type Slot = DiffSlot;

    fn media_diff(&self, slot: DiffSlot) -> &DiffModel {
        self.slot_diff(slot)
    }

    fn media_diff_mut(&mut self, slot: DiffSlot) -> &mut DiffModel {
        self.slot_diff_mut(slot)
    }

    fn media_path(&self, slot: DiffSlot) -> Option<PathBuf> {
        self.slot_diff(slot).checkout().map(Path::to_path_buf)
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
        self.reload_shown_diff(slot, cx);
    }
}
