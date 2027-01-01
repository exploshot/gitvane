use crate::clipboard::copy_to_clipboard;
use crate::jobs::{JobTracking, is_user_cancelled, spawn_tracked_with};
use crate::views::bind;
use gitvane_core::remote_routing::is_outcome_unknown;
use gpui::App;
use shared_types::commit_suggestion::CommitSuggestionHintKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use texts::Caption;

use super::*;
use crate::element_ids::{KEY_A, KEY_C};
use crate::model::{DiscardSaveRequired, OperationKind, RangeKey, WorkingRow};
use crate::molecules::blocked_hunk_action;

pub(super) fn commit_moment() -> CommitMoment {
    let now = chrono::Local::now();
    CommitMoment {
        timestamp: now.timestamp(),
        offset_minutes: now.offset().local_minus_utc() / SECONDS_PER_MINUTE,
    }
}

impl RepositoryView {
    pub(crate) fn load_identity(&mut self, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::Identity) {
            return;
        }
        let loading = self.runtime.commit_identity(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Identity,
            copy::JOB_LOADING_IDENTITY,
            loading,
            cx,
            move |view, outcome, cx| view.apply_identity(outcome, cx),
        );
    }

    fn apply_identity(&mut self, outcome: Result<Option<CommitIdentity>>, cx: &mut Context<Self>) {
        match outcome {
            Ok(identity) => {
                self.identity_absent = identity.is_none();
                self.identity = identity;
            }
            Err(error) => push_failure(&self.messages, copy::IDENTITY_LOAD_FAILED, &error, cx),
        }
    }

    pub(super) fn load_commit_prefix(&mut self, cx: &mut Context<Self>) {
        let generation = self.insight_loads.begin();
        let message =
            Some(self.composer.commit_summary().trim().to_owned()).filter(|text| !text.is_empty());
        let delay =
            if message.is_some() { theme::MESSAGE_INSIGHTS_DEBOUNCE } else { Duration::ZERO };
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.read_commit_prefix(generation, message, cx));
            }
        })
        .detach();
    }

    fn read_commit_prefix(
        &mut self,
        generation: u64,
        message: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.insight_loads.admits(generation) {
            return;
        }
        let loading = self.runtime.message_insights(self.path.clone(), message);
        self.spawn_single_flight(
            LoadKind::MessageInsights,
            copy::JOB_LOADING_MESSAGE_INSIGHTS,
            loading,
            cx,
            move |view, outcome, cx| view.apply_commit_prefix(generation, outcome, cx),
        );
    }

    fn apply_commit_prefix(
        &mut self,
        generation: u64,
        outcome: Result<MessageInsights>,
        cx: &mut Context<Self>,
    ) {
        if !self.insight_loads.admits(generation) {
            return;
        }
        self.commit_prefix = None;
        match outcome {
            Ok(insights) => {
                self.commit_prefix = commit_prefix(&insights);
                self.sync_notices(
                    MESSAGE_INSIGHTS_NOTICE_GROUP,
                    MessageKind::MessageInsightsNotice,
                    &message_notices(&insights),
                    cx,
                );
            }
            Err(error) => {
                self.sync_notices(
                    MESSAGE_INSIGHTS_NOTICE_GROUP,
                    MessageKind::MessageInsightsNotice,
                    &[],
                    cx,
                );
                self.report_operation_error(copy::MESSAGE_INSIGHTS_FAILED, &error, cx);
            }
        }
        cx.notify();
    }

    fn apply_suggestion(&mut self, cx: &mut Context<Self>) {
        if let Some(prefix) = &self.commit_prefix {
            self.composer.apply_prefix(prefix);
            self.composer_focus = Some(ComposerField::Summary);
            cx.notify();
        }
    }

    pub(super) fn select_working(&mut self, index: usize, cx: &mut Context<Self>) {
        self.show_working(index, WorkingTreeModel::select, cx);
    }

    fn extend_working(&mut self, index: usize, cx: &mut Context<Self>) {
        self.show_working(index, WorkingTreeModel::extend, cx);
    }

    fn show_working(
        &mut self,
        index: usize,
        choose: fn(&mut WorkingTreeModel, usize) -> Option<&WorkingRow>,
        cx: &mut Context<Self>,
    ) {
        if !self.release_source(cx) {
            return;
        }
        let Some(row) = choose(self.shown_mut(), index) else {
            return;
        };
        let side = row.group;
        let path = row.entry.path.clone();
        self.supersede_reveal();
        self.open_diff(cx);
        self.pending_file = Some(path);
        self.clear_selection();
        self.load_working_diff(side, cx);
        self.select_dependency_file();
        cx.notify();
    }

    fn reveal_working(&mut self, index: usize) {
        if self.shown().is_selected(index)
            && let Some(position) = self.shown().list_position(index)
        {
            reveal_row(&self.working_scroll, position, theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
        }
    }

    fn working_selection_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        if let Some(RangeKey::Extend(movement)) = RangeKey::of(keystroke) {
            if let Some(index) = self.shown().move_target(movement) {
                self.extend_working(index, cx);
                self.reveal_working(index);
            }
            return true;
        }
        let modifiers = &keystroke.modifiers;
        if !modifiers.secondary(cx) || modifiers.shift || modifiers.alt {
            return false;
        }
        match keystroke.key.as_str() {
            KEY_A => {
                self.shown_mut().mark_all();
                self.history_scopes.working.update(cx, |_, working| working.notify());
                cx.notify();
            }
            KEY_C => {
                let selected = self.shown().selection_paths();
                let paths = selected.join("\n");
                if !paths.is_empty() {
                    let line =
                        if selected.len() > 1 { copy::COPIED_PATHS } else { copy::COPIED_PATH };
                    copy_to_clipboard(paths, line, cx);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn working_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.working_selection_key(&event.keystroke, cx) {
            cx.stop_propagation();
            return;
        }
        let Some(PullRequestKey::Move(movement)) = self.working_keys.resolve(&event.keystroke)
        else {
            return;
        };
        if let Some(index) = self.shown().move_target(movement) {
            self.select_working(index, cx);
            self.reveal_working(index);
            cx.stop_propagation();
        }
    }

    fn enter_working_side(&mut self, side: WorkingGroup) {
        self.working_side = Some(side);
        self.pending_discard = None;
        self.source.close_unless_dirty();
        match side {
            WorkingGroup::Unstaged | WorkingGroup::Untracked => {
                self.dependencies_mut(DiffSlot::History).set_working()
            }
            WorkingGroup::Staged | WorkingGroup::Conflicted => {
                self.dependencies_mut(DiffSlot::History).clear()
            }
        }
    }

    pub(super) fn scoped_working_diff(&self, side: WorkingGroup) -> DiffReading {
        let selected = self.shown().selected_path().or_else(|| self.diff.focused_path());
        self.scoped_diff(self.shown_path(), side.diff_target(), selected.map(str::to_owned))
    }

    pub(super) fn scoped_diff(
        &self,
        path: PathBuf,
        target: DiffTarget,
        file: Option<String>,
    ) -> DiffReading {
        let live = matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead);
        let ignore_whitespace = self.diff.ignore_whitespace() && !live;
        let read = diff_read(self.diff.scope(), file);
        DiffReading::new(path, |path| {
            self.runtime.scoped_diff(path, target, read, ignore_whitespace)
        })
    }

    pub fn set_diff_scope(&mut self, scope: DiffScope, cx: &mut Context<Self>) {
        if self.diff.scope() != scope {
            self.diff.set_scope(scope);
            self.review_diff.set_scope(scope);
            self.local_review.select_file(self.review_diff.focused());
            self.reload_open_diff(cx);
        }
    }

    pub(super) fn reload_open_diff(&mut self, cx: &mut Context<Self>) {
        if self.range_files().is_some() {
            if let Some(index) = self.compare_file {
                self.select_compare_file(index, cx);
            }
        } else if self.diff.reloads_in_place() {
            if let Some(side) = self.working_side {
                self.refresh_working_diff(side, cx);
            }
        } else if !self.comparing()
            && let Some((path, _)) = self.revision_file()
        {
            self.load_commit_file(path, cx);
        }
    }

    pub(super) fn load_working_diff(&mut self, side: WorkingGroup, cx: &mut Context<Self>) {
        self.enter_working_side(side);
        let generation = self.diff.begin(copy::WORKING_DIFF_SUBJECT.as_str());
        self.diff_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let reading = self.scoped_working_diff(side);
        self.diff.bind_checkout(reading.checkout);
        self.spawn_single_flight(
            LoadKind::Diff { review: false },
            copy::JOB_LOADING_WORKING_DIFF,
            reading.files,
            cx,
            move |view, outcome, cx| view.apply_diff(generation, outcome, DiffSlot::History, cx),
        );
    }

    fn mark_working(&mut self, index: usize, cx: &mut Context<Self>) {
        self.shown_mut().mark(index);
        self.history_scopes.working.update(cx, |_, working| working.notify());
        cx.notify();
    }

    pub(super) fn toggle_working(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(plan) = self.shown_mut().toggle(index) {
            self.run_mutation(plan, None, cx);
        }
    }

    fn bulk_working(&mut self, group: WorkingGroup, cx: &mut Context<Self>) {
        if let Some(plan) = self.shown_mut().bulk(group) {
            self.run_mutation(plan, None, cx);
        }
    }

    pub(super) fn release_source(&mut self, cx: &mut Context<Self>) -> bool {
        let released = self.source.close_unless_dirty();
        if !released {
            push_note(&self.messages, copy::SOURCE_UNSAVED_EDIT, None, cx);
        }
        released
    }

    pub(super) fn run_mutation(
        &mut self,
        plan: WorkingMutation,
        action: Option<ComposerAction>,
        cx: &mut Context<Self>,
    ) {
        if !self.release_source(cx) {
            return;
        }
        if let Some(plan) = self.shown_mut().start(plan, action.is_some()) {
            self.spawn_mutation(plan, action, cx);
        }
    }

    fn spawn_mutation(
        &mut self,
        plan: WorkingMutation,
        action: Option<ComposerAction>,
        cx: &mut Context<Self>,
    ) {
        let WorkingMutation { job, failure, operations, follow } = plan;
        if let Some((group, _)) = &follow
            && self.working_side.is_some_and(|current| current != *group)
        {
            self.enter_working_side(*group);
        }
        let target = self.working_target();
        let path = self.shown_path();
        let retry_operations = operations.clone();
        let before = self.rewritten_from(&path, &operations);
        let mut tracking = JobTracking::finished();
        let running = match action {
            Some(_) => {
                let stop = Arc::new(AtomicBool::new(false));
                self.commit_stop = Some(Arc::clone(&stop));
                if workers::remote_endpoint(&path).is_none() {
                    let asked = Arc::clone(&stop);
                    let cancel = move |_: u64, _: &mut App| asked.store(true, Ordering::Release);
                    tracking.canceller = Some(Rc::new(cancel));
                }
                self.runtime.mutate_all_stoppable(path.clone(), operations, stop)
            }
            None => self.runtime.mutate_all(path.clone(), operations),
        };
        let (drafts, committed) = (Rc::clone(&self.drafts), action.map(|_| path.clone()));
        let (message, sent) = (self.composer.message(), self.composer.stored_draft());
        let committed_message = message.clone();
        let running = async move {
            let outcome = running.await;
            if outcome.is_ok()
                && let Some(committed) = committed
            {
                drafts.borrow_mut().note_committed(&committed, &committed_message, sent);
            }
            outcome
        };
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        spawn_tracked_with(
            jobs,
            messages,
            Some(job),
            tracking,
            running,
            cx,
            move |view, outcome, cx| {
                let stopped = action.is_some()
                    && view.commit_stop.take().is_some_and(|stop| stop.load(Ordering::Acquire));
                view.load_undo_steps(cx);
                let current = target == WorkingTarget::Current || view.inspects(&path);
                if current {
                    view.working_model_mut(target).finish();
                }
                match outcome {
                    Ok(results) => {
                        view.report_stage_warnings(&results, cx);
                        for result in &results {
                            if let MutationResult::CreateSplitCommits(outcome) = result {
                                view.report_split(&path, outcome, cx);
                                view.reload(cx);
                            }
                        }
                        if let Some(capture) = discard_capture(&results) {
                            view.announce_discard(
                                discard_summary(&retry_operations).text(),
                                &capture,
                                path.clone(),
                                cx,
                            );
                        }
                        let mut action = action;
                        if stopped {
                            let line = copy::COMMIT_MADE_BEFORE_CANCEL;
                            push_note(&view.messages, line, None, cx);
                            action = Some(ComposerAction::Commit);
                        }
                        view.finish_mutation(action, &message, path, cx);
                        view.announce_branches_above(before, cx);
                    }
                    Err(error) if is_outcome_unknown(&error) => {
                        let unknown = match action {
                            Some(_) => copy::outcome_unknown,
                            None => {
                                view.refresh_working(cx);
                                copy::outcome_unknown_files
                            }
                        };
                        let line = ::texts::Label::sentence(move || unknown(job.as_str()));
                        view.warn(line, Some(error.to_string()), cx);
                    }
                    Err(error) if is_user_cancelled(&error) => view.refresh_working(cx),
                    Err(error) => {
                        let prompt = save_required_mutation(
                            &error,
                            job,
                            failure,
                            &retry_operations,
                            follow,
                            path.clone(),
                        );
                        let prompt = prompt.map(|prompt| DiscardSaveRequired { action, ..prompt });
                        match (current || action.is_some(), prompt) {
                            (true, Some(prompt)) if view.discard_prompt.is_none() => {
                                view.open_discard_prompt(prompt, cx)
                            }
                            (true, _) => view.fail_mutation(failure, action, error, cx),
                            (false, Some(_)) => view.fail_mutation(failure, action, error, cx),
                            (false, None) => {}
                        }
                    }
                }
            },
        );
    }

    fn report_stage_warnings(&mut self, results: &[MutationResult], cx: &mut Context<Self>) {
        let lines: Vec<String> = results
            .iter()
            .filter_map(|result| match result {
                MutationResult::StagePathspec(outcome) => Some(&outcome.warnings),
                _ => None,
            })
            .flatten()
            .map(|warning| match warning {
                StagePathspecWarning::EmbeddedRepository { path } => path.clone(),
            })
            .collect();
        if !lines.is_empty() {
            self.messages.update(cx, |messages, cx| {
                messages.push_lines(
                    MessageSeverity::Warning,
                    copy::STAGE_EMBEDDED_REPOSITORY,
                    &lines,
                    cx,
                )
            });
        }
    }

    fn finish_mutation(
        &mut self,
        action: Option<ComposerAction>,
        message: &str,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        match action {
            Some(action) => {
                if self.shown_path() == path {
                    self.settle_sent_message(message);
                    self.cancel_commit_suggestion(cx);
                    self.commit_suggestion.committed(message);
                }
                self.reload(cx);
                if self.inspects(&path) {
                    self.load_working(WorkingTarget::Inspected, None, cx);
                }
                if action == ComposerAction::CommitAndPush {
                    self.push_committed(path, cx);
                }
            }
            None if self.shown_path() == path => self.refresh_working(cx),
            None => {}
        }
        cx.notify();
    }

    fn fail_mutation(
        &mut self,
        failure: impl Into<Caption>,
        action: Option<ComposerAction>,
        error: Error,
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
        if action.is_none() {
            self.refresh_working(cx);
        }
        push_failure(&self.messages, failure, &error, cx);
        cx.notify();
    }

    fn hunk_mutation(
        &mut self,
        action: HunkKind,
        file: usize,
        hunk: usize,
        cx: &mut Context<Self>,
    ) {
        match self.diff.hunk_selection(file, hunk) {
            Some(selection) => {
                self.run_mutation(WorkingMutation::for_hunk(action, selection), None, cx)
            }
            None => self.report_hunk_not_actionable(cx),
        }
    }

    fn report_hunk_not_actionable(&self, cx: &mut Context<Self>) {
        push_note(&self.messages, copy::HUNK_NOT_ACTIONABLE, None, cx);
    }

    fn toggle_line(&mut self, anchor: LineAnchor, cx: &mut Context<Self>) {
        self.diff.toggle_line(anchor);
        cx.notify();
    }

    fn clear_lines(&mut self, file: usize, hunk: usize, cx: &mut Context<Self>) {
        self.diff.clear_lines(file, hunk);
        cx.notify();
    }

    pub(super) fn shown_working_side(&self) -> Option<WorkingGroup> {
        self.working_side.filter(|_| self.diff.reloads_in_place())
    }

    pub(super) fn line_action(&self, cx: &mut Context<Self>) -> Option<LineAction> {
        self.shown_working_side().filter(|side| side.selects_lines())?;
        if self.kind().refusal(WriteAction::Stage).is_some() {
            return None;
        }
        Some(bind(&cx.entity(), Self::toggle_line))
    }

    fn request_discard(
        &mut self,
        file: usize,
        hunk: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.diff.discard_target(file, hunk) {
            Some(target) => {
                self.pending_discard = Some(target);
                window.focus(&self.discard_focus, cx);
            }
            None => self.report_hunk_not_actionable(cx),
        }
        cx.notify();
    }

    fn confirm_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.root_focus, cx);
        if let Some(DiscardTarget { selection, .. }) = self.pending_discard.take() {
            self.run_mutation(WorkingMutation::for_hunk(HunkKind::Discard, selection), None, cx);
        }
        cx.notify();
    }

    fn cancel_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_discard = None;
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    pub(super) fn discard_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entity = cx.entity();
        self.pending_discard.as_ref().map(|target| {
            let confirm = entity.clone();
            let cancel = entity;
            let panel = consequence_confirmation(
                DISCARD_CONFIRMATION,
                &target.confirmation(),
                &target.consequence(),
                true,
                Box::new(move |_, window, cx| {
                    confirm.update(cx, |view, cx| view.confirm_discard(window, cx))
                }),
                Box::new(move |_, window, cx| {
                    cancel.update(cx, |view, cx| view.cancel_discard(window, cx))
                }),
            );
            guarded_destructive_overlay(panel, &self.discard_focus, cx, |view, window, cx| {
                view.cancel_discard(window, cx)
            })
        })
    }

    fn toggle_amend(&mut self, cx: &mut Context<Self>) {
        let head = self.shown().head_sha().map(str::to_owned);
        self.composer.toggle_amend(head.as_deref());
        self.refresh_amend_notices(cx);
        cx.notify();
    }

    fn retarget_amend(&mut self, cx: &mut Context<Self>) {
        let head = self.shown().head_sha().map(str::to_owned);
        self.composer.retarget_amend(head.as_deref());
        self.refresh_amend_notices(cx);
        cx.notify();
    }

    fn toggle_author(&mut self, cx: &mut Context<Self>) {
        self.composer.toggle_author(self.identity.as_ref());
        if self.composer.author_editing() {
            self.composer_focus = Some(ComposerField::AuthorName);
        }
        cx.notify();
    }

    pub(crate) fn use_commit_author(&mut self, identity: CommitIdentity, cx: &mut Context<Self>) {
        self.edit_composer(cx, |composer| composer.use_author(identity));
    }

    fn edit_composer(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ComposerModel)) {
        edit(&mut self.composer);
        cx.notify();
    }

    pub(super) fn unfinished_operation(&self) -> Option<OperationKind> {
        match (self.working_target(), &self.state) {
            (WorkingTarget::Current, RepositoryState::Ready(data))
                if !self.pick_already_there() =>
            {
                data.operation().filter(|_| data.open_sequence.is_none())
            }
            _ => None,
        }
    }

    pub(super) fn submit_commit(&mut self, cx: &mut Context<Self>) {
        if self.shown().stored_at().is_some() {
            return;
        }
        if let Some(kind) = self.unfinished_operation() {
            if self.shown().mutating() {
                return push_note(&self.messages, copy::COMPOSER_BUSY, None, cx);
            }
            let action = OperationAction::Continue;
            return match kind {
                OperationKind::Merge => {
                    self.spawn_merge_finish(action, self.composer.written_message(), cx)
                }
                _ => self.operation_action(action, cx),
            };
        }
        let action = if self.composer.push_after() {
            ComposerAction::CommitAndPush
        } else {
            ComposerAction::Commit
        };
        let moment = commit_moment();
        let target = self.working_target();
        let model = match target {
            WorkingTarget::Current => &mut self.working,
            WorkingTarget::Inspected => &mut self.inspected_working,
        };
        match model.submit_commit(&self.composer, self.identity.as_ref(), moment) {
            Ok(plan) => self.spawn_mutation(plan, Some(action), cx),
            Err(refusal) => {
                push_note(&self.messages, refusal.line(), None, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn move_selected(&mut self, from: WorkingGroup, cx: &mut Context<Self>) {
        if let Some(plan) = self.shown_mut().move_selected(from) {
            self.run_mutation(plan, None, cx);
        }
    }

    fn revision_target(&self) -> Option<DiffTarget> {
        if self.comparing() {
            return self.compare_files.target().cloned();
        }
        let sha = self.graph_selected.as_ref().filter(|_| self.shown_stash.is_none())?;
        let (node, _) = self.graph.detail(sha)?;
        Some(commit_diff_target(sha, &node.parents))
    }

    fn revert_hunk(&mut self, file: usize, hunk: Option<usize>, cx: &mut Context<Self>) {
        let operation = self
            .revision_target()
            .and_then(|target| self.diff.revert_change_operation(&target, file, hunk));
        match operation {
            Some(operation) => self.run_mutation(WorkingMutation::revert_hunk(operation), None, cx),
            None => self.report_hunk_not_actionable(cx),
        }
    }

    fn revert_action(&self, cx: &mut Context<Self>) -> Option<HunkAction> {
        let entity = cx.entity();
        self.revision_target().is_some().then(|| revert_hunk_action(entity, Self::revert_hunk))
    }

    fn refused_hunk_action(&self, reason: ::texts::Text) -> Option<HunkAction> {
        let side = self.shown_working_side();
        if side == Some(WorkingGroup::Conflicted)
            || (side.is_none() && self.revision_target().is_none())
        {
            return None;
        }
        let label = match side {
            Some(WorkingGroup::Staged) => copy::HUNK_UNSTAGE,
            Some(_) => copy::HUNK_STAGE,
            None => copy::HUNK_REVERT,
        };
        Some(Rc::new(move |file: usize, hunk: Option<usize>, _: usize| {
            let id = hunk_stage_id(file, hunk?);
            Some(blocked_hunk_action(id, label.as_str(), reason.as_str()).into_any_element())
        }))
    }

    pub(super) fn hunk_action(&self, cx: &mut Context<Self>) -> Option<HunkAction> {
        if let Some(reason) = self.kind().refusal(WriteAction::Stage) {
            return self.refused_hunk_action(reason);
        }
        let Some(side) = self.shown_working_side() else {
            return self.revert_action(cx);
        };
        let entity = cx.entity();
        Some(Rc::new(move |file: usize, hunk: Option<usize>, chosen: usize| {
            let hunk = hunk?;
            let primary_entity = entity.clone();
            let discard_entity = entity.clone();
            let clear = (chosen > 0).then(|| {
                let entity = entity.clone();
                let on_clear: ClickHandler = Box::new(move |_, _, cx| {
                    entity.update(cx, |view, cx| view.clear_lines(file, hunk, cx))
                });
                (hunk_clear_id(file, hunk).into(), copy::COMMON_CLEAR_SELECTION.as_str(), on_clear)
            });
            match side {
                WorkingGroup::Conflicted => None,
                WorkingGroup::Staged => Some(
                    hunk_actions(
                        hunk_unstage_id(file, hunk),
                        if chosen > 0 {
                            copy::ACTION_UNSTAGE_LINES.as_str()
                        } else {
                            copy::HUNK_UNSTAGE.as_str()
                        },
                        move |_, _, cx| {
                            primary_entity.update(cx, |view, cx| {
                                view.hunk_mutation(HunkKind::Unstage, file, hunk, cx)
                            })
                        },
                        None,
                        clear,
                    )
                    .into_any_element(),
                ),
                WorkingGroup::Unstaged | WorkingGroup::Untracked => {
                    let on_discard: ClickHandler = Box::new(move |_, window, cx| {
                        discard_entity
                            .update(cx, |view, cx| view.request_discard(file, hunk, window, cx))
                    });
                    Some(
                        hunk_actions(
                            hunk_stage_id(file, hunk),
                            if chosen > 0 {
                                copy::ACTION_STAGE_LINES.as_str()
                            } else {
                                copy::HUNK_STAGE.as_str()
                            },
                            move |_, _, cx| {
                                primary_entity.update(cx, |view, cx| {
                                    view.hunk_mutation(HunkKind::Stage, file, hunk, cx)
                                })
                            },
                            matches!(side, WorkingGroup::Unstaged).then(|| {
                                (
                                    hunk_discard_id(file, hunk).into(),
                                    if chosen > 0 {
                                        copy::ACTION_DISCARD_LINES.as_str()
                                    } else {
                                        copy::HUNK_DISCARD.as_str()
                                    },
                                    on_discard,
                                )
                            }),
                            clear,
                        )
                        .into_any_element(),
                    )
                }
            }
        }))
    }

    fn composer_field(&self, field: ComposerField, cx: &mut Context<Self>) -> TextInput {
        let (id, text, placeholder, lines, multiline) = match field {
            ComposerField::Summary => (
                COMPOSER_SUMMARY_ID,
                self.composer.summary(),
                copy::COMMON_SUMMARY,
                theme::COMPOSER_SUMMARY_MIN_HEIGHT_PX,
                false,
            ),
            ComposerField::Description => (
                COMPOSER_DESCRIPTION_ID,
                self.composer.description(),
                copy::COMMON_DESCRIPTION,
                theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX,
                true,
            ),
            ComposerField::AuthorName => (
                COMPOSER_AUTHOR_NAME_ID,
                self.composer.author_name(),
                copy::COMPOSER_AUTHOR_NAME_PLACEHOLDER,
                theme::COMPOSER_SUMMARY_MIN_HEIGHT_PX,
                false,
            ),
            ComposerField::AuthorEmail => (
                COMPOSER_AUTHOR_EMAIL_ID,
                self.composer.author_email(),
                copy::COMPOSER_AUTHOR_EMAIL_PLACEHOLDER,
                theme::COMPOSER_SUMMARY_MIN_HEIGHT_PX,
                false,
            ),
        };
        let entity = cx.entity();
        let on_focus: ActionHandler<ComposerField> = {
            let entity = entity.clone();
            Rc::new(move |field, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    this.composer.focus(field);
                    cx.notify();
                })
            })
        };
        let input = text_input(id, text, placeholder, move |text, _, cx| {
            entity.update(cx, |this, cx| {
                this.composer.focus(field);
                this.composer.set_active_text(text);
                if field == ComposerField::Summary {
                    this.load_commit_prefix(cx);
                }
                cx.notify();
            })
        })
        .multiline_when(multiline, lines)
        .focus_now(self.composer_focus == Some(field))
        .on_focus_action(&on_focus, field)
        .tab_navigates()
        .selector(id);
        match field {
            ComposerField::Summary => input.embedded(),
            _ => input,
        }
    }

    fn step_field(&self, step: RebaseStepMessage, cx: &mut Context<Self>) -> TextInput {
        let entity = cx.entity();
        let RebaseStepMessage { commit, message } = step;
        text_input(
            COMPOSER_STEP_MESSAGE_ID,
            &message,
            copy::COMMON_DESCRIPTION,
            move |text, _, cx| {
                let commit = commit.clone();
                entity.update(cx, |this, cx| {
                    this.step_edit = Some(RebaseStepMessage { commit, message: text });
                    cx.notify();
                })
            },
        )
        .multiline_when(true, theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX)
        .selector(COMPOSER_STEP_MESSAGE_ID)
    }

    pub(super) fn status_column(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_select: WorkingRowAction = bind(&entity, Self::select_working);
        let on_toggle: WorkingRowAction = bind(&entity, Self::toggle_working);
        let on_mark: WorkingRowAction = bind(&entity, Self::mark_working);
        let on_extend: WorkingRowAction = bind(&entity, Self::extend_working);
        let on_row_context: WorkingRowContext = {
            let entity = entity.clone();
            Rc::new(move |index: usize, position: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_working_menu(index, position, cx));
            })
        };
        let on_collapse: WorkingGroupAction = {
            let entity = entity.clone();
            Rc::new(move |group: WorkingGroup, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.shown_mut().toggle_group(group);
                    cx.notify();
                });
            })
        };
        let on_hover: WorkingRowHover = {
            let entity = entity.clone();
            Rc::new(move |index: usize, entered: bool, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    if view.shown_mut().set_hover(index, entered) {
                        view.history_scopes.working.update(cx, |_, working| working.notify());
                    }
                });
            })
        };
        let on_bulk: WorkingGroupAction = bind(&entity, Self::bulk_working);
        let filter_count = SharedString::from(copy::filter_count(
            self.shown().matched_count(),
            self.shown().tracked_count(),
        ));
        let filter = self
            .search_field_with(WORKING_FILTER_ID, |state| counted_input_field(state, filter_count))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    if !this.shown().filter().is_empty() {
                        this.shown_mut().set_filter(String::new());
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }));
        let open_discards = {
            let entity = entity.clone();
            icon_button(
                WORKING_DISCARDS_OPEN_ID,
                IconName::ArchiveRestore,
                copy::COMMON_DISCARDED_CHANGES,
                IconButtonKind::Compact,
                press(move |_, _, cx| {
                    entity
                        .update(cx, |view, cx| view.open_surface(RepositorySurface::Discards, cx));
                }),
            )
        };
        let filter =
            layout::inline(px(theme::SPACE_8_PX)).child(filter.flex_1()).child(open_discards);
        let tree = working_tree(
            &WorkingTree {
                model: self.shown(),
                ownership: self.inspected.is_none().then_some(&self.ownership),
                scroll: &self.working_scroll,
                title: self.working_title(),
                path: self.working_path_line(),
                refused: self.refused(WriteAction::Stage),
            },
            filter,
            &WorkingActions {
                select: on_select,
                toggle: on_toggle,
                mark: on_mark,
                extend: on_extend,
                collapse: on_collapse,
                context: on_row_context,
                hover: on_hover,
                bulk: on_bulk,
            },
        );
        let summary = self.composer_field(ComposerField::Summary, cx);
        let description = self.composer_field(ComposerField::Description, cx);
        let author = AuthorFields {
            name: self.composer_field(ComposerField::AuthorName, cx),
            email: self.composer_field(ComposerField::AuthorEmail, cx),
        };
        let identity = self.identity.as_ref().map(|identity| {
            SharedString::from(copy::identity_line(&identity.name, &identity.email))
        });
        let options = entity.clone();
        let push_after = entity.clone();
        let skip_hooks = entity.clone();
        let toggle_author = entity.clone();
        let amend = entity.clone();
        let retarget = entity.clone();
        let suggest = entity.clone();
        let suggest_ai = entity.clone();
        let suggest_ai_again = entity.clone();
        let suggest_ai_shorter = entity.clone();
        let suggest_ai_more_detail = entity.clone();
        let suggest_ai_cancel = entity.clone();
        let suggest_ai_bring_back = entity.clone();
        let suggest_ai_offer_use = entity.clone();
        let suggest_ai_offer_dismiss = entity.clone();
        let suggest_ai_off_settings = entity.clone();
        let split = entity.clone();
        let commit = entity;
        let composer_available = !matches!(self.shown().status(), WorkingStatus::Unavailable(_));
        let head = self.shown().head_sha();
        let staged = self.shown().staged_count();
        let committing = self.shown().committing();
        let refusal = self.composer.checked(staged, self.identity.as_ref(), head).err();
        let step = self.step_message().map(|step| self.step_field(step, cx));
        let unfinished = self.unfinished_operation().map(|kind| {
            SharedString::from(copy::composer_unfinished_line(
                kind.job_label(),
                kind == OperationKind::Merge || step.is_some(),
            ))
        });
        let refused = self.kind().refusal(WriteAction::Commit);
        let commit_blocked = refused.is_some()
            || self.shown().mutating()
            || self.shown().stored_at().is_some()
            || (unfinished.is_none() && refusal.is_some());
        let remote_warning =
            self.noticed.remote_rewrite.as_ref().and_then(crate::model::RemoteRewriteNote::of);
        let splittable = unfinished.is_none()
            && self.shown().has_changes()
            && self.shown().stored_at().is_none()
            && !self.shown().mutating();
        let split_available = splittable && !self.composer.amend();
        let split_blocked =
            (splittable && self.composer.amend()).then_some(copy::SPLIT_NOT_WHILE_AMENDING);
        let docked = commit_composer(
            summary,
            description,
            step,
            author,
            &CommitComposer {
                options_open: self.composer.options_open(),
                push_after: self.composer.push_after(),
                skip_hooks: self.composer.skip_hooks(),
                remaining: self.composer.summary_remaining(),
                amend: self.composer.amend(),
                remote_warning,
                amend_state: self.composer.amend_state(head),
                staged,
                committing,
                commit_blocked,
                refusal: refused.map(|text| text.as_str()),
                unfinished,
                identity_absent: self.identity_absent,
                split_available,
                split_blocked: split_blocked.map(|text| text.as_str()),
                amend_available: head.is_some(),
                author_editing: self.composer.author_editing(),
                identity,
                suggestion: self
                    .commit_prefix
                    .as_deref()
                    .filter(|prefix| !self.composer.commit_summary().starts_with(prefix))
                    .map(|prefix| SharedString::from(copy::composer_suggestion_line(prefix))),
                ai_suggestion: self.commit_suggestion_ui(),
            },
            ComposerHandlers {
                on_split: Box::new(move |_, _, cx| {
                    split.update(cx, |view, cx| view.open_split(cx))
                }),
                on_options: Box::new(move |_, _, cx| {
                    options.update(cx, |view, cx| {
                        view.edit_composer(cx, ComposerModel::toggle_options)
                    })
                }),
                on_push_after: Box::new(move |_, _, cx| {
                    push_after.update(cx, |view, cx| {
                        view.edit_composer(cx, ComposerModel::toggle_push_after)
                    })
                }),
                on_skip_hooks: Box::new(move |_, _, cx| {
                    skip_hooks.update(cx, |view, cx| {
                        view.edit_composer(cx, ComposerModel::toggle_skip_hooks)
                    })
                }),
                on_author: Box::new(move |_, _, cx| {
                    toggle_author.update(cx, |view, cx| view.toggle_author(cx))
                }),
                on_amend: Box::new(move |_, _, cx| {
                    amend.update(cx, |view, cx| view.toggle_amend(cx))
                }),
                on_retarget: Box::new(move |_, _, cx| {
                    retarget.update(cx, |view, cx| view.retarget_amend(cx))
                }),
                on_suggestion: Box::new(move |_, _, cx| {
                    suggest.update(cx, |view, cx| view.apply_suggestion(cx))
                }),
                ai_suggestion: CommitSuggestionHandlers {
                    on_suggest: Box::new(move |_, _, cx| {
                        suggest_ai.update(cx, |view, cx| {
                            view.start_commit_suggestion(CommitSuggestionHintKind::New, cx)
                        })
                    }),
                    on_cancel: Box::new(move |_, _, cx| {
                        suggest_ai_cancel.update(cx, |view, cx| view.cancel_commit_suggestion(cx))
                    }),
                    on_again: Box::new(move |_, _, cx| {
                        suggest_ai_again.update(cx, |view, cx| {
                            view.start_commit_suggestion(CommitSuggestionHintKind::Again, cx)
                        })
                    }),
                    on_shorter: Box::new(move |_, _, cx| {
                        suggest_ai_shorter.update(cx, |view, cx| {
                            view.start_commit_suggestion(CommitSuggestionHintKind::Shorter, cx)
                        })
                    }),
                    on_more_detail: Box::new(move |_, _, cx| {
                        suggest_ai_more_detail.update(cx, |view, cx| {
                            view.start_commit_suggestion(CommitSuggestionHintKind::MoreDetail, cx)
                        })
                    }),
                    on_bring_back: Box::new(move |_, _, cx| {
                        suggest_ai_bring_back
                            .update(cx, |view, cx| view.bring_back_commit_suggestion_text(cx))
                    }),
                    on_offer_use: Box::new(move |_, _, cx| {
                        suggest_ai_offer_use
                            .update(cx, |view, cx| view.accept_commit_suggestion_offer(cx))
                    }),
                    on_offer_dismiss: Box::new(move |_, _, cx| {
                        suggest_ai_offer_dismiss
                            .update(cx, |view, cx| view.dismiss_commit_suggestion_offer(cx))
                    }),
                    on_off_settings: Box::new(move |_, _, cx| {
                        suggest_ai_off_settings
                            .update(cx, |view, cx| view.open_ai_help_settings(cx))
                    }),
                },
                on_commit: Box::new(move |_, _, cx| {
                    commit.update(cx, |view, cx| view.submit_commit(cx))
                }),
            },
        );
        v_flex()
            .debug_selector(|| WORKING_PANEL_SELECTOR.to_owned())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(tree)
            .children(composer_available.then_some(docked))
    }
}
