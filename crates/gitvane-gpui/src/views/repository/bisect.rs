use shared_types::RevertRequest;
use shared_types::bisect::{BisectOrigin, BisectPhase, BisectState, BisectVerdict};
use workspace_runtime::bisect_run::BisectRunEnd;

use crate::element_ids::BISECT_STOP_CONFIRMATION;
use crate::model::{
    BisectRunAction, BisectRunStage, OperationPlan, OperationRefusal, PossibleBisectQuery,
};
use crate::organisms::{StateAction, bisect_state_actions, discard_confirmation};
use crate::runtime::bisect::BisectRunEvent;
use crate::runtime::is_remote_path;

use super::*;

impl RepositoryView {
    pub(super) fn bisect_states(&self) -> &[BisectState] {
        match &self.state {
            RepositoryState::Ready(data) => &data.bisect_states,
            _ => &[],
        }
    }

    pub(super) fn primary_bisect_state(&self) -> Option<(&BisectState, usize)> {
        let open_path = self.path.to_string_lossy();
        primary_bisect(self.bisect_states(), &open_path)
    }

    pub(super) fn bisect_marks(&self) -> Option<&BisectMarks> {
        if self.bisect_marks_cache.is_empty() { None } else { Some(&self.bisect_marks_cache) }
    }

    pub(super) fn refresh_bisect_marks(&mut self) {
        let open_path = self.path.to_string_lossy();
        self.bisect_marks_cache = match primary_bisect(self.bisect_states(), &open_path) {
            Some((state, _)) => bisect_marks(state, self.bisect.possible_range.possible()),
            None => BisectMarks::default(),
        };
    }

    pub(super) fn sync_bisect(&mut self, data: &RepositoryData, cx: &mut Context<Self>) {
        let open_path = self.path.to_string_lossy();
        let primary = primary_bisect(&data.bisect_states, &open_path);
        if let Some((state, _)) = primary
            && !is_remote_path(&self.path)
            && self.bisect.first_load_of(&state.worktree_path)
        {
            let taking = self.runtime.take_interrupted_bisect_run(state.worktree_path.clone());
            self.spawn_tracked(None, taking, cx, |view, outcome, cx| match outcome {
                Ok(true) => view.warn(copy::BISECT_RUN_INTERRUPTED, None, cx),
                Ok(false) => {}
                Err(error) => {
                    view.report_operation_error(copy::BISECT_RUN_ACCESS_FAILED, &error, cx)
                }
            });
        }
        let state = primary.map(|(state, _)| state);
        if let Some((generation, query)) = self.bisect.possible_range.refresh(state) {
            self.load_possible_bisect_commits(query, generation, cx);
        }
        self.bisect_marks_cache = match primary {
            Some((state, _)) => bisect_marks(state, self.bisect.possible_range.possible()),
            None => BisectMarks::default(),
        };
        self.management.set_bisecting(
            own_bisect_worktree_paths(&data.bisect_states).into_iter().map(str::to_owned).collect(),
        );
        if self.bisect.note_state(state) {
            self.bisect_result_modal.open();
        }
        self.bisect.forced_stop = false;
        if let Some(state) = state
            && let Some(BisectResultView::Found { commit }) = bisect_result(state)
        {
            self.load_bisect_pull_requests(commit, cx);
        }
    }

    fn load_possible_bisect_commits(
        &mut self,
        query: PossibleBisectQuery,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let path = self.path.clone();
        let loading = self.runtime.read_operation(
            path,
            ReadOperation::PossibleBisectCommits {
                bad: query.bad,
                good: query.good,
                skipped: query.skipped,
                first_parent: query.first_parent,
                paths: query.paths,
            },
            ReadResult::into_possible_bisect_commits,
        );
        self.spawn_restore(loading, cx, move |view, outcome, cx| {
            if let Some(error) = view.bisect.possible_range.resolve(generation, outcome) {
                view.report_command_error(copy::BISECT_POSSIBLE_FAILED, &error, cx);
            }
            view.refresh_bisect_marks();
            cx.notify();
        });
    }

    fn bisect_commit_ref(&self, sha: &str) -> Option<BisectCommitRef<'_>> {
        let (node, date) = self.graph.detail(sha)?;
        Some(BisectCommitRef {
            oid: node.sha.as_str(),
            subject: node.summary.as_str(),
            author: node.author.name.as_str(),
            date,
        })
    }

    fn bisect_busy(&self, cx: &App) -> bool {
        self.bisect.running
            || self.bisect.forced_stop && self.jobs.read(cx).holds_any(&[copy::JOB_BISECT_STOP])
    }

    pub(super) fn bisect_bar_view(&self, cx: &App) -> Option<BisectBarView<'_>> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        if data.operation().is_some() {
            return None;
        }
        let (state, more) = self.primary_bisect_state()?;
        let shown = match &state.phase {
            BisectPhase::Found { commit } => Some(commit.as_str()),
            BisectPhase::Testing | BisectPhase::NeedsGood | BisectPhase::NeedsBad => {
                state.current.as_deref()
            }
            _ => None,
        };
        let current = shown.and_then(|sha| self.bisect_commit_ref(sha));
        Some(bisect_bar(state, current, more, self.bisect_busy(cx)))
    }

    fn bisect_bar_handler(&self, cx: &mut Context<Self>) -> ActionHandler<BisectBarAction> {
        Self::bind(&cx.entity(), Self::bisect_bar_action)
    }

    pub(super) fn bisect_item(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<(SharedString, Vec<StateAction>)> {
        let handler = self.bisect_bar_handler(cx);
        let view = self.bisect_bar_view(cx)?;
        Some(bisect_state_actions(&view, &handler))
    }

    fn bisect_bar_action(&mut self, action: BisectBarAction, cx: &mut Context<Self>) {
        let Some((state, _)) = self.primary_bisect_state() else {
            return;
        };
        let worktree_path = state.worktree_path.clone();
        let current = state.current.clone();
        let shown = match &state.phase {
            BisectPhase::Found { commit } => Some(commit.clone()),
            _ => state.current.clone(),
        };
        match action {
            BisectBarAction::Good
            | BisectBarAction::Bad
            | BisectBarAction::Skip
            | BisectBarAction::Next
            | BisectBarAction::TakeBack => {
                let Some(expected_commit_oid) = current else {
                    return;
                };
                let verdict = match action {
                    BisectBarAction::Good => BisectVerdict::Good,
                    BisectBarAction::Bad => BisectVerdict::Bad,
                    BisectBarAction::Skip => BisectVerdict::Skip,
                    BisectBarAction::TakeBack => BisectVerdict::TakeBack,
                    _ => BisectVerdict::Next,
                };
                self.step_bisect(worktree_path, expected_commit_oid, verdict, cx);
            }
            BisectBarAction::Reveal => {
                if let Some(sha) = shown {
                    self.reveal_commit(&sha, cx);
                }
            }
            BisectBarAction::OpenWorktree => {
                cx.emit(RepositoryEvent::Open(PathBuf::from(worktree_path)));
            }
            BisectBarAction::ViewResult => {
                self.bisect.open_result();
                self.bisect_result_modal.open();
                cx.notify();
            }
            BisectBarAction::Stop => self.begin_bisect_stop(worktree_path, cx),
            BisectBarAction::Automatic => self.open_bisect_run(worktree_path, cx),
        }
    }

    fn step_bisect(
        &mut self,
        worktree_path: String,
        expected_commit_oid: String,
        verdict: BisectVerdict,
        cx: &mut Context<Self>,
    ) {
        let path = self.path.clone();
        let future = self.runtime.mutation_operation(
            path,
            MutationOperation::StepBisect { worktree_path, expected_commit_oid, verdict },
            MutationResult::into_step_bisect,
        );
        self.bisect.running = true;
        self.spawn_tracked(copy::JOB_BISECT_STEP, future, cx, |view, outcome, cx| {
            view.bisect.running = false;
            match outcome {
                Ok(_) => view.reload(cx),
                Err(error) => view.report_operation_error(copy::BISECT_STEP_FAILED, &error, cx),
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn open_bisect_preview(
        &mut self,
        good: String,
        bad: String,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        self.history_menu_open = false;
        self.bisect.preview.open_with(good, bad);
        self.bisect_preview_modal.open();
        self.load_bisect_preview(cx);
        cx.notify();
    }

    pub(super) fn open_bisect_from_history(&mut self, cx: &mut Context<Self>) {
        match self.compare_order() {
            Some((good, bad)) => self.open_bisect_preview(good, bad, cx),
            None => self.open_bisect_preview(String::new(), String::new(), cx),
        }
    }

    fn load_bisect_preview(&mut self, cx: &mut Context<Self>) {
        let generation = self.bisect.begin_preview();
        let Some(request) = self.bisect.preview.request() else {
            return;
        };
        let path = self.path.clone();
        let loading = self.runtime.read_operation(
            path,
            ReadOperation::PreviewBisect { request },
            ReadResult::into_preview_bisect,
        );
        self.spawn_restore(loading, cx, move |view, outcome, cx| {
            let preview = match outcome {
                Ok(preview) => Ok(preview),
                Err(error) => Err(error.to_string()),
            };
            view.bisect.resolve_preview(generation, preview);
            cx.notify();
        });
    }

    pub(super) fn bisect_preview_action(
        &mut self,
        action: BisectPreviewAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            BisectPreviewAction::Good(value) => self.bisect.preview.good = value,
            BisectPreviewAction::Bad(value) => self.bisect.preview.bad = value,
            BisectPreviewAction::Swap => {
                std::mem::swap(&mut self.bisect.preview.good, &mut self.bisect.preview.bad)
            }
            BisectPreviewAction::ToggleFirstParent => {
                self.bisect.preview.first_parent = !self.bisect.preview.first_parent
            }
            BisectPreviewAction::Paths(value) => self.bisect.preview.paths = value,
            BisectPreviewAction::Cancel => {
                self.bisect.preview.close();
                cx.notify();
                return;
            }
            BisectPreviewAction::Start => {
                self.start_bisect(cx);
                return;
            }
        }
        self.load_bisect_preview(cx);
        cx.notify();
    }

    fn start_bisect(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.bisect.preview.request() else {
            return;
        };
        self.bisect.preview.starting = true;
        let path = self.path.clone();
        let future = self.runtime.mutation_operation(
            path,
            MutationOperation::StartBisect { request },
            MutationResult::into_start_bisect,
        );
        self.spawn_tracked(copy::JOB_BISECT_START, future, cx, |view, outcome, cx| {
            view.bisect.preview.starting = false;
            match outcome {
                Ok(_) => {
                    view.bisect.preview.close();
                    view.reload(cx);
                }
                Err(error) => view.report_operation_error(copy::BISECT_START_FAILED, &error, cx),
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn bisect_preview_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.bisect.preview.open {
            return None;
        }
        let entity = cx.entity();
        let handler: ActionHandler<BisectPreviewAction> = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.bisect_preview_action(action, cx))
        });
        Some(crate::organisms::bisect_preview_modal(
            &self.bisect.preview,
            &self.bisect_preview_modal.focus,
            &handler,
        ))
    }

    fn begin_bisect_stop(&mut self, worktree_path: String, cx: &mut Context<Self>) {
        self.bisect.begin_stop(worktree_path);
        self.bisect_stop_modal.open();
        cx.notify();
    }

    pub(super) fn bisect_stop_confirm(&mut self, cx: &mut Context<Self>) {
        if self.bisect_busy(cx) {
            return;
        }
        let Some(worktree_path) = self.bisect.stop_target.clone() else {
            return;
        };
        match self.bisect.stop_stage {
            Some(BisectStopStage::Confirm) => self.attempt_bisect_stop(worktree_path, false, cx),
            Some(BisectStopStage::Dirty { .. }) => {
                self.attempt_bisect_stop(worktree_path, true, cx)
            }
            None => {}
        }
    }

    pub(super) fn bisect_stop_cancel(&mut self, cx: &mut Context<Self>) {
        self.bisect.cancel_stop();
        cx.notify();
    }

    fn attempt_bisect_stop(&mut self, worktree_path: String, force: bool, cx: &mut Context<Self>) {
        cx.notify();
        if force {
            self.bisect.cancel_stop();
            self.bisect.forced_stop = true;
            self.spawn_plan(
                OperationPlan {
                    operations: vec![MutationOperation::StopBisect {
                        worktree_path,
                        force: true,
                        confirm_without_backup: false,
                        confirmed_unsaved_paths: Vec::new(),
                    }],
                    job: copy::JOB_BISECT_STOP,
                    failure: copy::BISECT_STOP_FAILED,
                },
                cx,
            );
            return;
        }
        let path = self.path.clone();
        let future = self.runtime.mutation_operation(
            path,
            MutationOperation::StopBisect {
                worktree_path,
                force: false,
                confirm_without_backup: false,
                confirmed_unsaved_paths: Vec::new(),
            },
            MutationResult::into_stop_bisect,
        );
        self.bisect.running = true;
        self.spawn_tracked(copy::JOB_BISECT_STOP, future, cx, |view, outcome, cx| {
            view.bisect.running = false;
            match outcome {
                Ok(removed) => {
                    view.bisect.cancel_stop();
                    let line = match removed {
                        Some(_) => copy::BISECT_STOPPED_WORKTREE_REMOVED,
                        None => copy::BISECT_STOPPED,
                    };
                    view.announce(line, cx);
                    view.reload(cx);
                }
                Err(Error::WorktreeRemoveDirtyCounts { modified, untracked, .. }) => {
                    view.bisect.stop_stage = Some(BisectStopStage::Dirty { modified, untracked });
                }
                Err(error) => {
                    view.bisect.cancel_stop();
                    view.report_operation_error(copy::BISECT_STOP_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    pub(super) fn bisect_stop_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stage = self.bisect.stop_stage?;
        let worktree_path = self.bisect.stop_target.clone()?;
        let origin = self
            .bisect_states()
            .iter()
            .find(|state| state.worktree_path == worktree_path)
            .map(|state| state.origin);
        let (title, warning, confirm_label, subject) = match stage {
            BisectStopStage::Confirm => {
                let warning = match origin {
                    Some(BisectOrigin::Other | BisectOrigin::Unknown) => {
                        copy::BISECT_STOP_CONFIRM_WARNING_OTHER
                    }
                    _ => copy::BISECT_STOP_CONFIRM_WARNING,
                };
                (copy::BISECT_STOP_CONFIRM_TITLE, warning, copy::BISECT_STOP_CONFIRM, worktree_path)
            }
            BisectStopStage::Dirty { modified, untracked } => (
                copy::BISECT_STOP_DIRTY_TITLE,
                copy::BISECT_STOP_DIRTY_WARNING,
                copy::BISECT_STOP_DIRTY_CONFIRM,
                copy::bisect_stop_dirty_subject(modified, untracked),
            ),
        };
        let entity = cx.entity();
        let confirm = entity.clone();
        let cancel = entity;
        let panel = discard_confirmation(
            BISECT_STOP_CONFIRMATION,
            title,
            &subject,
            warning,
            confirm_label,
            Box::new(move |_, _, cx| confirm.update(cx, |view, cx| view.bisect_stop_confirm(cx))),
            Box::new(move |_, _, cx| cancel.update(cx, |view, cx| view.bisect_stop_cancel(cx))),
        );
        Some(guarded_destructive_overlay(
            panel,
            &self.bisect_stop_modal.focus,
            cx,
            |view, _, cx| view.bisect_stop_cancel(cx),
        ))
    }

    pub(super) fn bisect_result_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.bisect.result_open {
            return None;
        }
        let (state, _) = self.primary_bisect_state()?;
        let result = bisect_result(state)?;
        let result_commit = match &result {
            BisectResultView::Found { commit } => self.bisect_commit_ref(commit),
            BisectResultView::Ambiguous { .. } | BisectResultView::FixedSince { .. } => None,
        };
        let entity = cx.entity();
        let handler: ActionHandler<BisectResultAction> = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.bisect_result_action(action, cx))
        });
        Some(crate::organisms::bisect_result_modal(
            &crate::organisms::BisectResultProps {
                marks: &state.marks,
                result: &result,
                result_commit,
                commit_name: &|sha: &str| match self.bisect_commit_ref(sha) {
                    Some(commit) => {
                        copy::bisect_bar_commit_line(&short_oid(commit.oid), commit.subject)
                    }
                    None => short_oid(sha),
                },
                pull_requests: self.bisect.pull_requests.as_ref(),
                revert_target: self.bisect.revert_target(&result),
                revert_confirm: self
                    .bisect
                    .revert_confirm
                    .as_ref()
                    .map(|(sha, (_, branch))| (sha.as_str(), branch.as_deref())),
                tested_scroll: &self.bisect_tested_scroll,
                candidate_scroll: &self.bisect_result_modal.scroll,
                focus: &self.bisect_result_modal.focus,
            },
            &handler,
        ))
    }

    fn bisect_result_action(&mut self, action: BisectResultAction, cx: &mut Context<Self>) {
        match action {
            BisectResultAction::Close => self.bisect.close_result(),
            BisectResultAction::Open(sha) => {
                self.bisect.close_result();
                self.reveal_commit(&sha, cx);
                return;
            }
            BisectResultAction::ChooseCandidate(sha) => self.bisect.choose_candidate(sha),
            BisectResultAction::CopyReport => {
                self.copy_bisect_report(cx);
                return;
            }
            BisectResultAction::RetryPullRequests => {
                if let Some((state, _)) = self.primary_bisect_state()
                    && let Some(BisectResultView::Found { commit }) = bisect_result(state)
                {
                    self.retry_bisect_pull_requests(commit, cx);
                }
                return;
            }
            BisectResultAction::Stop => {
                if let Some((state, _)) = self.primary_bisect_state() {
                    let worktree_path = state.worktree_path.clone();
                    self.begin_bisect_stop(worktree_path, cx);
                }
                return;
            }
            BisectResultAction::Revert(sha) => {
                self.begin_bisect_revert(sha, cx);
                return;
            }
            BisectResultAction::ConfirmRevert => {
                self.bisect_revert_confirm(cx);
                return;
            }
            BisectResultAction::CancelRevert => {
                self.bisect_revert_cancel(cx);
                return;
            }
        }
        cx.notify();
    }

    fn begin_bisect_revert(&mut self, sha: String, cx: &mut Context<Self>) {
        let parents = self.graph.detail(&sha).map(|(node, _)| node.parents.len());
        match parents {
            Some(0) => self.warn(OperationRefusal::RootCommit.line(), None, cx),
            Some(1) => {
                let RepositoryState::Ready(data) = &self.state else {
                    return;
                };
                let head = (data.head_oid(&self.path), data.current_branch().map(str::to_owned));
                self.bisect.revert_confirm = Some((sha, head));
                cx.notify();
            }
            Some(_) => self.warn(OperationRefusal::ActionUnsupported.line(), None, cx),
            None => self.warn(copy::REFUSAL_COMMIT_UNKNOWN, None, cx),
        }
    }

    pub(super) fn bisect_revert_confirm(&mut self, cx: &mut Context<Self>) {
        let Some((sha, head)) = self.bisect.revert_confirm.take() else {
            return;
        };
        self.bisect.close_result();
        self.spawn_plan(
            OperationPlan {
                operations: vec![MutationOperation::RevertCommit {
                    request: RevertRequest { commit_oid: sha, mainline_parent_index: None },
                    expected_head: Some(head),
                }],
                job: copy::JOB_CONTEXT_REVERT,
                failure: copy::REVERT_FAILED,
            },
            cx,
        );
    }

    pub(super) fn bisect_revert_cancel(&mut self, cx: &mut Context<Self>) {
        self.bisect.revert_confirm = None;
        cx.notify();
    }

    fn copy_bisect_report(&mut self, cx: &mut Context<Self>) {
        let Some((state, _)) = self.primary_bisect_state() else {
            return;
        };
        let Some(result) = bisect_result(state) else {
            return;
        };
        let first_bad = match &result {
            BisectResultView::Found { commit } => commit.clone(),
            BisectResultView::Ambiguous { candidates } => candidates.join(", "),
            BisectResultView::FixedSince { merge_base } => merge_base.clone(),
        };
        let tested: Vec<(String, &'static str)> = state
            .marks
            .iter()
            .map(|mark| (mark.commit_oid.clone(), bisect_verdict_label(mark.verdict)))
            .collect();
        let (Some(good), Some(bad)) = (state.good.first(), state.bad.first()) else {
            self.warn(copy::REFUSAL_COMMIT_UNKNOWN, None, cx);
            return;
        };
        let report = copy::bisect_report(good, bad, &first_bad, &tested);
        cx.write_to_clipboard(ClipboardItem::new_string(report));
        self.announce(copy::BISECT_RESULT_COPIED, cx);
        cx.notify();
    }

    pub(super) fn load_bisect_pull_requests(&mut self, commit_oid: String, cx: &mut Context<Self>) {
        let Some(generation) = self.bisect.begin_pull_request_lookup(&commit_oid) else {
            return;
        };
        self.spawn_pull_request_lookup(commit_oid, generation, cx);
    }

    fn retry_bisect_pull_requests(&mut self, commit_oid: String, cx: &mut Context<Self>) {
        let generation = self.bisect.retry_pull_request_lookup();
        self.spawn_pull_request_lookup(commit_oid, generation, cx);
    }

    fn spawn_pull_request_lookup(
        &mut self,
        commit_oid: String,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let path = self.path.clone();
        let lookup = self.runtime.commit_pull_requests(path, commit_oid.clone());
        self.spawn_restore(lookup, cx, move |view, outcome, cx| {
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(_) => CommitPullRequestsOutcome::Failed,
            };
            view.bisect.resolve_pull_requests(generation, &commit_oid, outcome);
            cx.notify();
        });
    }

    pub(super) fn open_bisect_run(&mut self, worktree_path: String, cx: &mut Context<Self>) {
        if self.bisect.run.is_active() {
            return;
        }
        let generation = self.bisect.run.open(worktree_path);
        self.bisect_run_modal.open();
        self.resolve_bisect_run_access(generation, cx);
        cx.notify();
    }

    fn resolve_bisect_run_access(&mut self, generation: u64, cx: &mut Context<Self>) {
        let path = self.path.clone();
        if crate::runtime::is_remote_path(&path) {
            self.bisect.run.resolve_access(generation, Err(copy::BISECT_RUN_NOT_ALLOWED_REMOTE));
            cx.notify();
            return;
        }
        let loading = self.runtime.repository_agent_choice(path);
        self.spawn_restore(loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(choice) => {
                    view.bisect.run.resolve_access(generation, Ok(choice));
                }
                Err(error) => {
                    if view
                        .bisect
                        .run
                        .resolve_access(generation, Err(copy::BISECT_RUN_ACCESS_FAILED))
                    {
                        view.bisect.run.close();
                        view.report_operation_error(copy::BISECT_RUN_ACCESS_FAILED, &error, cx);
                    }
                }
            }
            cx.notify();
        });
    }

    fn bisect_run_handler(&self, cx: &mut Context<Self>) -> ActionHandler<BisectRunAction> {
        Self::bind(&cx.entity(), Self::bisect_run_action)
    }

    pub(super) fn bisect_run_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.bisect.run.is_open() {
            return None;
        }
        let handler = self.bisect_run_handler(cx);
        Some(crate::organisms::bisect_run_modal(
            &self.bisect.run,
            &self.bisect_run_modal.focus,
            &handler,
        ))
    }

    fn bisect_run_action(&mut self, action: BisectRunAction, cx: &mut Context<Self>) {
        match action {
            BisectRunAction::PickAccess(choice) => self.bisect.run.pick_access(choice),
            BisectRunAction::ConfirmAccess => {
                self.save_bisect_run_access(cx);
                return;
            }
            BisectRunAction::SetCommand(value) => self.bisect.run.set_command(value),
            BisectRunAction::SetTimeoutSecs(value) => self.bisect.run.set_timeout_secs_text(value),
            BisectRunAction::Start => {
                if matches!(self.bisect.run.stage(), Some(BisectRunStage::Ready(_))) {
                    self.start_bisect_run(cx);
                }
                return;
            }
            BisectRunAction::Stop => self.bisect.run.request_stop(),
            BisectRunAction::Back => self.bisect.run.back_to_form(),
            BisectRunAction::ConfirmPause => {
                self.confirm_bisect_run_pause(cx);
                return;
            }
            BisectRunAction::Dismiss => {
                if self.bisect.run.is_active() {
                    self.bisect.run.request_stop();
                } else {
                    self.bisect.run.close();
                }
            }
        }
        cx.notify();
    }

    fn save_bisect_run_access(&mut self, cx: &mut Context<Self>) {
        let Some((choice, generation)) = self.bisect.run.begin_access_save() else {
            return;
        };
        let path = self.path.clone();
        let future = self.runtime.set_repository_agent_choice(path, choice);
        cx.notify();
        self.spawn_tracked(copy::JOB_SAVING_AGENT_ACCESS, future, cx, move |view, outcome, cx| {
            match outcome {
                Ok(()) if view.bisect.run.awaits(generation) => {
                    view.resolve_bisect_run_access(generation, cx);
                }
                Ok(()) => {}
                Err(error) => {
                    if view.bisect.run.awaits(generation) {
                        view.bisect.run.ask_access_again();
                    }
                    view.report_operation_error(copy::BISECT_RUN_ACCESS_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
    }

    fn start_bisect_run(&mut self, cx: &mut Context<Self>) {
        let Some(command) = self.bisect.run.command().map(str::to_owned) else {
            return;
        };
        let Some(timeout_secs) = self.bisect.run.timeout_secs() else {
            return;
        };
        let Some(state) = self.bisect.run.state_for_run(self.bisect_states()).cloned() else {
            self.bisect.run.close();
            self.warn(copy::BISECT_RUN_GONE, None, cx);
            cx.notify();
            return;
        };
        let Some(location) = self.bisect.run.location() else {
            self.bisect.run.close();
            self.warn(copy::BISECT_RUN_ACCESS_FAILED, None, cx);
            cx.notify();
            return;
        };
        let path = self.path.clone();
        let (sender, progress) = tokio::sync::mpsc::unbounded_channel();
        let (cancel, future) =
            self.runtime.run_bisect_automatic(path, state, location, command, timeout_secs, sender);
        self.bisect.run.begin_running(cancel);
        let progress = self.follow_bisect_run_progress(progress, cx);
        let completion = async move {
            let outcome = future.await;
            progress.await;
            outcome
        };
        self.spawn_tracked(copy::JOB_BISECT_RUN, completion, cx, |view, outcome, cx| {
            view.finish_bisect_run(outcome, cx);
        });
        cx.notify();
    }

    fn follow_bisect_run_progress(
        &mut self,
        mut progress: tokio::sync::mpsc::UnboundedReceiver<BisectRunEvent>,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(event) = progress.recv().await {
                let Some(view) = this.upgrade() else {
                    return;
                };
                view.update(cx, |view, cx| {
                    match event {
                        BisectRunEvent::StepStarted { commit_oid, steps_left } => {
                            view.bisect.run.apply_progress(Some(commit_oid), steps_left)
                        }
                        BisectRunEvent::StepFinished { output_excerpt } => {
                            view.bisect.run.record_step_finished(&output_excerpt)
                        }
                    }
                    cx.notify();
                });
            }
        })
    }

    fn confirm_bisect_run_pause(&mut self, cx: &mut Context<Self>) {
        let Some((commit_oid, generation)) = self.bisect.run.begin_continue() else {
            return;
        };
        let path = self.path.clone();
        let future = self.runtime.confirm_fork_run(path, commit_oid);
        cx.notify();
        self.spawn_tracked(copy::JOB_BISECT_RUN, future, cx, move |view, outcome, cx| {
            match outcome {
                Ok(()) if view.bisect.run.awaits(generation) => {
                    view.start_bisect_run(cx);
                    return;
                }
                Ok(()) => {}
                Err(error) => {
                    if view.bisect.run.awaits(generation) {
                        view.bisect.run.close();
                    }
                    view.report_operation_error(copy::BISECT_RUN_START_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    fn finish_bisect_run(&mut self, outcome: Result<BisectRunEnd>, cx: &mut Context<Self>) {
        match outcome {
            Ok(BisectRunEnd::Finished(_)) => {
                self.bisect.run.close();
                self.bisect.open_result();
                self.bisect_result_modal.open();
            }
            Ok(BisectRunEnd::Paused { state, commit_oid }) => {
                self.bisect.run.pause(state, commit_oid);
            }
            Ok(BisectRunEnd::Cancelled(_)) => {
                self.bisect.run.close();
                self.announce(copy::BISECT_RUN_CANCELLED, cx);
            }
            Ok(BisectRunEnd::Stopped { state, reason, output_excerpt }) => {
                let line = copy::bisect_run_stopped_line(&reason.message());
                self.bisect.run.stopped(state, line, output_excerpt);
            }
            Err(error) => {
                self.bisect.run.close();
                self.report_operation_error(copy::BISECT_RUN_START_FAILED, &error, cx);
            }
        }
        self.reload(cx);
        cx.notify();
    }
}
