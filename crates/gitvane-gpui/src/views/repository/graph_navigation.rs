use gitvane_terminal::TerminalLinkKind;

use super::*;
use crate::messages::ToastAction;

const HEAD_REVISION: &str = "HEAD";

impl RepositoryView {
    pub fn open_terminal_link(
        &mut self,
        link: TerminalLinkKind,
        shell_directory: &Path,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.state, RepositoryState::Loading) {
            self.pending_terminal_link = Some((link, shell_directory.to_path_buf()));
            return;
        }
        match link {
            TerminalLinkKind::CommitId(sha) => self.reveal_commit(&sha, cx),
            TerminalLinkKind::FilePath { path, line, .. } => {
                self.open_terminal_file_link(path, line, shell_directory, cx)
            }
            TerminalLinkKind::WebAddress(_) => {}
        }
    }

    fn open_terminal_file_link(
        &mut self,
        path: String,
        line: Option<u32>,
        shell_directory: &Path,
        cx: &mut Context<Self>,
    ) {
        let requested = Path::new(&path);
        let head = match &self.state {
            RepositoryState::Ready(data) => data.head_oid(&self.path),
            _ => None,
        };
        let Some(repo_path) = self.path.to_str() else {
            push_note(&self.messages, copy::TERMINAL_LINK_PATH_REFUSED, None, cx);
            return;
        };
        let canonical_repo = match std::fs::canonicalize(&self.path) {
            Ok(canonical) => canonical,
            Err(_) => {
                let error = Error::RepositoryPathUnavailable { path: self.path.clone() };
                push_failure(&self.messages, copy::TERMINAL_LINK_PATH_REFUSED, &error, cx);
                return;
            }
        };
        let primary = if requested.is_absolute() {
            requested.to_path_buf()
        } else {
            shell_directory.join(requested)
        };
        let mut candidates = vec![primary.clone()];
        if !requested.is_absolute() && shell_directory != canonical_repo.as_path() {
            candidates.push(self.path.join(requested));
        }
        let Some(head) = head else {
            push_note(&self.messages, copy::TERMINAL_LINK_PATH_REFUSED, None, cx);
            return;
        };
        let mut last_error = None;
        for candidate in &candidates {
            let Ok(relative) = candidate
                .strip_prefix(&canonical_repo)
                .or_else(|_| candidate.strip_prefix(&self.path))
            else {
                continue;
            };
            let relative = relative.to_string_lossy().into_owned();
            match engine_git::resolve_workdir_file(repo_path, &relative) {
                Ok(_) => {
                    self.open_revision_file_at_line(
                        head,
                        relative,
                        line.map(|line| line as usize),
                        cx,
                    );
                    return;
                }
                Err(error) => last_error = Some(error),
            }
        }
        match last_error {
            Some(error) => {
                push_failure(&self.messages, copy::TERMINAL_LINK_PATH_REFUSED, &error, cx)
            }
            None => push_note(&self.messages, copy::TERMINAL_LINK_PATH_REFUSED, None, cx),
        }
    }
    pub(super) fn select_find_scope(&mut self, scope: FindScope, cx: &mut Context<Self>) {
        if self.code_search.scope() == scope {
            return;
        }
        self.stop_file_search(cx);
        self.code_search.set_scope(scope);
        if scope == FindScope::Files {
            self.ask_code_meaning_consent(cx);
        }
        if !self.find.query().is_empty() {
            match scope {
                FindScope::Commits => {}
                FindScope::Files => self.run_file_search(true, cx),
                FindScope::History => self.run_code_search(cx),
                FindScope::Filtered if log_filter(self.find.query()).is_some() => {
                    self.run_filtered_history(cx)
                }
                FindScope::Filtered => {}
            }
        }
        self.focus_find(cx);
    }

    pub fn open_code_search(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        self.select_find_scope(FindScope::Files, cx);
        self.focus_find(cx);
    }

    pub fn find_in_history(&mut self, term: String, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        self.show_subview(RepositorySubview::History, cx);
        self.select_find_scope(FindScope::Commits, cx);
        self.focus_find(cx);
        self.find.set_query(term);
        self.find.await_hit();
        self.seek_awaited_hit(cx);
    }

    pub(super) fn seek_awaited_hit(&mut self, cx: &mut Context<Self>) {
        if self.find.awaiting() {
            self.step_find(true, cx);
            if self.graph.history_ended() {
                self.find.stop_awaiting();
            }
        }
    }

    pub(super) fn stop_file_search(&mut self, cx: &mut Context<Self>) {
        self.file_search_debounce = None;
        self.cancel_flight(LoadKind::FileSearch, cx);
    }

    pub(super) fn edit_file_search(&mut self, cx: &mut Context<Self>) {
        self.stop_file_search(cx);
        if self.code_search.edit_files(self.find.query()) {
            self.file_search_debounce =
                Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(theme::CODE_SEARCH_DEBOUNCE).await;
                    if let Some(view) = this.upgrade() {
                        view.update(cx, |view, cx| view.run_file_search(true, cx));
                    }
                }));
        }
        cx.notify();
    }

    pub(super) fn run_file_search(&mut self, build_index: bool, cx: &mut Context<Self>) {
        let query = self.find.query().to_owned();
        if query.len() > theme::CODE_SEARCH_MAX_PATTERN_BYTES {
            push_note(&self.messages, copy::CODE_SEARCH_TOO_LONG, None, cx);
            return;
        }
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        let Some(generation) = self.code_search.begin_files(&query) else {
            return;
        };
        let loading = self.runtime.code_search(self.path.clone(), query.clone());
        self.spawn_single_flight(
            LoadKind::FileSearch,
            copy::JOB_FILE_SEARCH,
            loading,
            cx,
            move |view, outcome, cx| match view.code_search.apply_files(generation, &query, outcome)
            {
                CodeSearchEffect::Failed(detail) => {
                    push_note(&view.messages, copy::CODE_SEARCH_FILES_FAILED, Some(detail), cx);
                }
                CodeSearchEffect::Applied => {
                    view.file_hits_scroll.scroll_to_item(view.code_search.selected_child());
                    if build_index
                        && view.code_search.incomplete()
                        && view.code_indexing == code_index::CodeIndexing::Idle
                    {
                        view.refresh_code_index(cx);
                    }
                }
                CodeSearchEffect::Unsearched { .. } | CodeSearchEffect::Stale => {}
            },
        );
        cx.notify();
    }

    pub(super) fn step_results(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.code_search.scope() == FindScope::Files {
            self.code_search.step(forward);
            self.file_hits_scroll.scroll_to_item(self.code_search.selected_child());
            cx.notify();
        } else {
            self.step_find(forward, cx);
        }
    }

    pub(super) fn submit_file_search(&mut self, cx: &mut Context<Self>) {
        if self.code_search.answers(self.find.query())
            && self.code_search.selected_match().is_some()
        {
            self.open_file_match(self.code_search.selected(), cx);
        } else {
            self.stop_file_search(cx);
            self.run_file_search(true, cx);
        }
    }

    pub(super) fn open_file_match(&mut self, position: usize, cx: &mut Context<Self>) {
        self.code_search.select(position);
        let Some(found) = self.code_search.selected_match().cloned() else {
            return;
        };
        let head = match &self.state {
            RepositoryState::Ready(data) => data.head_oid(&self.path),
            _ => None,
        };
        let Some(head) = head else {
            push_note(&self.messages, copy::CODE_SEARCH_FILES_FAILED, None, cx);
            return;
        };
        self.open_revision_file_at_line(head, found.path, Some(found.line as usize), cx);
        cx.notify();
    }

    pub(super) fn focus_surface_search(&mut self, cx: &mut Context<Self>) {
        match self.subview {
            RepositorySubview::History => self.focus_find(cx),
            RepositorySubview::PullRequests => self.focus_search(REPO_PR_SEARCH_ID, cx),
            RepositorySubview::Dependencies => self.focus_search(DEPENDENCIES_SEARCH_ID, cx),
            RepositorySubview::Stacks
            | RepositorySubview::Issues
            | RepositorySubview::Insights
            | RepositorySubview::Ci
            | RepositorySubview::Agents => {}
        }
    }

    fn focus_find(&mut self, cx: &mut Context<Self>) {
        if !self.close_panels(cx) {
            return;
        }
        self.show_subview(RepositorySubview::History, cx);
        self.focus_search(GRAPH_FIND_ID, cx);
        cx.notify();
    }

    pub(super) fn clear_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.clear();
        self.stop_file_search(cx);
        self.code_search.close();
        self.search_focus_pending = None;
        window.focus(&self.rows_focus, cx);
        cx.notify();
    }

    pub(super) fn find_position(&self, hits: &VecDeque<usize>) -> Option<usize> {
        self.find.current().and_then(|sha| self.graph.hit_rank(hits, sha))
    }

    pub(super) fn step_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let hits = self.graph.find_hits(self.find.query());
        let target = next_hit(self.find_position(&hits), hits.len(), forward)
            .and_then(|rank| self.graph.hit_sha(&hits, rank))
            .map(str::to_owned);
        cx.notify();
        let Some(sha) = target else {
            return;
        };
        let Some((_, parents)) = self.graph.locate(&sha) else {
            return;
        };
        self.find.set_current(sha.clone());
        self.select_commit(&sha, parents, SelectionGesture::Replace, cx);
        self.scroll_graph_to_sha(&sha);
    }

    pub(super) fn keep_selection_in_view(&mut self) {
        let measured = f32::from(self.graph_scroll.bounds().size.height);
        let previous = std::mem::replace(&mut self.graph_viewport_px, measured);
        if previous <= 0.0 || measured <= 0.0 || previous == measured {
            return;
        }
        let Some(row) =
            self.graph_selected.as_deref().and_then(|sha| self.graph.display_index(sha))
        else {
            return;
        };
        let top = row_scroll_offset_px(row);
        let offset = -f32::from(self.graph_scroll.offset().y);
        if top >= offset && top + theme::sized(theme::COMMIT_ROW_HEIGHT_PX) <= offset + previous {
            self.reveal_graph_row(row);
        }
    }

    pub(super) fn cover_graph(&mut self) {
        let covered =
            if self.code_search.shows_results() { theme::CODE_SEARCH_PANEL_HEIGHT_PX } else { 0.0 };
        let offset = self.graph_scroll.offset();
        let kept = (offset.y - px(covered - self.graph_covered_px)).min(px(0.0));
        self.graph_scroll.set_offset(gpui::point(offset.x, kept));
        self.graph_covered_px = covered;
    }

    pub(super) fn reveal_graph_row(&self, row: usize) {
        let row_px = theme::sized(theme::COMMIT_ROW_HEIGHT_PX);
        reveal_row_covered(&self.graph_scroll, row, row_px, self.graph_covered_px);
    }

    fn scroll_graph_to_sha(&mut self, sha: &str) {
        if let Some(row) = self.graph.display_index(sha) {
            self.graph_scroll.set_offset(gpui::point(px(0.0), px(-row_scroll_offset_px(row))));
        }
    }

    pub(super) fn toggle_insights(&mut self, cx: &mut Context<Self>) {
        self.graph_insights.toggle();
        if !self.graph_insights.is_enabled() {
            self.graph_heat.select(None);
        }
        self.refresh_insights(cx);
        cx.notify();
    }

    pub(super) fn refresh_insights(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.graph.snapshot().map(str::to_owned) else {
            return;
        };
        if !self.graph_insights.wants_load(&snapshot) {
            return;
        }
        self.graph_insights.begin_load();
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::GraphDateMap { snapshot },
            ReadResult::into_graph_date_map,
        );
        self.spawn_loading(copy::JOB_GRAPH_INSIGHTS, loading, cx, |view, outcome, _| {
            view.graph_insights.finish_load(outcome.ok())
        });
    }

    pub(super) fn select_heat_metric(
        &mut self,
        metric: Option<GraphHeatMetric>,
        cx: &mut Context<Self>,
    ) {
        self.graph_heat.select(metric);
        cx.notify();
    }

    pub(super) fn sync_graph_heat(&mut self, window: Range<usize>, cx: &mut Context<Self>) {
        if self.graph_heat.metric().is_none() {
            return;
        }
        let Some(snapshot) = self.graph.snapshot() else {
            return;
        };
        let Some(span) = self.graph.commit_positions(window) else {
            return;
        };
        let Some(request) = self.graph_heat.plan(snapshot, span) else {
            return;
        };
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(GRAPH_HEAT_REQUEST_DELAY).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.load_graph_heat(request, cx));
            }
        })
        .detach();
    }

    fn load_graph_heat(&mut self, request: HeatRequest, cx: &mut Context<Self>) {
        if !self.graph_heat.is_wanted(&request) {
            return;
        }
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::GraphHeatRange {
                snapshot: request.snapshot.clone(),
                start: request.start,
                count: request.count,
                metric: request.metric,
            },
            ReadResult::into_graph_heat_range,
        );
        self.spawn_loading(
            copy::JOB_GRAPH_HEAT,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(range) => view.graph_heat.apply(range),
                Err(error) => {
                    if view.graph_heat.first_failure(&request) {
                        view.report_read_error(copy::GRAPH_HEAT_LOAD_FAILED, &error, cx);
                    }
                }
            },
        );
    }

    pub(super) fn view_run(entity: &Entity<Self>) -> RunOpen {
        let entity = entity.clone();
        Rc::new(move |run, cx| {
            entity.update(cx, |_, cx| cx.emit(RepositoryEvent::OpenAgentRun(run)))
        })
    }

    pub fn agent_runs_changed(&mut self, cx: &mut Context<Self>) {
        self.agent_marks.recheck();
        cx.notify();
    }

    pub(super) fn sync_agent_marks(&mut self, cx: &mut Context<Self>) {
        let enabled = theme::palette().mark_agent_commits && self.remote_host.is_none();
        let load = match self.agent_marks.plan(enabled, self.graph.snapshot()) {
            MarkPlan::Idle => return,
            MarkPlan::Cleared => return cx.notify(),
            MarkPlan::Load(load) => load,
        };
        let loading = self.runtime.agent_commit_marks(self.path.clone(), load.known_clock);
        self.spawn_loading(copy::AGENT_MARKS_JOB, loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(loaded) => view.agent_marks.apply(&load.snapshot, loaded),
                Err(error) => view.report_read_error(copy::AGENT_MARKS_LOAD_FAILED, &error, cx),
            }
        });
    }

    pub(super) fn pick_insight_bin(&mut self, bin: usize, cx: &mut Context<Self>) {
        let Some(range) = self.graph_insights.click_bin(bin) else {
            cx.notify();
            return;
        };
        let (from, to) = match self.graph_insights.bounds(range) {
            Ok(bounds) => bounds,
            Err(error) => {
                self.graph_insights.clear();
                push_failure(&self.messages, copy::GRAPH_INSIGHTS_RANGE_INVALID, &error, cx);
                cx.notify();
                return;
            }
        };
        let Some(snapshot) = self.graph_insights.map().map(|map| map.snapshot.clone()) else {
            return;
        };
        let locating = self.runtime.graph_range_first_commit(self.path.clone(), snapshot, from, to);
        self.spawn_tracked(copy::JOB_REVEALING_COMMIT, locating, cx, |view, outcome, cx| {
            match outcome {
                Ok((_, Some(sha))) => view.scroll_to_commit(&sha, cx),
                Ok((_, None)) => view.graph_insights.mark_empty(true),
                Err(_) => view.graph_insights.clear(),
            }
        });
    }

    pub(super) fn clear_insights(&mut self, cx: &mut Context<Self>) {
        self.graph_insights.clear();
        cx.notify();
    }

    fn scroll_to_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.supersede_reveal();
        self.reveal_retries = 0;
        if self.show_revealed(sha, cx) {
            return;
        }
        let known_snapshot = self.graph.snapshot().map(str::to_owned);
        self.reveal_window(sha, known_snapshot, cx);
    }

    pub(super) fn toggle_history_menu(&mut self, cx: &mut Context<Self>) {
        self.history_menu_open = !self.history_menu_open;
        cx.notify();
    }

    pub(super) fn close_history_menu(&mut self, cx: &mut Context<Self>) {
        self.history_menu_open = false;
        cx.notify();
    }

    pub(super) fn run_branch_contains(&mut self, cx: &mut Context<Self>) {
        let begun = self.branch_contains.begin(&self.filter);
        if begun.is_some() || contains_revision(&self.filter).is_none() {
            self.cancel_flight(LoadKind::BranchContains, cx);
            self.branch_contains_debounce = None;
        }
        let Some((generation, revision)) = begun else {
            return;
        };
        self.branch_contains_debounce =
            Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(BRANCH_CONTAINS_DEBOUNCE).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.scan_branch_contains(generation, revision, cx));
                }
            }));
    }

    pub(super) fn scan_branch_contains(
        &mut self,
        generation: u64,
        revision: String,
        cx: &mut Context<Self>,
    ) {
        if !self.branch_contains.admits(generation) {
            return;
        }
        let loading = self.runtime.branches_containing(self.path.clone(), revision);
        self.spawn_single_flight(
            LoadKind::BranchContains,
            copy::JOB_BRANCH_CONTAINS,
            loading,
            cx,
            move |view, outcome, cx| {
                if let Some(error) = view.branch_contains.apply(generation, outcome) {
                    push_failure(&view.messages, copy::BRANCH_CONTAINS_FAILED, &error, cx);
                }
            },
        );
    }

    pub(super) fn run_code_search(&mut self, cx: &mut Context<Self>) {
        let pattern = self.find.query().to_owned();
        if pattern.len() > theme::CODE_SEARCH_MAX_PATTERN_BYTES {
            push_note(&self.messages, copy::CODE_SEARCH_TOO_LONG, None, cx);
            return;
        }
        let ready = matches!(self.state, RepositoryState::Ready(_))
            && self.graph.status() != GraphStatus::Failed;
        let Some((generation, request)) = self.code_search.begin(ready, &pattern) else {
            return;
        };
        let (sender, mut found) = tokio::sync::mpsc::unbounded_channel();
        let loading = self.runtime.history_search(self.path.clone(), request, sender);
        let listener = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(hit) = found.recv().await {
                let Some(view) = this.upgrade() else { break };
                view.update(cx, |view, cx| {
                    view.code_search.add_hit(generation, hit);
                    cx.notify();
                });
            }
        });
        self.spawn_single_flight(
            LoadKind::FileSearch,
            copy::JOB_CODE_SEARCH,
            loading,
            cx,
            move |view, outcome, cx| {
                drop(listener);
                match view.code_search.apply(generation, outcome) {
                    CodeSearchEffect::Failed(detail) => {
                        push_note(&view.messages, copy::CODE_SEARCH_FAILED, Some(detail), cx);
                    }
                    CodeSearchEffect::Applied => view.reveal_oid_hit(&pattern, cx),
                    CodeSearchEffect::Unsearched { unread, older_absent } => {
                        view.reveal_oid_hit(&pattern, cx);
                        if unread > 0 {
                            view.report_missing_files(
                                ::texts::Label::sentence(move || {
                                    copy::code_search_unsearched(unread)
                                }),
                                MissingContents::History {
                                    revision: HEAD_REVISION.to_owned(),
                                    path: None,
                                },
                                cx,
                            );
                        }
                        if older_absent {
                            view.report_cut_history(cx);
                        }
                    }
                    CodeSearchEffect::Stale => {}
                }
            },
        );
        cx.notify();
    }

    fn reveal_oid_hit(&mut self, pattern: &str, cx: &mut Context<Self>) {
        if let Some(sha) = self.code_search.oid_hit(pattern).map(str::to_owned) {
            self.reveal_commit(&sha, cx);
        }
    }

    fn report_cut_history(&mut self, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let messages = self.messages.clone();
        let action = ToastAction::new(copy::COMMAND_UNSHALLOW, move |_, cx| {
            let fetched =
                view.update(cx, |view, cx| view.command_action(CommandAction::Unshallow, cx));
            if fetched.is_err() {
                let messages = messages.clone();
                cx.defer(move |cx| push_note(&messages, copy::RETRY_UNAVAILABLE, None, cx));
            }
        });
        let cut = Error::HistoryNotHere;
        self.report_operation_error_with_action(copy::HISTORY_CUT_ROW, &cut, Some(action), cx);
    }

    pub(super) fn run_filtered_history(&mut self, cx: &mut Context<Self>) {
        if log_filter(self.find.query()).is_none() {
            push_note(&self.messages, copy::FILTER_NEEDS_PREFIX, None, cx);
            return;
        }
        let ready = matches!(self.state, RepositoryState::Ready(_));
        let Some((generation, filter)) = self.code_search.begin_filter(ready, self.find.query())
        else {
            return;
        };
        let loading = self.runtime.filtered_history(self.path.clone(), filter);
        self.spawn_single_flight(
            LoadKind::FileSearch,
            copy::JOB_CODE_SEARCH,
            loading,
            cx,
            move |view, outcome, cx| {
                if let CodeSearchEffect::Failed(detail) =
                    view.code_search.apply(generation, outcome)
                {
                    push_note(&view.messages, copy::CODE_SEARCH_FAILED, Some(detail), cx);
                }
            },
        );
        cx.notify();
    }

    pub(super) fn reveal_commit(&mut self, revision: &str, cx: &mut Context<Self>) {
        self.open_diff(cx);
        self.select_revealed(revision, cx);
    }

    pub(super) fn select_revealed(&mut self, revision: &str, cx: &mut Context<Self>) {
        self.restart_reveal();
        if self.show_revealed(revision, cx) {
            return;
        }
        let known_snapshot = self.graph.snapshot().map(str::to_owned);
        self.reveal_window(revision, known_snapshot, cx);
    }

    pub(super) fn begin_reveal(&mut self, cx: &mut Context<Self>) {
        self.restart_reveal();
        self.open_diff(cx);
    }

    fn restart_reveal(&mut self) {
        self.supersede_reveal();
        self.reveal_retries = 0;
    }

    pub(super) fn supersede_reveal(&mut self) {
        self.reveal_generation += 1;
        self.revealing = None;
    }

    pub(super) fn reveal_window(
        &mut self,
        revision: &str,
        known_snapshot: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.supersede_reveal();
        self.history_job_id(cx);
        let generation = self.reveal_generation;
        self.revealing = Some(revision.to_owned());
        let revealing = self.runtime.reveal_commit(
            self.path.clone(),
            revision.to_owned(),
            known_snapshot,
            self.graph.pinned_sha().map(str::to_owned),
            self.graph.seed_filter(),
        );
        let job = Rc::clone(&self.history_job);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let revision = revision.to_owned();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_REVEALING_COMMIT, revealing, cx).await;
            match this.upgrade() {
                Some(view) => {
                    view.update(cx, |view, cx| {
                        view.apply_reveal(generation, &revision, outcome, cx)
                    });
                }
                None => finish_orphaned_history_job(&job, &jobs, &messages, cx),
            }
        })
        .detach();
    }

    pub(super) fn apply_reveal(
        &mut self,
        generation: u64,
        revision: &str,
        outcome: Result<(String, RevealOutcome)>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.reveal_generation {
            if self.revealing.is_none() {
                if self.graph.staging() {
                    self.load_page(cx);
                }
                self.sync_history_job(cx);
            }
            return;
        }
        self.revealing = None;
        match outcome {
            Ok((sha, RevealOutcome::Window(range))) if self.release_source(cx) => {
                let effect = self.graph.show_window(range);
                self.drop_retired_rows(cx);
                self.refresh_graph_hover();
                match effect {
                    PageEffect::Failed(detail) | PageEffect::Unavailable(detail) => {
                        self.report_history_failure(detail, cx)
                    }
                    PageEffect::Restart => {
                        self.revealing = Some(revision.to_owned());
                        self.restart_history(cx)
                    }
                    PageEffect::Applied
                    | PageEffect::Stale
                    | PageEffect::Prepended
                    | PageEffect::Retry { .. }
                    | PageEffect::Abandoned
                    | PageEffect::Stopped => {
                        self.show_revealed(&sha, cx);
                    }
                }
            }
            Ok((_, RevealOutcome::Window(_))) => self.load_page(cx),
            Ok((_, RevealOutcome::Unreachable)) => {
                push_note(&self.messages, copy::COMMIT_UNREACHABLE, Some(revision.to_owned()), cx);
                self.load_page(cx);
            }
            Err(error) if is_live_duplicate(&error) && !is_scheduler_shutdown(&error) => {
                self.reveal_window(revision, None, cx);
            }
            Err(error) if is_superseded(&error) && self.reveal_retries < REVEAL_RETRY_LIMIT => {
                self.reveal_retries += 1;
                self.reveal_window(revision, None, cx);
            }
            Err(error) => {
                self.report_history_failure(error.to_string(), cx);
                self.load_page(cx);
                self.verify_selection(cx);
            }
        }
        self.sync_history_job(cx);
        cx.notify();
    }

    fn show_revealed(&mut self, sha: &str, cx: &mut Context<Self>) -> bool {
        let Some((_, parents)) = self.graph.locate(sha) else {
            return false;
        };
        self.scroll_anchor = None;
        if self.select_commit(sha, parents, SelectionGesture::Replace, cx) {
            self.scroll_graph_to_sha(sha);
        }
        true
    }

    pub fn selected_commit(&self) -> Option<&str> {
        self.graph_selected.as_deref()
    }
}
