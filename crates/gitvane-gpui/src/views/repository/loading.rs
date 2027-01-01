use shared_types::RepositoryCommandOptions;

use super::*;
use crate::jobs::is_endpoint_unsupported;
use crate::messages::dismiss_group;

impl RepositoryView {
    pub fn set_recents(&mut self, recents: Vec<RowView>, cx: &mut Context<Self>) {
        if self.recents != recents {
            self.recents = recents;
            cx.notify();
        }
    }

    pub(super) fn shows_path(&self) -> bool {
        self.remote_host.is_none()
            && !self.path.to_str().is_some_and(shared_types::endpoint::is_remote_endpoint)
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.open_deferred && matches!(self.state, RepositoryState::Ready(_)) {
            self.refresh_working(cx);
        }
        self.reload_everything = true;
        self.working_unread = false;
        self.start_reload(cx);
        if self.kind().is_lore() {
            self.restart_history(cx);
        }
    }

    pub(super) fn start_reload(&mut self, cx: &mut Context<Self>) {
        self.load_undo_steps(cx);
        if self.coalesced(LoadKind::Repository) {
            return;
        }
        let generation = self.loads.begin();
        self.open_probe.mark(REPOSITORY_LOAD_SUBMITTED_EVENT);
        let loading = self.runtime.load(self.path.clone(), self.open_probe.clock());
        self.spawn_single_flight(
            LoadKind::Repository,
            copy::JOB_LOADING_REPOSITORY,
            loading,
            cx,
            move |view, outcome, cx| view.apply_load(generation, outcome, cx),
        );
    }

    fn load_branch_protection(&mut self, cx: &mut Context<Self>) {
        let upstream = match &self.state {
            RepositoryState::Ready(data) => data.head_upstream(),
            _ => None,
        };
        let Some(upstream) = upstream else {
            self.branch_protection = None;
            return;
        };
        if self.branch_protection.as_ref().is_some_and(|(loaded, _)| loaded == &upstream) {
            return;
        }
        let generation = self.branch_protection_loads.begin();
        let (remote, branch) = upstream.clone();
        self.branch_protection = Some((upstream, None));
        let reading = self.runtime.branch_protection(remote, branch);
        self.spawn_restore(reading, cx, move |view, outcome, cx| {
            if !view.branch_protection_loads.admits(generation) {
                return;
            }
            if let Some((_, protection)) = &mut view.branch_protection {
                match outcome {
                    Ok(value) => *protection = Some(value),
                    Err(error) => tracing::debug!(%error, "branch protection unavailable"),
                }
                cx.notify();
            }
        });
    }

    fn load_divergence(&mut self, cx: &mut Context<Self>) {
        let pending = match &self.state {
            RepositoryState::Ready(data) => data.pending_divergence(),
            _ => Vec::new(),
        };
        if pending == self.divergence_requested {
            return;
        }
        let generation = self.divergence_loads.begin();
        self.divergence_requested = pending;
        if self.divergence_requested.is_empty() {
            return;
        }
        let counting = self.runtime.branch_divergence(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Divergence,
            copy::JOB_COUNTING_DIVERGENCE,
            counting,
            cx,
            move |view, outcome, cx| {
                if !view.divergence_loads.admits(generation) {
                    return;
                }
                match outcome {
                    Ok(counted) => {
                        view.data_revision += 1;
                        if let RepositoryState::Ready(data) = &mut view.state {
                            data.adopt_divergence(&counted, &HashSet::new());
                            view.graph.set_refs(&data.branches, &data.uncounted, data.trunk());
                            if let Listing::Listed(worktrees) = &data.worktrees {
                                view.graph.set_worktrees(&view.path, worktrees);
                            }
                        }
                        view.load_divergence(cx);
                    }
                    Err(error) => {
                        view.divergence_requested.clear();
                        if !is_superseded(&error) {
                            view.report_read_error(copy::DIVERGENCE_LOAD_FAILED, &error, cx)
                        }
                    }
                }
            },
        );
    }

    fn apply_load(
        &mut self,
        generation: u64,
        outcome: Result<RepositoryData>,
        cx: &mut Context<Self>,
    ) {
        self.open_probe.mark(REPOSITORY_APPLY_LOAD_EVENT);
        self.data_revision += 1;
        self.state = match self.loads.resolve(generation, outcome) {
            LoadEffect::Stale => return,
            LoadEffect::Ready(mut data) => {
                let weak = cx.entity().downgrade();
                if cx
                    .try_global::<OpenRepositories>()
                    .is_none_or(|open| open.0.get(&self.path) != Some(&weak))
                {
                    let open = &mut cx.default_global::<OpenRepositories>().0;
                    open.retain(|_, view| view.upgrade().is_some());
                    open.insert(self.path.clone(), weak);
                }
                let opening = !matches!(self.state, RepositoryState::Ready(_));
                let group = self.notice_group(REPOSITORY_UNAVAILABLE_GROUP);
                dismiss_group(&self.messages, &group, cx);
                let everything = std::mem::take(&mut self.reload_everything) || opening;
                if opening {
                    self.load_commit_draft(cx);
                }
                let unread = self.working_unread;
                self.working_unread &= self.pending.contains(&LoadKind::Repository);
                let mut head_moved = false;
                if let RepositoryState::Ready(previous) = &self.state {
                    head_moved = data.moves_head(previous);
                    data.keep_listings(previous);
                    data.adopt_divergence(&previous.branches, &previous.uncounted);
                }
                self.sync_shown_stash(&data, cx);
                self.management.set_remotes(data.remotes.clone());
                self.show_fetch_choices();
                self.management.retire_pending(&data.stashes);
                self.management.set_subtrees(data.subtrees.clone());
                if self.management.tab() == Some(ManagementTab::Worktrees) {
                    self.load_management(ManagementTab::Worktrees, cx);
                }
                if opening && !self.open_deferred {
                    self.recall_landings(cx);
                }
                if self.subview == RepositorySubview::Stacks {
                    let wanted = self.stack.wanted_stack_id();
                    self.load_stacks(wanted, cx);
                }
                if !self.open_deferred && !self.kind().is_lore() {
                    if opening || (unread && head_moved) {
                        self.refresh_working(cx);
                    }
                    if everything {
                        self.load_deferred_open(cx);
                    } else if head_moved {
                        self.load_identity(cx);
                        self.load_commit_prefix(cx);
                    }
                    if everything || head_moved {
                        self.load_subtrees(cx);
                    }
                    self.load_listings(cx);
                    self.refresh_code_index(cx);
                }
                if head_moved && self.code_search.scope() == FindScope::Files {
                    self.stop_file_search(cx);
                    self.code_search.clear();
                    self.run_file_search(true, cx);
                }
                let pin = self.graph.set_refs(&data.branches, &data.uncounted, data.trunk());
                if let Some((generation, revision)) = self.branch_contains.refresh() {
                    self.scan_branch_contains(generation, revision, cx);
                }
                if pin.cleared {
                    self.persist_pin(None, cx);
                }
                if pin.filter_dropped {
                    self.persist_seed_filter(cx);
                }
                self.graph_menu_highlight = MenuHighlight::default();
                if self.branch_card.open().is_some() && self.branch_card_view().is_none() {
                    self.branch_card.dismiss();
                }
                if let Listing::Listed(worktrees) = &data.worktrees {
                    self.graph.set_worktrees(&self.path, worktrees);
                }
                if pin.moved || pin.filter_dropped || self.reloads_graph(&data) {
                    self.reload_history(cx);
                } else if self.selection_checks.take_deferred() {
                    self.check_selection(cx);
                }
                self.reorder_due = !self.open_deferred && !self.kind().is_lore();
                self.open_probe.mark(REPOSITORY_REFS_LOADED_EVENT);
                if opening {
                    cx.emit(RepositoryEvent::WorkingTreeChanged);
                }
                self.sync_bisect(&data, cx);
                RepositoryState::Ready(data)
            }
            LoadEffect::Unavailable(reason) => {
                if reason == RepositoryUnavailableReason::PermissionDenied {
                    self.push_repository_unavailable(reason, cx);
                }
                self.mark_unavailable(reason, cx);
                self.sync_operation_job(cx);
                cx.notify();
                return;
            }
            LoadEffect::Unreadable(detail) => {
                push_note(&self.messages, copy::COMMON_REPOSITORY_UNAVAILABLE, Some(detail), cx);
                self.mark_unavailable(RepositoryUnavailableReason::PermissionDenied, cx);
                self.sync_operation_job(cx);
                cx.notify();
                return;
            }
            LoadEffect::EndpointUnsupported(detail) => {
                push_note(&self.messages, copy::REPOSITORY_LOAD_FAILED, Some(detail), cx);
                self.sync_operation_job(cx);
                cx.notify();
                return;
            }
            LoadEffect::Superseded => {
                self.pending.insert(LoadKind::Repository);
                return;
            }
            LoadEffect::Stopped => {
                self.pending.remove(&LoadKind::Repository);
                if matches!(self.state, RepositoryState::Ready(_)) {
                    return;
                }
                RepositoryState::Failed(copy::COMMON_CANCELLED.to_owned())
            }
            LoadEffect::Failed(detail) => {
                push_note(&self.messages, copy::REPOSITORY_LOAD_FAILED, Some(detail.clone()), cx);
                RepositoryState::Failed(detail)
            }
        };
        self.sync_graph_worktrees();
        self.sync_operation_job(cx);
        self.refresh_fetch_status(cx);
        if matches!(self.state, RepositoryState::Ready(_)) && !self.graph.in_flight() {
            self.finish_first_page(cx);
        }
        if !self.open_deferred && !self.kind().is_lore() {
            self.load_branch_protection(cx);
            self.load_divergence(cx);
        }
        if let Some((link, directory)) = self.pending_terminal_link.take() {
            self.open_terminal_link(link, &directory, cx);
        }
        cx.notify();
    }

    pub(super) fn save_open_summary(
        &mut self,
        summary: shared_types::RepositoryOpenSummary,
        cx: &mut Context<Self>,
    ) {
        if self.open_summary_sent.as_ref() == Some(&summary) {
            return;
        }
        self.open_summary_sent = Some(summary.clone());
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        WriteQueue::spawn(
            &self.open_summary_save,
            summary,
            copy::OPEN_SUMMARY_SAVE_FAILED,
            self.messages.clone(),
            move |summary| runtime.set_open_summary(path.clone(), summary),
            cx,
        );
    }

    pub(super) fn load_subtrees(&mut self, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::Subtrees) {
            return;
        }
        let loading = self.runtime.load_subtrees(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Subtrees,
            copy::JOB_LOADING_SUBTREES,
            loading,
            cx,
            |view, outcome, cx| {
                let listing = Listing::from_read(outcome);
                if listing.superseded() {
                    return;
                }
                let repository = Some(view.repository_label.clone());
                view.messages.update(cx, |messages, cx| {
                    messages.report_listing(
                        SUBTREES_MESSAGE_GROUP,
                        MessageKind::RepositorySubtreesFailed,
                        repository,
                        copy::SUBTREES_LOAD_FAILED,
                        listing.failure(),
                        cx,
                    )
                });
                view.management.set_subtrees(listing.clone());
                view.data_revision += 1;
                if let RepositoryState::Ready(data) = &mut view.state {
                    data.subtrees = listing;
                }
                cx.notify();
            },
        );
    }

    pub(super) fn load_listings(&mut self, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::Listings) {
            return;
        }
        let loading = self.runtime.load_listings(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Listings,
            copy::JOB_LOADING_LISTINGS,
            loading,
            cx,
            |view, outcome, cx| match outcome {
                Ok(listings) => view.apply_listings(listings, cx),
                Err(error) if is_superseded(&error) => {}
                Err(error) => view.report_operation_error(copy::LISTINGS_LOAD_FAILED, &error, cx),
            },
        );
    }

    fn apply_listings(&mut self, listings: DeferredListings, cx: &mut Context<Self>) {
        let DeferredListings { tags, worktrees, submodules, history_cut, push_target } = listings;
        if !push_target.as_ref().is_err_and(is_superseded) {
            self.commands.set_push_target(push_target);
        }
        match history_cut {
            Ok(cut) => self.shallow = !cut.is_empty(),
            Err(error) if is_superseded(&error) || is_endpoint_unsupported(&error) => {}
            Err(error) => self.report_operation_error(copy::HISTORY_CUT_LOAD_FAILED, &error, cx),
        }
        let repository = Some(self.repository_label.clone());
        let truncated = tags.listed().is_some_and(|tags| tags.more);
        let tags = tags.map(|tags| tags.names);
        self.messages.update(cx, |messages, cx| {
            if truncated {
                let notice = copy::TAGS_NOT_ALL_SHOWN;
                let key = MessageKey {
                    group: notice.english().to_owned(),
                    kind: MessageKind::RepositoryTagsFailed,
                    code: repository.as_ref().map(ToString::to_string),
                };
                messages.push_keyed_severity(key, MessageSeverity::Warning, notice, None, cx);
            }
            let reports = [
                (
                    TAGS_MESSAGE_GROUP,
                    MessageKind::RepositoryTagsFailed,
                    copy::TAGS_LOAD_FAILED,
                    tags.failure(),
                ),
                (
                    WORKTREES_MESSAGE_GROUP,
                    MessageKind::RepositoryWorktreesFailed,
                    copy::WORKTREES_LOAD_FAILED,
                    worktrees.failure(),
                ),
                (
                    SUBMODULES_MESSAGE_GROUP,
                    MessageKind::RepositorySubmodulesFailed,
                    copy::SUBMODULES_LOAD_FAILED,
                    submodules.failure(),
                ),
            ];
            for (group, kind, summary, failure) in reports {
                if !failure.is_some_and(is_superseded) {
                    messages.report_listing(group, kind, repository.clone(), summary, failure, cx);
                }
            }
        });
        let superseded = tags.superseded() || worktrees.superseded() || submodules.superseded();
        if let (RepositoryState::Ready(data), Some(now)) = (&self.state, submodules.listed())
            && let Some(earlier) = data.submodules.listed()
        {
            let moved = now.repinned(earlier);
            self.report_left_behind(moved, cx);
        }
        self.data_revision += 1;
        let RepositoryState::Ready(data) = &mut self.state else {
            return;
        };
        if !tags.superseded() {
            data.tags = tags;
        }
        if !submodules.superseded() {
            data.submodules = submodules;
        }
        let (mut moved, mut unproven) = (false, false);
        if !worktrees.superseded() {
            if let Some(heads) = worktrees.detached_heads() {
                match self.history_worktrees.detached_heads() {
                    Some(built_from) => moved = heads != built_from,
                    None => {
                        unproven = heads.iter().any(|head| self.graph.index_of(head).is_none());
                    }
                }
            }
            if worktrees.listed().is_some() {
                self.history_worktrees = worktrees.clone();
            }
            data.worktrees = worktrees;
        }
        let (tags, worktrees, submodules) =
            (data.tags.clone(), data.worktrees.clone(), data.submodules.clone());
        self.management.set_worktrees(worktrees.clone());
        if let Some(index) = self.management.set_submodules(submodules) {
            self.management_action(ManagementAction::InspectSubmodule(index), cx);
        }
        self.release.set_tags(&tags);
        if let Listing::Listed(worktrees) = &worktrees {
            self.graph.set_worktrees(&self.path, worktrees);
            self.load_worktree_counts(worktrees, cx);
        }
        self.sync_graph_worktrees();
        if moved {
            self.reload_history(cx);
        } else if unproven {
            self.check_history(cx);
        }
        if superseded {
            self.load_listings(cx);
        }
        cx.notify();
    }

    fn check_history(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.graph.snapshot().map(str::to_owned) else {
            return;
        };
        let checking = self.runtime.history_snapshot(self.path.clone(), self.graph.seed_filter());
        self.spawn_single_flight(
            LoadKind::HistoryCheck,
            copy::JOB_LOADING_HISTORY,
            checking,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(current) if current == shown => {}
                Err(error) if !is_superseded(&error) => {
                    view.report_read_error(copy::HISTORY_LOAD_FAILED, &error, cx);
                }
                Ok(_) | Err(_) if view.graph.snapshot() == Some(shown.as_str()) => {
                    view.reload_history(cx)
                }
                Ok(_) | Err(_) => {}
            },
        );
    }

    fn expire_discards(&mut self, cx: &mut Context<Self>) {
        if !self.shows_path() {
            return;
        }
        let expiring = self.runtime.expire_discards(self.path.clone());
        self.spawn_restore(expiring, cx, |view, outcome, cx| match outcome {
            Ok(removed) => {
                if removed > 0 && view.discards_modal_open() {
                    view.load_discards(cx);
                }
            }
            Err(error) => view.report_operation_error(copy::DISCARD_CLEANUP_WARNING, &error, cx),
        });
    }

    fn load_deferred_open(&mut self, cx: &mut Context<Self>) {
        self.load_branch_protection(cx);
        self.load_identity(cx);
        self.load_commit_prefix(cx);
        self.load_ai_help_off(cx);
        self.load_command_options(cx);
        self.load_open_pull_request_count(cx);
    }

    fn load_open_pull_request_count(&mut self, cx: &mut Context<Self>) {
        if self.pull_requests_untouched() {
            self.load_repository_pull_requests(false, cx);
        }
    }

    pub(super) fn pull_requests_untouched(&self) -> bool {
        self.repository_pull_requests.body().is_none()
            && !self.repository_pull_requests.is_loading()
    }

    fn finish_first_page(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        let opening = std::mem::take(&mut self.open_deferred);
        if opening && self.kind().is_lore() {
            self.commands.set_options(RepositoryCommandOptions::default());
            self.load_identity(cx);
            if !std::mem::take(&mut self.working_early) {
                self.refresh_working(cx);
            }
        } else if opening {
            self.open_probe.first_page_applied();
            self.reorder_due = true;
            if self.watch_settled {
                if !std::mem::take(&mut self.working_early) {
                    self.refresh_working(cx);
                }
                self.load_listings(cx);
            }
            self.load_deferred_open(cx);
            self.recall_landings(cx);
            self.load_divergence(cx);
            self.load_subtrees(cx);
            self.load_recoverable(cx);
            self.resolve_picture_origin(cx);
            self.load_attached_tracker_bindings(false, cx);
            self.refresh_code_index(cx);
            self.expire_discards(cx);
        }
    }

    pub(super) fn reload_history(&mut self, cx: &mut Context<Self>) {
        self.abandoned_reloads = 0;
        self.scroll_anchor = self.first_visible_anchor();
        self.restart_history(cx);
    }

    pub(super) fn restart_history(&mut self, cx: &mut Context<Self>) {
        self.reveal_generation += 1;
        self.reveal_retries = 0;
        let target = self
            .revealing
            .take()
            .or_else(|| self.graph_selected.clone().filter(|_| self.graph.origin() > 0))
            .filter(|_| !self.kind().is_lore());
        self.graph.begin_reload();
        match target {
            Some(revision) => self.reveal_window(&revision, None, cx),
            None => {
                self.load_page(cx);
                self.verify_selection(cx);
            }
        }
    }

    pub(super) fn load_history_preview(
        &mut self,
        seed_filter: Option<shared_types::GraphSeedFilter>,
        cx: &mut Context<Self>,
    ) {
        let loading = self.runtime.first_window_preview(self.path.clone(), seed_filter);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_history_preview(outcome, cx));
            }
        })
        .detach();
    }

    fn apply_history_preview(&mut self, outcome: Result<GraphPage>, cx: &mut Context<Self>) {
        match outcome.and_then(|page| self.graph.show_preview(page)) {
            Ok(true) => self.open_probe.mark(REPOSITORY_PREVIEW_APPLIED_EVENT),
            Ok(false) => {}
            Err(error) if is_superseded(&error) => {}
            Err(error) => self.report_history_failure(error.to_string(), cx),
        }
        cx.notify();
    }

    pub(super) fn open_preview_summary(&self) -> Option<String> {
        let preview = self.open_preview.as_ref()?;
        Some(copy::open_preview_summary(preview.branch.as_deref(), preview.changed_files as usize))
    }

    pub(super) fn load_page(&mut self, cx: &mut Context<Self>) {
        let request = self.graph.request();
        self.dispatch_page(request, cx);
    }

    pub(super) fn load_before(&mut self, cx: &mut Context<Self>) {
        let request = self.graph.request_before();
        self.dispatch_page(request, cx);
    }

    fn dispatch_page(&mut self, request: Result<Option<PageRequest>>, cx: &mut Context<Self>) {
        let request = match request {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(error) => {
                self.report_history_failure(error.to_string(), cx);
                return;
            }
        };
        self.open_probe.page_dispatched();
        let first_page_clock = self.open_probe.first_page_clock();
        let generation = request.generation;
        let loading = self.runtime.graph_page(self.path.clone(), request, first_page_clock);
        self.history_job_id(cx);
        let job = Rc::clone(&self.history_job);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            if let Some(clock) = first_page_clock {
                clock.emit(REPOSITORY_PAGE_RESULT_EVENT);
            }
            match this.upgrade() {
                Some(view) => {
                    view.update(cx, |view, cx| view.apply_page(generation, outcome, cx));
                }
                None => finish_orphaned_history_job(&job, &jobs, &messages, cx),
            }
        })
        .detach();
    }

    pub(super) fn drop_retired_rows(&mut self, cx: &mut Context<Self>) {
        if let Some(retired) = self.graph.take_retired() {
            cx.background_executor().spawn(async move { drop(retired) }).detach();
        }
    }

    pub(super) fn history_job_id(&mut self, cx: &mut Context<Self>) -> u64 {
        if let Some(id) = self.history_job.get() {
            return id;
        }
        let id = self.jobs.update(cx, |jobs, cx| jobs.start_routine(copy::JOB_LOADING_HISTORY, cx));
        self.history_job.set(Some(id));
        id
    }

    pub(super) fn sync_history_job(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.history_job.get() else {
            return;
        };
        let settled = self.graph.history_job_outcome(self.find.query());
        if settled.is_some() {
            self.history_job.set(None);
        }
        let progress = match settled {
            Some(JobOutcome::Cancelled) => self.jobs.update(cx, |jobs, cx| jobs.discard(id, cx)),
            Some(outcome) => self.jobs.update(cx, |jobs, cx| jobs.finish(id, outcome, cx)),
            None => self.graph.loaded_count().and_then(|count| {
                self.jobs.update(cx, |jobs, cx| jobs.report(id, count, None, cx))
            }),
        };
        if let Err(error) = progress {
            push_note(&self.messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
        }
    }

    pub(super) fn apply_page(
        &mut self,
        generation: u64,
        outcome: Result<GraphPage>,
        cx: &mut Context<Self>,
    ) {
        let shown_before = self.graph.display_len();
        let effect = self.graph.apply(generation, outcome);
        self.drop_retired_rows(cx);
        self.refresh_graph_hover();
        self.refresh_bisect_marks();
        match effect {
            PageEffect::Restart => self.restart_history(cx),
            PageEffect::Failed(detail) | PageEffect::Unavailable(detail) => {
                self.report_history_failure(detail, cx);
                self.finish_first_page(cx);
            }
            PageEffect::Prepended => {
                self.abandoned_reloads = 0;
                let added = self.graph.display_len().saturating_sub(shown_before);
                let shifted = self.graph_scroll.offset().y - px(row_scroll_offset_px(added));
                self.graph_scroll.set_offset(gpui::point(px(0.0), shifted));
                self.follow_head(cx);
            }
            PageEffect::Applied if self.graph.staging() => self.load_page(cx),
            PageEffect::Applied => {
                self.abandoned_reloads = 0;
                if let Some(anchor) = self.scroll_anchor.take() {
                    self.shift_to_anchor(&anchor);
                }
                self.follow_head(cx);
                self.finish_first_page(cx);
            }
            PageEffect::Retry { before: false } => self.load_page(cx),
            PageEffect::Retry { before: true } => self.load_before(cx),
            PageEffect::Abandoned if self.abandoned_reloads < SUPERSEDED_RETRY_LIMIT => {
                self.abandoned_reloads += 1;
                self.scroll_anchor =
                    self.scroll_anchor.take().or_else(|| self.first_visible_anchor());
                self.restart_history(cx);
            }
            PageEffect::Abandoned | PageEffect::Stopped => self.finish_first_page(cx),
            PageEffect::Stale => {}
        }
        self.seek_awaited_hit(cx);
        self.refresh_insights(cx);
        self.sync_history_job(cx);
        self.check_deferred_selection(cx);
        cx.notify();
    }

    fn history_settling(&self) -> bool {
        self.loads.in_flight() || self.graph.in_flight()
    }

    pub(super) fn verify_selection(&mut self, cx: &mut Context<Self>) {
        self.cancel_flight(LoadKind::SelectionCheck, cx);
        self.selection_checks.defer();
        self.check_deferred_selection(cx);
    }

    fn check_deferred_selection(&mut self, cx: &mut Context<Self>) {
        if !self.history_settling() && self.selection_checks.take_deferred() {
            self.check_selection(cx);
        }
    }

    fn check_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.graph_members.members().to_vec();
        if selected.is_empty() || self.kind().is_lore() {
            return;
        }
        let generation = self.selection_checks.begin();
        let checking = self.runtime.unreachable_commits(
            self.path.clone(),
            selected.clone(),
            self.graph.seed_filter(),
        );
        self.spawn_single_flight(
            LoadKind::SelectionCheck,
            copy::JOB_CHECKING_SELECTION,
            checking,
            cx,
            move |view, outcome, cx| view.apply_selection_check(generation, &selected, outcome, cx),
        );
    }

    fn apply_selection_check(
        &mut self,
        generation: u64,
        checked: &[String],
        outcome: Result<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        let unchanged = self.graph_members.members() == checked;
        match self.selection_checks.resolve(generation, self.history_settling(), unchanged, outcome)
        {
            CheckEffect::Clear => self.clear_selection(),
            CheckEffect::Recheck => self.check_selection(cx),
            CheckEffect::Report(reason) => self.report_history_failure(reason, cx),
            CheckEffect::Defer | CheckEffect::Stale | CheckEffect::Keep => {}
        }
        cx.notify();
    }

    fn reloads_graph(&self, data: &RepositoryData) -> bool {
        self.graph.status() == GraphStatus::Failed
            || self.graph.reload_pending()
            || match &self.state {
                RepositoryState::Ready(previous) => data.moves_graph(previous),
                _ => !self.open_deferred || (self.graph.is_empty() && !self.graph.in_flight()),
            }
    }

    fn first_visible_anchor(&self) -> Option<ScrollAnchor> {
        let row = scrolled_top(&self.graph_scroll, theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
        if self.graph_scroll.offset().y >= px(0.0) {
            return None;
        }
        let sha = self.graph.anchor_sha_at(row)?.to_owned();
        let row = self.graph.display_index(&sha)?;
        Some(ScrollAnchor { sha, row })
    }

    pub(super) fn held_anchor(&self) -> Option<ScrollAnchor> {
        let first = self.first_visible_anchor()?;
        self.selected_anchor().or(Some(first))
    }

    pub(super) fn selected_anchor(&self) -> Option<ScrollAnchor> {
        let top = scrolled_top(&self.graph_scroll, theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
        let shown =
            top..top + viewport_rows(&self.graph_scroll, theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
        let sha = self.graph_selected.clone()?;
        let row = self.graph.display_index(&sha).filter(|row| shown.contains(row))?;
        Some(ScrollAnchor { sha, row })
    }

    pub(super) fn shift_to_anchor(&mut self, anchor: &ScrollAnchor) {
        let Some(row) = self.graph.display_index(&anchor.sha) else {
            return;
        };
        let shift =
            px((row as f32 - anchor.row as f32) * theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
        self.graph_scroll.set_offset(gpui::point(px(0.0), self.graph_scroll.offset().y - shift));
    }

    pub(super) fn report_history_failure(&self, detail: String, cx: &mut Context<Self>) {
        push_note(&self.messages, copy::HISTORY_LOAD_FAILED, Some(detail), cx);
    }

    pub(super) fn mark_unavailable(
        &mut self,
        reason: RepositoryUnavailableReason,
        cx: &mut Context<Self>,
    ) {
        let group = self.notice_group(REPOSITORY_UNAVAILABLE_GROUP);
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group_except(&group, &[unavailable_line(reason).as_str()], cx)
        });
        self.selection_checks.cancel();
        self.ownership_subscription = None;
        self.ownership.reset();
        self.cancel_flights(cx);
        self.working_early = false;
        self.forget_worktree_reads(cx);
        self.divergence_requested.clear();
        self.diff.reset();
        self.review_diff.reset();
        self.detail_mut().inspection.close();
        self.detail_mut().blame.disable();
        let kept_conflict_choices =
            self.operations.conflicts.as_ref().is_some_and(ConflictsModel::has_choices);
        self.close_panels_keeping_conflicts();
        if kept_conflict_choices {
            push_note(&self.messages, copy::CONFLICT_CHOICES_KEPT_UNAVAILABLE, None, cx);
        }
        self.close_subviews();
        self.repository_pull_requests.close();
        self.subview = RepositorySubview::History;
        cx.emit(RepositoryEvent::SubviewChanged);
        self.working.mark_unavailable(reason);
        self.data_revision += 1;
        self.state = RepositoryState::Unavailable(reason);
        self.sync_graph_worktrees();
        self.refresh_coupling(cx);
    }

    pub(super) fn apply_watch_start_failure(
        &mut self,
        generation: u64,
        effect: &WatchStartEffect,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.loads.watch_unavailable(generation, effect) {
            self.mark_unavailable(reason, cx);
            cx.notify();
        }
    }

    pub(super) fn apply_watch(&mut self, event: RepositoryWatchEvent, cx: &mut Context<Self>) {
        self.agent_marks.recheck();
        if let Some(reason) = event.unavailable_reason {
            self.mark_unavailable(reason, cx);
            cx.notify();
        } else if let Some(detail) = event.error {
            self.working.forget_listed();
            push_note(&self.messages, copy::REPOSITORY_WATCH_FAILED, Some(detail), cx);
        } else {
            self.refresh_impact(&event.impact, cx);
        }
    }

    pub(super) fn settle_watch(&mut self, unchanged: bool, cx: &mut Context<Self>) {
        self.watch_settled = true;
        if !unchanged {
            self.refresh_impact(&RepositoryWatchImpact::everything(), cx);
        } else if !self.open_deferred && !matches!(self.state, RepositoryState::Unavailable(_)) {
            self.refresh_working(cx);
            self.load_listings(cx);
        }
        self.read_working_early(cx);
    }

    pub(super) fn read_working_early(&mut self, cx: &mut Context<Self>) {
        if self.open_deferred && !matches!(self.state, RepositoryState::Unavailable(_)) {
            self.working_early = true;
            self.refresh_working(cx);
        }
    }

    pub(crate) fn refresh_impact(
        &mut self,
        impact: &RepositoryWatchImpact,
        cx: &mut Context<Self>,
    ) {
        self.working_early &= !impact.touches_checkout();
        if self.background {
            self.held_impact.merge(impact.clone());
            return;
        }
        let (stale, submodules) = match &self.state {
            RepositoryState::Ready(data) => (
                impact.repository || (impact.current && data.operation().is_some()),
                data.submodules.listed().is_some_and(|listing| !listing.entries.is_empty()),
            ),
            _ => (true, false),
        };
        if stale {
            self.working.forget_listed();
        }
        if stale && impact.every_checkout {
            self.reload(cx);
        } else if stale {
            if !impact.current {
                self.working_unread = true;
            } else if !self.open_deferred && matches!(self.state, RepositoryState::Ready(_)) {
                self.refresh_current(cx);
            }
            self.start_reload(cx);
        } else {
            match impact.named_paths() {
                Some(paths) if self.inspected.is_none() => self.refresh_named(paths.clone(), cx),
                _ if impact.current => self.refresh_current(cx),
                _ => {}
            }
            if impact.current && submodules {
                self.load_listings(cx);
            }
            self.reread_worktrees(impact.checkouts.iter().filter_map(|root| root.to_str()), cx);
        }
        if impact.touches_checkout() {
            cx.emit(RepositoryEvent::WorkingTreeChanged);
        }
    }

    pub(crate) fn set_background(&mut self, background: bool, cx: &mut Context<Self>) {
        self.background = background;
        if !background && !self.held_impact.is_none() {
            let held = std::mem::take(&mut self.held_impact);
            self.refresh_impact(&held, cx);
        }
    }

    fn refresh_current(&mut self, cx: &mut Context<Self>) {
        if self.inspected.is_some() {
            self.load_working(WorkingTarget::Current, None, cx);
        } else {
            self.refresh_working(cx);
        }
    }
}
