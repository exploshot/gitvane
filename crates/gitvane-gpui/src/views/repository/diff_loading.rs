use super::*;

impl RepositoryView {
    pub(super) fn load_detail(&mut self, sha: &str, cx: &mut Context<Self>) {
        let Some((node, _)) = self.graph.detail(sha) else {
            self.detail_mut().mark_commit_missing(sha);
            self.settle_commit_diff(DiffModel::fail);
            return;
        };
        let parents = node.parents.clone();
        let header = CommitHeader {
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
                    self.detail_mut().inspection_mut().mark_outside_window();
                    cx.notify();
                }
            },
            DetailIntent::CopyHash(sha) => {
                cx.write_to_clipboard(ClipboardItem::new_string(sha.clone()));
                self.detail_mut().mark_copied(&sha);
                cx.notify();
            }
            DetailIntent::Explain(sha) => self.explain_commit(&sha, cx),
            DetailIntent::ExplainFile(sha) => {
                if let Some((path, _)) = self.revision_file() {
                    self.explain_file_history_entry(sha, path, cx);
                }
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
            messages.dismiss_group_except(&group, &[code], cx);
            messages.push_keyed_in(
                key,
                MessageSeverity::Error,
                repository,
                copy::REPOSITORY_UNAVAILABLE,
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
        if self.diff.mode() == DiffMode::File && self.revision_file().is_some() {
            self.load_file_view(path.clone(), sha.clone(), cx);
        }
        let loading =
            self.scoped_diff(self.path.clone(), commit_diff_target(&sha, &parents), Some(path));
        self.load_diff_with(&short, loading, DiffSlot::History, cx);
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
        self.detail_mut().inspection_mut().close();
        self.diff.set_mode(mode);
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
        let (title, path) = (file.title.clone(), file.path.to_string());
        self.detail_mut().inspection_mut().close();
        self.dismiss_blame_card();
        self.dismiss_issue_card();
        self.sync_blame(cx);
        self.open_diff(cx);
        if self.comparing() {
            match self.range_files().and_then(|range| range.position(&title)) {
                Some(index) => self.select_compare_file(index, cx),
                None => self.scroll_to_file(&title, cx),
            }
        } else if self.diff.scope() == DiffScope::Scrolling
            && matches!(self.shown_diff_mut().reveal_file(&title), FileLocation::Row(_))
        {
            self.scroll_to_file(&title, cx);
        } else {
            self.pending_file = Some(title);
            self.load_commit_file(path, cx);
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
        loading: RuntimeFuture<Vec<DiffFile>>,
        slot: DiffSlot,
        cx: &mut Context<Self>,
    ) {
        let generation = self.slot_diff_mut(slot).begin(subject);
        self.diff_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.spawn_single_flight(
            LoadKind::Diff { review: slot == DiffSlot::Review },
            copy::JOB_LOADING_DIFF,
            loading,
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
        match self.slot_diff_mut(slot).apply(generation, outcome) {
            DiffEffect::Applied => self.after_diff_applied(slot, cx),
            DiffEffect::Failed(detail) => {
                push_note(&self.messages, copy::DIFF_LOAD_FAILED, Some(detail), cx)
            }
            DiffEffect::Stale | DiffEffect::Unchanged | DiffEffect::TooLarge => {}
        }
        cx.notify();
    }

    fn after_diff_applied(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        if slot == DiffSlot::History {
            self.show_untracked_when_tracked_empty(cx);
            if let Some(title) = self.pending_file.take() {
                self.scroll_to_file(&title, cx);
            }
        } else {
            self.local_review.select_file(self.review_diff.focused());
        }
        if !self.detail_sources_dependencies(slot) {
            self.load_dependencies(slot, cx);
        }
        let generation = self.slot_diff(slot).generation();
        self.load_images(generation, slot, cx);
        self.load_uassets(generation, slot, cx);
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
            ContextIntent::Fold | ContextIntent::FoldAll => {
                self.shown_diff_mut().fold(file, gap, intent);
                Ok(())
            }
            ContextIntent::Expand(direction) => self
                .shown_diff_mut()
                .begin_context(file, gap, direction)
                .map(|load| self.load_context(load, cx)),
        };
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
        let loading = self.runtime.diff_context(self.shown_path(), load.request.clone());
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
        let requests = self.slot_diff_mut(slot).source_requests();
        if requests.is_empty() {
            return;
        }
        let loading = self.runtime.diff_sources(self.shown_path(), requests);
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

    fn load_images(&mut self, generation: u64, slot: DiffSlot, cx: &mut Context<Self>) {
        let renderer = cx.svg_renderer();
        let wanted = self.slot_diff(slot).wanted();
        let loads = self
            .slot_diff(slot)
            .pending_images()
            .into_iter()
            .map(|image| {
                let (path, renderer) = (self.path.clone(), renderer.clone());
                let loading =
                    self.runtime.image_blob(path, image.clone(), wanted.clone(), renderer);
                (image, loading)
            })
            .collect();
        load_diff_images(
            &self.jobs,
            &self.messages,
            generation,
            loads,
            move |view: &mut Self| view.slot_diff_mut(slot),
            cx,
        );
    }

    fn load_uassets(&mut self, generation: u64, slot: DiffSlot, cx: &mut Context<Self>) {
        let loads = self
            .slot_diff(slot)
            .pending_uassets()
            .into_iter()
            .map(|(key, source)| {
                let loading = self.runtime.uasset_summary(self.path.clone(), source);
                (key, loading)
            })
            .collect();
        load_diff_uassets(
            &self.jobs,
            &self.messages,
            generation,
            loads,
            move |view: &mut Self| view.slot_diff_mut(slot),
            cx,
        );
    }

    fn reload_lfs_image(
        &mut self,
        slot: DiffSlot,
        oid: &str,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let renderer = cx.svg_renderer();
        let wanted = self.slot_diff(slot).wanted();
        let matches: Vec<PictureId> = self
            .slot_diff(slot)
            .pending_images()
            .into_iter()
            .filter(|picture| picture.oid == oid)
            .collect();
        for picture in &matches {
            self.slot_diff_mut(slot).reset_image(picture);
        }
        let loads = matches
            .into_iter()
            .map(|picture| {
                let (path, renderer) = (self.path.clone(), renderer.clone());
                let loading =
                    self.runtime.image_blob(path, picture.clone(), wanted.clone(), renderer);
                (picture, loading)
            })
            .collect();
        load_diff_images(
            &self.jobs,
            &self.messages,
            generation,
            loads,
            move |view: &mut Self| view.slot_diff_mut(slot),
            cx,
        );
    }

    fn reload_lfs_uasset(
        &mut self,
        slot: DiffSlot,
        oid: &str,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .slot_diff(slot)
            .pending_uassets()
            .into_iter()
            .find(|(_, blob)| blob.oid.as_deref() == Some(oid));
        let Some((key, source)) = found else {
            return;
        };
        self.slot_diff_mut(slot).reset_uasset(&key);
        let loading = self.runtime.uasset_summary(self.path.clone(), source);
        load_diff_uassets(
            &self.jobs,
            &self.messages,
            generation,
            vec![(key, loading)],
            move |view: &mut Self| view.slot_diff_mut(slot),
            cx,
        );
    }

    fn apply_lfs_download(
        &mut self,
        slot: DiffSlot,
        oid: &str,
        preview: LfsPreviewUse,
        size: u64,
        cx: &mut Context<Self>,
    ) {
        let generation = self.slot_diff(slot).generation();
        match preview {
            LfsPreviewUse::Image => self.reload_lfs_image(slot, oid, generation, cx),
            LfsPreviewUse::Uasset => self.reload_lfs_uasset(slot, oid, generation, cx),
            LfsPreviewUse::Text => {
                if self.slot_diff_mut(slot).mark_lfs_found(oid, size) {
                    self.reload_lfs_text(slot, cx);
                }
            }
        }
    }

    pub(super) fn start_lfs_download(
        &mut self,
        slot: DiffSlot,
        target: LfsDownloadTarget,
        cx: &mut Context<Self>,
    ) {
        let request = LfsDownloadRequest {
            blob_oid: target.oid.clone(),
            remote_name: None,
            preview: target.preview,
            allow_server: None,
            allow_storage: None,
        };
        self.start_lfs_download_request(slot, target, request, cx);
    }

    fn start_lfs_download_request(
        &mut self,
        slot: DiffSlot,
        target: LfsDownloadTarget,
        request: LfsDownloadRequest,
        cx: &mut Context<Self>,
    ) {
        if self.slot_diff(slot).is_downloading_lfs(&target.oid) {
            return;
        }
        self.slot_diff_mut(slot).set_downloading_lfs(target.oid.clone(), true);
        cx.notify();
        let cancelled = Arc::new(AtomicBool::new(false));
        let canceller: JobCanceller = {
            let cancelled = Arc::clone(&cancelled);
            Rc::new(move |_id: u64, _cx: &mut App| {
                cancelled.store(true, std::sync::atomic::Ordering::SeqCst)
            })
        };
        let bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let loading = self.runtime.download_lfs_object(
            self.path.clone(),
            request.clone(),
            cancelled,
            Arc::clone(&bytes),
        );
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let oid = target.oid.clone();
        let preview = target.preview;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track_lfs_download(&jobs, &messages, canceller, loading, (bytes, target.bytes), cx)
                    .await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                if !view.slot_diff(slot).is_downloading_lfs(&oid) {
                    return;
                }
                view.slot_diff_mut(slot).set_downloading_lfs(oid.clone(), false);
                match outcome {
                    Ok(result) => view.apply_lfs_download(slot, &oid, preview, result.size, cx),
                    Err(error) if crate::jobs::is_cancelled(&error) => {}
                    Err(error) => {
                        let weak = cx.weak_entity();
                        let retry_target = target.clone();
                        let retry_path = view.path.clone();
                        let on_decide =
                            Rc::new(move |request: Option<LfsDownloadRequest>, cx: &mut App| {
                                if let Some(entity) = weak.upgrade() {
                                    entity.update(cx, |view, cx| {
                                        view.lfs_consent = None;
                                        if let Some(request) = request
                                            && view.path == retry_path
                                        {
                                            view.start_lfs_download_request(
                                                slot,
                                                retry_target.clone(),
                                                request,
                                                cx,
                                            );
                                        }
                                        cx.notify();
                                    });
                                }
                            });
                        let Some(detail) = crate::organisms::LfsConsent::show_or_explain(
                            &mut view.lfs_consent,
                            &error,
                            &request,
                            on_decide,
                            cx,
                        ) else {
                            cx.notify();
                            return;
                        };
                        let key = MessageKey::bare(
                            format!("lfs-download:{oid}"),
                            MessageKind::LfsDownloadFailed,
                        );
                        view.messages.update(cx, |messages, cx| {
                            messages.push_keyed(key, copy::LFS_DOWNLOAD_FAILED, Some(detail), cx)
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn show_loaded_file(&mut self, title: &str, cx: &mut Context<Self>) {
        self.scroll_to_file(title, cx);
        self.load_sources(self.shown_slot(), cx);
    }

    fn scroll_to_file(&mut self, title: &str, cx: &mut Context<Self>) {
        match self.shown_diff_mut().reveal_file(title) {
            FileLocation::Row(row) => {
                let heights = self.shown_diff().row_heights(flow_width_px(&self.diff_scroll));
                jump_to_row(&self.diff_scroll, &heights, row)
            }
            FileLocation::Pending => {}
            FileLocation::Missing => {
                push_note(&self.messages, copy::DETAIL_FILE_NOT_IN_DIFF, Some(title.to_owned()), cx)
            }
        }
    }

    pub(super) fn load_working(&mut self, target: WorkingTarget, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::Working) {
            return;
        }
        let (generation, path, lane) = match target {
            WorkingTarget::Current => {
                (self.working.begin(), self.path.clone(), JobLane::Interactive)
            }
            WorkingTarget::Inspected => {
                (self.inspected_working.begin(), self.shown_path(), JobLane::Background)
            }
        };
        let request = std::mem::replace(&mut self.status_request, StatusRequest::Passive);
        let loading = self.runtime.status(path, lane, request);
        self.spawn_single_flight(
            LoadKind::Working,
            copy::JOB_LOADING_WORKING,
            loading,
            cx,
            move |view, outcome, cx| view.apply_working(generation, target, outcome, cx),
        );
    }

    pub(super) fn load_working_stats(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        cx: &mut Context<Self>,
    ) {
        if self.coalesced(LoadKind::Stats) {
            return;
        }
        let path = match target {
            WorkingTarget::Current => self.path.clone(),
            WorkingTarget::Inspected => self.shown_path(),
        };
        let staged = self.runtime.diff_stats(path.clone(), DiffTarget::IndexToHead, Vec::new());
        let unstaged =
            self.runtime.diff_stats(path.clone(), DiffTarget::WorkdirToIndex, Vec::new());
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
                view.apply_working_stats(generation, target, &path, outcomes, cx);
                cx.notify();
            },
        );
    }

    fn apply_working_stats(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        path: &Path,
        outcomes: [Result<Vec<shared_types::DiffFileStats>>; 2],
        cx: &mut Context<Self>,
    ) {
        let group = format!("{}{WORKING_STATS_GROUP_SUFFIX}", path.display());
        let total = outcomes.len();
        let mut applied = 0;
        let diffs = [DiffTarget::IndexToHead, DiffTarget::WorkdirToIndex];
        for (diff, outcome) in diffs.into_iter().zip(outcomes) {
            match self.working_model_mut(target).apply_stats(generation, &diff, outcome) {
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
        if applied == total {
            self.messages.update(cx, |messages, cx| messages.dismiss_group(&group, cx));
        }
    }

    fn apply_working(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        outcome: Result<RepositoryStatus>,
        cx: &mut Context<Self>,
    ) {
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
                }
                self.dismiss_worktree_messages(&[path_text], cx);
                self.load_working_stats(generation, target, cx);
                if target == WorkingTarget::Current {
                    self.expect_head_move(previous_head, cx);
                    self.refresh_coupling(cx);
                    self.load_ownership_gaps(cx);
                    if let Some(summary) = summary_for_preview {
                        self.save_open_summary(summary, cx);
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
        self.load_working(self.working_target(), cx);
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
        let loading = self.scoped_working_diff(side);
        self.refresh_diff(copy::JOB_LOADING_WORKING_DIFF, loading, DiffSlot::History, cx);
    }

    fn refresh_diff(
        &mut self,
        label: &'static str,
        loading: RuntimeFuture<Vec<DiffFile>>,
        slot: DiffSlot,
        cx: &mut Context<Self>,
    ) {
        let generation = self.slot_diff(slot).generation();
        self.spawn_single_flight(
            LoadKind::Diff { review: slot == DiffSlot::Review },
            label,
            loading,
            cx,
            move |view, outcome, cx| {
                let width = flow_width_px(&view.diff_scroll);
                let before = view.slot_diff(slot).row_heights(width);
                match view.slot_diff_mut(slot).refresh(generation, outcome) {
                    DiffEffect::Applied => {
                        if slot == view.shown_slot() {
                            let after = view.slot_diff(slot).row_heights(width);
                            keep_top(&view.diff_scroll, &before, &after);
                        }
                        view.after_diff_applied(slot, cx);
                    }
                    DiffEffect::Failed(detail) => {
                        push_note(&view.messages, copy::DIFF_LOAD_FAILED, Some(detail), cx)
                    }
                    DiffEffect::Stale | DiffEffect::Unchanged | DiffEffect::TooLarge => {}
                }
                cx.notify();
            },
        );
    }

    fn reload_lfs_text(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        let range = self.range_files().zip(self.compare_file);
        let loading = if slot == DiffSlot::Review {
            let Some(record) = self.local_review.record().cloned() else { return };
            self.runtime.local_review_diff(self.path.clone(), record)
        } else if let Some((target, file)) = range.and_then(|(range, at)| range.request(at)) {
            let ignore_whitespace = self.diff.ignore_whitespace();
            self.runtime.file_diff(self.path.clone(), target, file, ignore_whitespace)
        } else if self.comparing() {
            let Some(compare) =
                self.shown_compare.as_ref().and_then(|shown| shown.workdir.as_ref())
            else {
                return;
            };
            self.workdir_compare_diff(compare)
        } else if let Some(preview) = &self.shown_stash {
            self.runtime.working_diff(self.path.clone(), preview.target())
        } else if let Some(side) = self.working_side.filter(|_| self.diff.reloads_in_place()) {
            self.scoped_working_diff(side)
        } else {
            let Some((path, sha)) = self.revision_file() else { return };
            let Some((node, _)) = self.graph.detail(&sha) else { return };
            let target = commit_diff_target(&sha, &node.parents);
            self.scoped_diff(self.path.clone(), target, Some(path))
        };
        self.refresh_diff(copy::JOB_LOADING_DIFF, loading, slot, cx);
    }
}
