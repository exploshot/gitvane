use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyElement, AsyncApp, Context, Empty, IntoElement, KeyDownEvent, WeakEntity, Window};
use shared_errors::{Error, Result};
use shared_types::multiplan::{MultiplanAnalysis, MultiplanEdit};
use workspace_runtime::space_programmes::SharedProgramme;

use super::{
    MultiplanReviewRequested, OfflineStateChanged, PullRequestPanel, RepositoryActionRequested,
    forward,
};
use crate::atoms::{SliderRange, released_slider_state, sync_slider};
use crate::copy;
use crate::element_ids::{MULTIPLAN_REVISION_SLIDER_ID, prefixed_id};
use crate::jobs::{track, tracked_view};
use crate::messages::{MessageKey, MessageKind, MessageSeverity, ToastAction};
use crate::model::{
    AskAction, EditRequest, GraphKey, GraphMove, MultiplanAction, MultiplanLoad, MultiplanPopover,
    MultiplanTab, PlanAction, PlanField, Point2, PresenceChange, PullRequestCardState,
    QuestionAction, ShownAnalysis, available_stacks, ensure_build_started,
    ensure_pull_request_created,
};
use crate::organisms::{CanvasAction, pan_zoom_action, presence_overlay, revision_scrubber};
use crate::pull_requests::{
    OfflineSet, PROGRAMME_SUMMARY_RETRY_INTERVAL, PROGRAMME_SUMMARY_RETRY_LIMIT, PullRequestRuntime,
};
use crate::runtime::{PresenceTick, SyncTick};

const PROGRAMME_SUMMARIES_GROUP: &str = "programme-summaries";
const PROGRAMME_PRESENCE_GROUP: &str = "programme-presence";
const PROGRAMME_SERVE_GROUP: &str = "programme-presence-serve";
const PROGRAMME_LIVE_GROUP: &str = "programme-live";
const PROGRAMME_SYNC_GROUP: &str = "programme-sync";
const PROGRAMME_SYNC_SKIPPED_GROUP: &str = "programme-sync-skipped";
const PRESENCE_TICK_INTERVAL: Duration = Duration::from_secs(1);

tracked_view!(PullRequestPanel);

impl PullRequestPanel {
    pub(super) fn multiplan_action(&mut self, action: MultiplanAction, cx: &mut Context<Self>) {
        match action {
            MultiplanAction::Retry => return self.open_multiplan(cx),
            MultiplanAction::Create => return self.create_multiplan(cx),
            MultiplanAction::StackOpen => return self.open_multiplan_stack_pick(cx),
            MultiplanAction::Refresh => return self.refresh_multiplan_builds(cx),
            MultiplanAction::AskDelete => self.multiplan.set_deleting(true),
            MultiplanAction::CancelDelete => self.multiplan.set_deleting(false),
            MultiplanAction::ConfirmDelete => return self.delete_multiplan(cx),
            MultiplanAction::ApplyGoal => return self.change_multiplan_goal(cx),
            MultiplanAction::ShowPointer(show) => return self.answer_pointer(show, cx),
            MultiplanAction::ApplyWindow => return self.change_multiplan_window(cx),
            MultiplanAction::Lens(lens) => self.multiplan.set_lens(lens),
            MultiplanAction::ClearFocus => {
                self.multiplan.clear_focus();
            }
            MultiplanAction::ToggleNearby(id) => self.multiplan.toggle_nearby(id),
            MultiplanAction::AddSelected => return self.add_multiplan_prs(cx),
            MultiplanAction::TakeOffline => {
                let set = self.multiplan.offline_selections().map(OfflineSet::Selections);
                return self.take_offline(set, cx);
            }
            MultiplanAction::ReleaseOffline => {
                let set = self.multiplan.offline_selections().map(OfflineSet::Selections);
                return self.release_offline(set, cx);
            }
            MultiplanAction::StackRepository(path) => {
                return self.choose_multiplan_stack_repository(&path, cx);
            }
            MultiplanAction::StackPick(id) => return self.create_multiplan_from_stack(&id, cx),
            MultiplanAction::EditTitle(text) => self.multiplan.set_title(text),
            MultiplanAction::StackCancel => self.multiplan.close_stack_pick(),
            MultiplanAction::ToggleGoal => self.multiplan.toggle_goal_editor(),
            MultiplanAction::EditGoal(text) => {
                self.multiplan.set_goal(text);
                self.share_typing(None, cx);
            }
            MultiplanAction::Popover(kind) => {
                self.multiplan.toggle_popover(kind);
                self.offer_plan_repositories(cx);
            }
            MultiplanAction::Plan(action) => return self.plan_action(action, cx),
            MultiplanAction::DismissPopover => self.multiplan.set_popover(None),
            MultiplanAction::EditWindow(field, text) => {
                self.multiplan.set_window_field(field, text)
            }
            MultiplanAction::WindowDay(day) => self.multiplan.toggle_window_day(day),
            MultiplanAction::WindowEnabled => self.multiplan.toggle_window_enabled(),
            MultiplanAction::ToggleQueue => self.multiplan.toggle_queue(),
            MultiplanAction::EditQueue(text) => self.multiplan.set_queue_query(text),
            MultiplanAction::QueueFocus(id) => {
                if let Err(error) = self.multiplan.focus_graph(&id) {
                    self.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
                }
            }
            MultiplanAction::QueueDecide(id) => return self.pick_multiplan_pr(&id, cx),
            MultiplanAction::QueueView(id) => return self.open_multiplan_review(&id, cx),
        }
        cx.notify();
    }

    pub fn open_multiplan(&mut self, cx: &mut Context<Self>) {
        self.multiplan.selected = true;
        self.local_selected = false;
        self.saved.set_applied(None);
        self.multiplan.load = MultiplanLoad::Loading;
        if let Some(spaces) = &self.spaces {
            spaces.update(cx, |spaces, cx| spaces.load_open_link(cx));
        }
        self.multiplan_generation += 1;
        let generation = self.multiplan_generation;
        let loading = self.runtime.multiplans();
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLANS,
            copy::MULTIPLAN_LIST_FAILED,
            generation,
            loading,
            cx,
            |panel, list, cx| {
                panel.apply_shared(list.shared, cx);
                panel.multiplan.set_list(list.multiplans);
                if let Some(id) = panel.multiplan.current().map(str::to_owned) {
                    panel.select_multiplan(&id, cx);
                }
            },
        );
        cx.notify();
    }

    pub fn load_programme_summaries(&mut self, cx: &mut Context<Self>) {
        if self.multiplan.summary_load != MultiplanLoad::Idle {
            return;
        }
        self.multiplan.summary_load = MultiplanLoad::Loading;
        let loading = self.runtime.multiplan_summaries();
        self.spawn_tracked(copy::JOB_LOADING_PROGRAMMES, loading, cx, |panel, outcome, cx| {
            match outcome {
                Ok((list, outcomes)) => {
                    panel.multiplan.summary_retries = 0;
                    if outcomes.iter().all(|outcome| outcome.is_ok()) {
                        panel.messages.update(cx, |messages, cx| {
                            messages.dismiss_group(PROGRAMME_SUMMARIES_GROUP, cx)
                        });
                    }
                    let mut analyses = Vec::new();
                    for outcome in outcomes {
                        match outcome {
                            Ok(analysis) => analyses.push(analysis),
                            Err(error) => panel.report_summary_failure(&error, cx),
                        }
                    }
                    panel.apply_shared(list.shared, cx);
                    panel.multiplan.set_summaries(list.multiplans, &analyses)
                }
                Err(error) => {
                    panel.multiplan.summary_load = MultiplanLoad::Failed;
                    panel.report_summary_failure(&error, cx);
                    panel.retry_programme_summaries(cx);
                }
            }
        });
    }

    fn retry_programme_summaries(&mut self, cx: &mut Context<Self>) {
        if self.multiplan.summary_retries >= PROGRAMME_SUMMARY_RETRY_LIMIT {
            return;
        }
        self.multiplan.summary_retries += 1;
        let delay = PROGRAMME_SUMMARY_RETRY_INTERVAL * self.multiplan.summary_retries as u32;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| {
                    panel.multiplan.summary_load = MultiplanLoad::Idle;
                    panel.load_programme_summaries(cx);
                });
            }
        })
        .detach();
    }

    pub fn open_programme(&mut self, id: &str, cx: &mut Context<Self>) {
        self.multiplan.selected = true;
        self.local_selected = false;
        self.saved.set_applied(None);
        self.select_multiplan(id, cx);
    }

    pub(super) fn select_multiplan(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.select(id) {
            self.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
            return;
        }
        self.multiplan_generation += 1;
        if self.multiplan.is_shared() {
            return self.show_shared(cx);
        }
        let generation = self.multiplan_generation;
        let loading = self.beside_shared(self.runtime.multiplan_analysis(id.to_owned()));
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN,
            copy::MULTIPLAN_LOAD_FAILED,
            generation,
            loading,
            cx,
            move |panel, analysis, cx| {
                if let Err(error) = panel.multiplan.set_analysis(&analysis) {
                    panel.multiplan.load = MultiplanLoad::Failed;
                    panel.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
                    return;
                }
                panel.runtime.sync_wake().notify_one();
                panel.report_new_cycle(cx);
                panel.load_multiplan_nearby(generation, cx);
                panel.load_multiplan_history(cx);
            },
        );
        cx.notify();
    }

    fn beside_shared<F: Future<Output = Result<MultiplanAnalysis>>>(
        &self,
        loading: F,
    ) -> impl Future<Output = Result<ShownAnalysis>> + use<F> {
        let runtime = Arc::clone(&self.runtime);
        let shared = self.multiplan.current_shared();
        async move {
            let own = loading.await?;
            match shared {
                Some(shared) if shared.id() == own.snapshot.multiplan.id => {
                    runtime.beside_shared(own, shared).await
                }
                _ => Ok(own.into()),
            }
        }
    }

    fn apply_shared(&mut self, shared: Result<Vec<Arc<SharedProgramme>>>, cx: &mut Context<Self>) {
        match shared {
            Ok(shared) => {
                self.hold_shared(shared, cx);
            }
            Err(error) => self.report_error(copy::MULTIPLAN_SHARED_FAILED, &error, cx),
        }
    }

    fn hold_shared(&mut self, shared: Vec<Arc<SharedProgramme>>, cx: &mut Context<Self>) -> bool {
        self.messages.update(cx, |messages, cx| {
            for programme in shared.iter().filter(|programme| programme.cut) {
                let key = MessageKey::bare(programme.id(), MessageKind::ProgrammeCut);
                let title = programme.snapshot.multiplan.title.clone();
                let severity = MessageSeverity::Warning;
                let line = copy::MULTIPLAN_SHARED_CUT;
                messages.push_keyed_severity(key, severity, line, Some(title), cx);
            }
        });
        self.multiplan.set_shared(shared)
    }

    fn show_shared(&mut self, cx: &mut Context<Self>) {
        let Some(shared) = self.multiplan.current_shared() else {
            return self.open_multiplan(cx);
        };
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN,
            copy::MULTIPLAN_LOAD_FAILED,
            self.multiplan_generation,
            self.runtime.shared_analysis(shared),
            cx,
            |panel, analysis, cx| {
                if let Err(error) = panel.multiplan.set_analysis(&analysis) {
                    panel.multiplan.load = MultiplanLoad::Failed;
                    panel.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
                }
            },
        );
        cx.notify();
    }

    fn refresh_shared(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.shared_programmes();
        let generation = self.multiplan_generation;
        self.spawn_tracked(copy::JOB_LOADING_MULTIPLANS, loading, cx, move |panel, outcome, cx| {
            if panel.multiplan_generation != generation {
                return;
            }
            match outcome.map(|shared| panel.hold_shared(shared, cx)) {
                Ok(true) if panel.multiplan.is_shared() => panel.show_shared(cx),
                Ok(true) => panel.refresh_multiplan(false, cx),
                Ok(false) => panel.poll_multiplan(cx),
                Err(error) => {
                    panel.report_error(copy::MULTIPLAN_SHARED_FAILED, &error, cx);
                    panel.poll_multiplan(cx);
                }
            }
        });
    }

    fn refresh_multiplan(&mut self, mark_read: bool, cx: &mut Context<Self>) {
        let Some(id) = self.multiplan.current().map(str::to_owned) else {
            return;
        };
        let loading = self.beside_shared(self.runtime.multiplan_analysis(id));
        let generation = self.multiplan_generation;
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN,
            copy::MULTIPLAN_LOAD_FAILED,
            generation,
            loading,
            cx,
            move |panel, analysis, cx| match panel.multiplan.set_analysis(&analysis) {
                Ok(()) => {
                    panel.report_new_cycle(cx);
                    if mark_read {
                        panel.mark_multiplan_read(cx);
                    }
                    panel.load_multiplan_history(cx);
                    panel.load_multiplan_target(cx);
                }
                Err(error) => panel.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx),
            },
        );
    }

    pub(super) fn poll_multiplan(&mut self, cx: &mut Context<Self>) {
        let ready = self.multiplan.load == MultiplanLoad::Loaded && !self.multiplan.busy();
        let Some(id) = self.multiplan.held_programme().map(str::to_owned) else {
            return;
        };
        if !(self.multiplan.selected && ready) {
            return;
        }
        let loading = self.beside_shared(self.runtime.multiplan_analysis(id));
        let generation = self.multiplan_generation;
        self.spawn_tracked(None::<&'static str>, loading, cx, move |panel, outcome, cx| {
            if panel.multiplan_generation != generation || panel.multiplan.busy() {
                return;
            }
            let key = MessageKey::bare(PROGRAMME_LIVE_GROUP, MessageKind::ProgrammeSummariesFailed);
            let before = panel.multiplan.revision();
            match outcome.and_then(|analysis| panel.multiplan.set_analysis(&analysis)) {
                Ok(()) => {
                    panel.messages.update(cx, |messages, cx| messages.dismiss_key(&key, cx));
                    panel.report_new_cycle(cx);
                    if panel.multiplan.revision() != before {
                        panel.load_multiplan_history(cx);
                        panel.load_multiplan_target(cx);
                    }
                }
                Err(error) => panel.messages.update(cx, |messages, cx| {
                    let detail = Some(error.to_string());
                    messages.push_keyed(key, copy::MULTIPLAN_LOAD_FAILED, detail, cx)
                }),
            }
        });
    }

    fn load_multiplan_history(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.multiplan.current().map(str::to_owned) else {
            return;
        };
        let history = self.runtime.multiplan_history(id);
        let generation = self.multiplan_generation;
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN_HISTORY,
            copy::MULTIPLAN_HISTORY_FAILED,
            generation,
            history,
            cx,
            |panel, revisions, cx| {
                panel.multiplan.set_history(revisions);
                cx.notify();
            },
        );
    }

    pub(super) fn select_revision(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(revision) = self.multiplan.request_revision(index) else {
            cx.notify();
            return;
        };
        let Some(id) = self.multiplan.current().map(str::to_owned) else {
            return;
        };
        let loading = self.runtime.multiplan_analysis_at(id, revision);
        let generation = self.multiplan_generation;
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN,
            copy::MULTIPLAN_LOAD_FAILED,
            generation,
            loading,
            cx,
            |panel, analysis, cx| {
                if let Err(error) = panel.multiplan.show_past(&analysis) {
                    panel.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
                }
                cx.notify();
            },
        );
    }

    pub(super) fn revision_row(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let total = self.multiplan.history_len();
        let current = self.multiplan.revision_index().filter(|_| total > 1)?;
        let line = self.multiplan.revision_line()?;
        let entity = cx.entity();
        let state = released_slider_state(
            prefixed_id(MULTIPLAN_REVISION_SLIDER_ID, &total.to_string()),
            SliderRange { min: 0.0, max: (total - 1) as f32, step: 1.0 },
            current as f32,
            Rc::new(move |chosen, cx| {
                entity.update(cx, |panel, cx| panel.select_revision(chosen as usize, cx))
            }),
            window,
            cx,
        );
        sync_slider(&state, current as f32, window, cx);
        Some(revision_scrubber(line, &state, cx))
    }

    fn load_multiplan_nearby(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(id) = self.multiplan.current().map(str::to_owned) else {
            return;
        };
        let nearby = self.runtime.multiplan_nearby(id);
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN_NEARBY,
            copy::MULTIPLAN_NEARBY_FAILED,
            generation,
            nearby,
            cx,
            |panel, nearby, _| panel.multiplan.set_nearby(nearby),
        );
    }

    pub(crate) fn take_offline(&mut self, set: Result<OfflineSet>, cx: &mut Context<Self>) {
        let set = match set {
            Ok(set) => set,
            Err(error) => return self.report_error(copy::TAKE_OFFLINE_FAILED, &error, cx),
        };
        let work = self.runtime.take_offline(set);
        self.spawn_tracked(
            copy::JOB_TAKING_OFFLINE,
            work,
            cx,
            |panel, outcome, cx| match outcome {
                Ok(report) => {
                    for error in &report.failed {
                        panel.report_error(copy::OFFLINE_PULL_REQUEST_FAILED, error, cx);
                    }
                    for error in &report.budget_failed {
                        panel.report_error(copy::OFFLINE_BUDGET_ENFORCEMENT_FAILED, error, cx);
                    }
                    for error in &report.mirror_failed {
                        panel.report_error(copy::OFFLINE_THREAD_MIRROR_FAILED, error, cx);
                    }
                    for error in &report.fallback {
                        panel.report_error(copy::OFFLINE_SYNC_FELL_BACK, error, cx);
                    }
                    panel.refresh_offline_marks(cx);
                    cx.emit(OfflineStateChanged);
                }
                Err(error) => panel.report_error(copy::TAKE_OFFLINE_FAILED, &error, cx),
            },
        );
    }

    pub(crate) fn release_offline(&mut self, set: Result<OfflineSet>, cx: &mut Context<Self>) {
        let set = match set {
            Ok(set) => set,
            Err(error) => return self.report_error(copy::RELEASE_OFFLINE_FAILED, &error, cx),
        };
        let work = self.runtime.release_offline(set);
        self.spawn_tracked(
            copy::JOB_RELEASING_OFFLINE,
            work,
            cx,
            |panel, outcome, cx| match outcome {
                Ok(release) => {
                    for error in &release.failed {
                        panel.report_error(copy::RELEASE_OFFLINE_FAILED, error, cx);
                    }
                    panel.refresh_offline_marks(cx);
                    cx.emit(OfflineStateChanged);
                }
                Err(error) => panel.report_error(copy::RELEASE_OFFLINE_FAILED, &error, cx),
            },
        );
    }

    pub(crate) fn take_review_queue_offline(&mut self, cx: &mut Context<Self>) {
        let set = self.review_queue_set();
        self.take_offline(set, cx);
    }

    pub(crate) fn release_review_queue_offline(&mut self, cx: &mut Context<Self>) {
        let set = self.review_queue_set();
        self.release_offline(set, cx);
    }

    fn review_queue_set(&self) -> Result<OfflineSet> {
        let targets = self.review_targets();
        if targets.is_empty() {
            return Err(Error::Validation { reason: copy::REVIEW_QUEUE_EMPTY.to_owned() });
        }
        Ok(OfflineSet::ReviewTargets(targets))
    }

    pub(super) fn add_multiplan_prs(&mut self, cx: &mut Context<Self>) {
        let request = self.multiplan.add_selected_request();
        self.request_multiplan_action(
            copy::JOB_ADDING_MULTIPLAN_PR,
            copy::MULTIPLAN_ADD_FAILED,
            request,
            |runtime, (id, identities, revision)| {
                runtime.add_multiplan_providers(id, identities, revision)
            },
            cx,
        );
    }

    pub(super) fn change_multiplan_window(&mut self, cx: &mut Context<Self>) {
        let request = self.multiplan.window_request();
        self.request_multiplan_action(
            copy::JOB_CHANGING_MULTIPLAN_WINDOW,
            copy::MULTIPLAN_WINDOW_FAILED,
            request,
            |runtime, (id, window, revision)| runtime.set_multiplan_window(id, window, revision),
            cx,
        );
    }

    pub(super) fn change_multiplan_goal(&mut self, cx: &mut Context<Self>) {
        let request = self.multiplan.goal_request();
        self.request_multiplan_action(
            copy::JOB_CHANGING_MULTIPLAN_GOAL,
            copy::MULTIPLAN_GOAL_FAILED,
            request,
            |runtime, (id, goal, revision)| runtime.set_multiplan_goal(id, goal, revision),
            cx,
        );
    }

    pub(super) fn compose_multiplan(&mut self, cx: &mut Context<Self>) {
        self.multiplan.toggle_composing(self.multiplan.selected);
        if self.multiplan.selected {
            cx.notify();
        } else {
            self.open_multiplan(cx);
        }
    }

    pub(super) fn open_multiplan_stack_pick(&mut self, cx: &mut Context<Self>) {
        self.offer_repositories(copy::MULTIPLAN_STACKS_FAILED, MultiplanTab::open_stack_pick, cx);
        cx.notify();
    }

    fn offer_repositories(
        &mut self,
        failure: &'static str,
        offer: fn(&mut MultiplanTab, Vec<String>),
        cx: &mut Context<Self>,
    ) {
        match self.runtime.recent_local_paths() {
            Ok(paths) => offer(&mut self.multiplan, paths),
            Err(error) => self.report_error(failure, &error, cx),
        }
    }

    pub(super) fn choose_multiplan_stack_repository(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.choose_stack_repository(path) {
            self.report_error(copy::MULTIPLAN_STACKS_FAILED, &error, cx);
            return;
        }
        let owned = path.to_owned();
        let listing = self.runtime.stack_listing(PathBuf::from(path));
        let stacks = async move { available_stacks(listing.await?) };
        let generation = self.multiplan_generation;
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN_STACKS,
            copy::MULTIPLAN_STACKS_FAILED,
            generation,
            stacks,
            cx,
            move |panel, stacks, _| panel.multiplan.set_stack_choices(&owned, stacks),
        );
        cx.notify();
    }

    pub(super) fn create_multiplan_from_stack(&mut self, stack_id: &str, cx: &mut Context<Self>) {
        if self.multiplan.busy() {
            return;
        }
        match self.multiplan.stack_request(stack_id) {
            Ok((title, path, stack)) => {
                let creating = self.runtime.create_multiplan_from_stack(title, path, stack);
                self.spawn_created_multiplan(
                    copy::JOB_CREATING_MULTIPLAN_FROM_STACK,
                    copy::MULTIPLAN_STACK_CREATE_FAILED,
                    creating,
                    None,
                    cx,
                );
            }
            Err(error) => self.report_error(copy::MULTIPLAN_STACK_CREATE_FAILED, &error, cx),
        }
    }

    pub(super) fn create_multiplan(&mut self, cx: &mut Context<Self>) {
        let title = self.multiplan.title.trim().to_owned();
        if title.is_empty() || self.multiplan.busy() {
            return;
        }
        let creating = self.runtime.create_multiplan(title);
        self.spawn_created_multiplan(
            copy::JOB_CREATING_MULTIPLAN,
            copy::MULTIPLAN_CREATE_FAILED,
            creating,
            Some(MultiplanPopover::Add),
            cx,
        );
    }

    fn spawn_created_multiplan(
        &mut self,
        label: &'static str,
        failure: &'static str,
        creating: impl Future<Output = Result<MultiplanAnalysis>> + 'static,
        open: Option<MultiplanPopover>,
        cx: &mut Context<Self>,
    ) {
        let generation = self.multiplan_generation;
        let latch = self.multiplan.latch_create();
        let settled = async move {
            let outcome = creating.await;
            latch.set(false);
            outcome
        };
        self.spawn_multiplan(label, failure, generation, settled, cx, move |panel, created, cx| {
            let multiplan = created.snapshot.multiplan;
            let id = multiplan.id.clone();
            panel.multiplan.close_stack_pick();
            panel.multiplan.add_created(multiplan);
            panel.select_multiplan(&id, cx);
            panel.multiplan.popover = open;
            panel.offer_plan_repositories(cx);
        });
        cx.notify();
    }

    pub(super) fn pick_multiplan_pr(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.multiplan.read_only() || self.multiplan.is_reported(id) {
            return;
        }
        if let Err(error) = self.multiplan.select_approval_pr(id) {
            self.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
        } else {
            self.mark_multiplan_read(cx);
            self.load_multiplan_target(cx);
        }
        cx.notify();
    }

    fn load_multiplan_target(&mut self, cx: &mut Context<Self>) {
        let Some((id, key)) = self.multiplan.provider_target_query() else {
            return;
        };
        let loading = self.runtime.multiplan_target_branch(id, key.clone());
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN,
            copy::MULTIPLAN_TARGET_FAILED,
            self.multiplan_generation,
            loading,
            cx,
            move |panel, branch, cx| {
                if let Err(error) = panel.multiplan.apply_target(key, branch) {
                    panel.report_error(copy::MULTIPLAN_TARGET_FAILED, &error, cx);
                }
                cx.notify();
            },
        );
    }

    fn open_multiplan_review(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.multiplan.is_reported(id) {
            return;
        }
        let identity = match self.multiplan.review_identity(id) {
            Ok(Some(identity)) => identity,
            Ok(None) => return self.pick_multiplan_pr(id, cx),
            Err(error) => return self.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx),
        };
        let resolving = self.runtime.multiplan_review_target(identity);
        self.review_open_generation += 1;
        let (generation, review_generation) =
            (self.multiplan_generation, self.review_open_generation);
        let opened = id.to_owned();
        self.spawn_tracked(
            copy::JOB_OPENING_MULTIPLAN_REVIEW,
            resolving,
            cx,
            move |panel, outcome, cx| {
                if panel.multiplan_generation != generation
                    || panel.review_open_generation != review_generation
                {
                    return;
                }
                match outcome {
                    Ok(target) => {
                        let request = panel.multiplan.read_request_of(&opened);
                        panel.send_multiplan_read(request, cx);
                        cx.emit(MultiplanReviewRequested(target));
                    }
                    Err(error) => panel.report_error(copy::MULTIPLAN_OPEN_PR_FAILED, &error, cx),
                }
            },
        );
    }

    pub(super) fn leave_multiplan(&mut self) {
        self.multiplan.selected = false;
        self.cancel_pending_review_open();
    }

    pub fn cancel_pending_review_open(&mut self) {
        self.review_open_generation += 1;
    }

    fn mark_multiplan_read(&mut self, cx: &mut Context<Self>) {
        let request = self.multiplan.read_request();
        self.send_multiplan_read(request, cx);
    }

    fn send_multiplan_read(
        &mut self,
        request: Result<Option<(String, String, i64, String)>>,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = request.transpose() else {
            return;
        };
        self.request_multiplan_action(
            copy::JOB_MARKING_MULTIPLAN_READ,
            copy::MULTIPLAN_READ_FAILED,
            request,
            |runtime, (id, pr_id, revision, content_hash)| {
                runtime.mark_multiplan_read(id, pr_id, revision, content_hash)
            },
            cx,
        );
    }

    pub(super) fn multiplan_graph_key(
        &mut self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.multiplan.selected {
            return false;
        }
        let Some(key) = GraphKey::of(&event.keystroke) else {
            return false;
        };
        match key {
            GraphKey::Move(movement) => self.multiplan.move_graph_focus(movement),
            GraphKey::Clear => {
                if !self.multiplan.clear_focus() {
                    return false;
                }
            }
            GraphKey::Open => {
                let held = self.focus.is_focused(window) || self.graph_focus.is_focused(window);
                let focused = self.multiplan.graph_focus().filter(|_| held);
                if let Some(id) = focused.map(str::to_owned) {
                    self.open_graph_card(&id, cx);
                }
            }
        }
        cx.notify();
        true
    }

    fn offer_plan_repositories(&mut self, cx: &mut Context<Self>) {
        if self.multiplan.popover == Some(MultiplanPopover::Add) {
            let failure = copy::MULTIPLAN_PLAN_FAILED;
            self.offer_repositories(failure, MultiplanTab::offer_repositories, cx);
        }
    }

    fn plan_action(&mut self, action: PlanAction, cx: &mut Context<Self>) {
        match action {
            PlanAction::Open(open) => {
                if let Err(error) = self.multiplan.open_plan(open) {
                    self.report_error(copy::MULTIPLAN_EDIT_FAILED, &error, cx);
                }
            }
            PlanAction::Close => self.multiplan.plan.close(),
            PlanAction::Edit(text) => {
                self.multiplan.plan.text = text;
                let field = self.multiplan.plan.field();
                let plan = field.and_then(PlanField::plan).map(str::to_owned);
                self.share_typing(plan.as_deref(), cx);
            }
            PlanAction::NewTitle(title) => self.multiplan.plan.title = title,
            PlanAction::NewRepository(path) => self.multiplan.plan.repository.chosen = Some(path),
            PlanAction::Submit => {
                let request = self.multiplan.typed_request();
                return self.edit_multiplan(request, true, cx);
            }
            PlanAction::Pick(edits) => {
                let request = self.multiplan.edit_request(edits);
                return self.edit_multiplan(request, true, cx);
            }
            PlanAction::Apply(edits) => {
                let request = self.multiplan.edit_request(edits);
                return self.edit_multiplan(request, false, cx);
            }
            PlanAction::PlanPr => return self.plan_multiplan_pr(cx),
            PlanAction::Undo => {
                let edited = self.multiplan.plan.edited;
                let held = self.multiplan.held_programme().map(str::to_owned);
                if let Some((id, revision)) = held.zip(edited) {
                    self.undo_multiplan(id, revision, cx);
                }
            }
        }
        cx.notify();
    }

    fn edit_multiplan(
        &mut self,
        request: Result<EditRequest>,
        finishes: bool,
        cx: &mut Context<Self>,
    ) {
        if self.multiplan.busy() {
            return;
        }
        let failure = copy::MULTIPLAN_EDIT_FAILED;
        let (id, edits, revision) = match request {
            Ok(request) => request,
            Err(error) => return self.report_error(failure, &error, cx),
        };
        let removes = edits.iter().any(|edit| matches!(edit, MultiplanEdit::RemovePr { .. }));
        let links = edits.iter().any(|edit| matches!(edit, MultiplanEdit::LinkPr { .. }));
        let work = self.runtime.edit_multiplan(id.clone(), edits, revision);
        self.run_multiplan_edit(
            copy::JOB_EDITING_MULTIPLAN,
            failure,
            work,
            move |panel, revision, cx| {
                panel.multiplan.plan.edited = Some(revision);
                if finishes {
                    panel.multiplan.plan.finish();
                }
                if removes {
                    panel.offer_undo(id, revision, cx);
                }
                if removes || links {
                    panel.load_multiplan_nearby(panel.multiplan_generation, cx);
                }
            },
            cx,
        );
    }

    fn plan_multiplan_pr(&mut self, cx: &mut Context<Self>) {
        if self.multiplan.busy() {
            return;
        }
        let failure = copy::MULTIPLAN_PLAN_FAILED;
        let (id, path, title, revision) = match self.multiplan.new_pr_request() {
            Ok(request) => request,
            Err(error) => return self.report_error(failure, &error, cx),
        };
        let work = self.runtime.plan_multiplan_pr(id, path, title, revision);
        self.run_multiplan_edit(
            copy::JOB_PLANNING_MULTIPLAN_PR,
            failure,
            work,
            |panel, revision, _| {
                panel.multiplan.plan.edited = Some(revision);
                panel.multiplan.plan.title.clear();
            },
            cx,
        );
    }

    fn undo_multiplan(&mut self, id: String, revision: i64, cx: &mut Context<Self>) {
        if self.multiplan.held_programme() != Some(id.as_str()) {
            self.open_programme(&id, cx);
        }
        if self.multiplan.busy() {
            return;
        }
        let work = self.runtime.undo_multiplan(id, revision);
        self.run_multiplan_edit(
            copy::JOB_UNDOING_MULTIPLAN,
            copy::MULTIPLAN_UNDO_FAILED,
            work,
            |panel, _, cx| {
                panel.multiplan.plan.edited = None;
                panel.load_multiplan_nearby(panel.multiplan_generation, cx);
            },
            cx,
        );
    }

    fn offer_undo(&mut self, id: String, revision: i64, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let action = ToastAction::new(copy::UNDO_REMOVE, move |_, cx| {
            let (view, id) = (view.clone(), id.clone());
            cx.defer(move |cx| {
                if let Some(panel) = view.upgrade() {
                    panel.update(cx, |panel, cx| panel.undo_multiplan(id, revision, cx));
                }
            });
        });
        self.messages.update(cx, |messages, cx| {
            messages.confirm_with_action(copy::MULTIPLAN_REMOVED, action, cx)
        });
    }

    fn remove_focused_pr(&mut self, cx: &mut Context<Self>) {
        if let Some(edits) = self.multiplan.focused_removal() {
            self.edit_multiplan(self.multiplan.edit_request(edits), false, cx);
        }
    }

    fn open_graph_card(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.multiplan.can_open(id) {
            self.open_multiplan_review(id, cx);
        }
    }

    pub(super) fn multiplan_canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        match pan_zoom_action(&mut self.multiplan.canvas, action) {
            Some(CanvasAction::DragEnd) => {
                if let Some(id) = self.multiplan.end_graph_drag() {
                    self.open_graph_card(&id, cx);
                }
            }
            Some(CanvasAction::Delete) => self.remove_focused_pr(cx),
            Some(CanvasAction::Step(delta)) => self.multiplan.move_graph_focus(if delta < 0 {
                GraphMove::Left
            } else {
                GraphMove::Right
            }),
            Some(
                CanvasAction::Wheel { .. }
                | CanvasAction::Pinch { .. }
                | CanvasAction::Zoom { .. }
                | CanvasAction::DragBegin(_)
                | CanvasAction::DragMove(_)
                | CanvasAction::Jump(_)
                | CanvasAction::Fit
                | CanvasAction::FitWidth
                | CanvasAction::Analyse
                | CanvasAction::OpenRepository
                | CanvasAction::ToggleFold(_)
                | CanvasAction::ToggleHunk(_)
                | CanvasAction::ToggleReviewed(_)
                | CanvasAction::ToggleReviewedFold(_)
                | CanvasAction::Thread(_)
                | CanvasAction::RevealNotes(_)
                | CanvasAction::Range(_)
                | CanvasAction::Resize { .. }
                | CanvasAction::ResetSize(_)
                | CanvasAction::OpenFile(_),
            )
            | None => {}
        }
        self.share_presence(cx);
        cx.notify();
    }

    pub(super) fn open_multiplan_repository(&mut self, cx: &mut Context<Self>) {
        match self.multiplan.repository_action() {
            Ok(Some(action)) => cx.emit(RepositoryActionRequested(action)),
            Ok(None) => {}
            Err(error) => self.report_error(copy::MULTIPLAN_REPOSITORY_ACTION_FAILED, &error, cx),
        }
    }

    pub(super) fn close_multiplan_pr(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.close_approval_pr() {
            self.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_multiplan_confirm(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.toggle_confirmed() {
            self.report_error(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
        }
        cx.notify();
    }

    pub(super) fn approve_multiplan_pr(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.multiplan.approval().and_then(|view| view.target.clone()) else {
            return;
        };
        let runtime = self.runtime.clone();
        let approving = runtime.approve_multiplan(
            target.multiplan_id.clone(),
            target.pr_key,
            target.revision,
            target.content_hash,
        );
        let reloading = runtime.multiplan_analysis(target.multiplan_id);
        self.run_multiplan_action(
            copy::JOB_APPROVING_MULTIPLAN,
            copy::MULTIPLAN_APPROVE_FAILED,
            async move {
                approving.await?;
                reloading.await
            },
            cx,
        );
    }

    pub(super) fn start_multiplan_pr_build(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.multiplan.approval().and_then(|view| view.target.clone()) else {
            return;
        };
        let runtime = self.runtime.clone();
        let starting = runtime.start_multiplan_build(
            target.multiplan_id.clone(),
            target.pr_key,
            target.repository_id,
            target.target_branch,
        );
        let reloading = runtime.multiplan_analysis(target.multiplan_id);
        self.run_multiplan_action(
            copy::JOB_STARTING_MULTIPLAN_BUILD,
            copy::MULTIPLAN_START_FAILED,
            async move {
                ensure_build_started(&starting.await?)?;
                reloading.await
            },
            cx,
        );
    }

    pub(super) fn open_multiplan_pull_request(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.multiplan.approval().filter(|view| view.can_open_pr) else {
            return;
        };
        let Some(target) = view.target.clone() else {
            return;
        };
        if self.multiplan.busy() {
            return;
        }
        match self.multiplan.arm_open_pr() {
            Ok(true) => {}
            Ok(false) => {
                cx.notify();
                return;
            }
            Err(error) => return self.report_error(copy::MULTIPLAN_OPEN_PR_FAILED, &error, cx),
        }
        let runtime = self.runtime.clone();
        let draft = self.multiplan.draft_pr();
        self.run_multiplan_action(
            copy::JOB_OPENING_MULTIPLAN_PR,
            copy::MULTIPLAN_OPEN_PR_FAILED,
            async move {
                let opening = runtime.open_multiplan_pull_request(
                    target.multiplan_id.clone(),
                    target.pr_key,
                    target.revision,
                    target.content_hash,
                    draft,
                );
                ensure_pull_request_created(&opening.await?)?;
                runtime.multiplan_analysis(target.multiplan_id).await
            },
            cx,
        );
    }

    fn delete_multiplan(&mut self, cx: &mut Context<Self>) {
        self.multiplan.set_deleting(false);
        let Some(id) = self.multiplan.current().map(str::to_owned) else {
            return;
        };
        let deleting = self.runtime.delete_multiplan(id);
        self.spawn_tracked(copy::JOB_DELETING_MULTIPLAN, deleting, cx, |panel, outcome, cx| {
            match outcome {
                Ok(()) => {
                    panel.multiplan.summary_load = MultiplanLoad::Idle;
                    panel.open_multiplan(cx);
                }
                Err(error) => panel.report_error(copy::MULTIPLAN_DELETE_FAILED, &error, cx),
            }
        });
        cx.notify();
    }

    pub(super) fn refresh_multiplan_builds(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.multiplan.current().map(str::to_owned) else {
            return;
        };
        let queued = self.runtime.queued_multiplan_builds(id.clone());
        let reloading = self.runtime.multiplan_analysis(id);
        self.run_multiplan_action(
            copy::JOB_REFRESHING_MULTIPLAN_BUILDS,
            copy::MULTIPLAN_REFRESH_FAILED,
            async move {
                queued.await?;
                reloading.await
            },
            cx,
        );
    }

    pub(super) fn multiplan_question_action(
        &mut self,
        action: QuestionAction,
        cx: &mut Context<Self>,
    ) {
        let (label, failure) = match &action {
            QuestionAction::Choose { question, option } => {
                self.multiplan.choose_option(question, option);
                cx.notify();
                return;
            }
            QuestionAction::Answer(_) => {
                (copy::JOB_ANSWERING_MULTIPLAN, copy::MULTIPLAN_ANSWER_FAILED)
            }
            QuestionAction::Reopen(_) => {
                (copy::JOB_REOPENING_MULTIPLAN, copy::MULTIPLAN_REOPEN_FAILED)
            }
            QuestionAction::Accept(_) | QuestionAction::Dismiss(_) => {
                (copy::JOB_RESOLVING_MULTIPLAN, copy::MULTIPLAN_SUGGESTION_FAILED)
            }
        };
        if self.multiplan.busy() {
            return;
        }
        let request = self.multiplan.question_request(&action);
        self.request_multiplan_action(
            label,
            failure,
            request,
            |runtime, (transition, command)| runtime.question_command(transition, command),
            cx,
        );
    }

    pub(super) fn multiplan_ask_action(&mut self, action: AskAction, cx: &mut Context<Self>) {
        match action {
            AskAction::Toggle => {
                self.multiplan.toggle_ask();
                cx.notify();
            }
            AskAction::Submit => {
                if self.multiplan.busy() {
                    return;
                }
                let request = self.multiplan.ask_request();
                self.request_multiplan_action(
                    copy::JOB_ASKING_MULTIPLAN,
                    copy::MULTIPLAN_ASK_FAILED,
                    request,
                    PullRequestRuntime::ask_multiplan_question,
                    cx,
                );
            }
        }
    }

    pub(super) fn toggle_multiplan_agent_questions(&mut self, cx: &mut Context<Self>) {
        if self.multiplan.busy() {
            return;
        }
        let request = self.multiplan.toggle_agent_questions_request();
        self.request_multiplan_action(
            copy::JOB_TOGGLING_MULTIPLAN_AGENT_QUESTIONS,
            copy::MULTIPLAN_AGENT_QUESTIONS_FAILED,
            request,
            |runtime, (id, enabled, revision)| {
                runtime.set_multiplan_agent_questions_enabled(id, enabled, revision)
            },
            cx,
        );
    }

    fn request_multiplan_action<Input, Work>(
        &mut self,
        label: &'static str,
        failure: &'static str,
        request: Result<Input>,
        start: impl FnOnce(&PullRequestRuntime, Input) -> Work,
        cx: &mut Context<Self>,
    ) where
        Work: Future<Output = Result<MultiplanAnalysis>> + 'static,
    {
        match request {
            Ok(input) => {
                let work = start(&self.runtime, input);
                self.run_multiplan_action(label, failure, work, cx);
            }
            Err(error) => self.report_error(failure, &error, cx),
        }
    }

    fn run_multiplan_action(
        &mut self,
        label: &'static str,
        failure: &'static str,
        work: impl Future<Output = Result<MultiplanAnalysis>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.run_multiplan_edit(label, failure, work, |_, _, _| {}, cx);
    }

    fn run_multiplan_edit(
        &mut self,
        label: &'static str,
        failure: &'static str,
        work: impl Future<Output = Result<MultiplanAnalysis>> + 'static,
        settled: impl FnOnce(&mut Self, i64, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.multiplan.set_busy(true) {
            self.report_error(failure, &error, cx);
            return;
        }
        let generation = self.multiplan_generation;
        let work = self.beside_shared(work);
        self.spawn_tracked(label, work, cx, move |panel, outcome, cx| {
            if panel.multiplan_generation != generation {
                return;
            }
            let applied = outcome.and_then(|analysis| {
                panel.multiplan.set_busy(false)?;
                panel.multiplan.set_analysis(&analysis)?;
                Ok(analysis.own.snapshot.multiplan.revision)
            });
            match applied {
                Ok(revision) => {
                    settled(panel, revision, cx);
                    panel.report_new_cycle(cx);
                    panel.mark_multiplan_read(cx);
                    panel.load_multiplan_history(cx);
                    panel.load_multiplan_target(cx);
                }
                Err(error) => {
                    let conflict = failure == copy::MULTIPLAN_EDIT_FAILED
                        && matches!(error, Error::MultiplanRevisionStale { .. });
                    if conflict {
                        panel.multiplan.accept_change();
                    }
                    let summary = if conflict { copy::MULTIPLAN_EDIT_CONFLICT } else { failure };
                    panel.report_error(summary, &error, cx);
                    if let Err(error) = panel.multiplan.set_busy(false) {
                        panel.report_error(failure, &error, cx);
                    }
                    panel.refresh_multiplan(failure != copy::MULTIPLAN_READ_FAILED, cx);
                }
            }
        });
        cx.notify();
    }

    fn report_new_cycle(&mut self, cx: &mut Context<Self>) {
        if let Some(cycle) = self.multiplan.take_new_cycle() {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::MULTIPLAN_CYCLE_FOUND, Some(cycle), cx)
            });
        }
    }

    pub(super) fn drive_presence(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(PRESENCE_TICK_INTERVAL).await;
                let Some(panel) = this.upgrade() else {
                    break;
                };
                let tick = panel.update(cx, |panel, cx| {
                    panel.share_presence(cx);
                    let tab = &panel.multiplan;
                    let programme = tab.held_programme().map(str::to_owned);
                    let shown = tab.current().filter(|_| tab.selected).map(str::to_owned);
                    panel.runtime.team_documents().tick(programme, shown)
                });
                let tick = tick.await;
                panel.update(cx, |panel, cx| panel.apply_presence(tick, cx));
            }
        })
        .detach();
    }

    pub(super) fn drive_members(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let Some(panel) = this.upgrade() else {
                    break;
                };
                let waiting = panel.update(cx, |panel, _| {
                    let occupied = panel.multiplan.presence.occupied();
                    panel.runtime.team_documents().present_members(occupied)
                });
                drop(panel);
                let members = waiting.await;
                let Some(panel) = this.upgrade() else {
                    break;
                };
                let listening = panel.update(cx, |panel, cx| match members {
                    Ok(members) => {
                        match panel.multiplan.presence.set_members(members) {
                            PresenceChange::Unchanged => {}
                            PresenceChange::Moved => {
                                panel.presence_scope.update(cx, |_, cx| cx.notify())
                            }
                            PresenceChange::Listed => cx.notify(),
                        }
                        true
                    }
                    Err(error) => {
                        panel.report_error(copy::MULTIPLAN_PRESENCE_FAILED, &error, cx);
                        false
                    }
                });
                if !listening {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn presence_scope(
        &mut self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let covered = matches!(self.state, PullRequestCardState::Loading);
        let Some(marks) = self.multiplan.presence_marks().filter(|_| !covered) else {
            return Some(Empty.into_any_element());
        };
        let overlay = presence_overlay(
            &marks,
            self.multiplan.canvas.viewport(),
            &self.graph_bounds,
            self.programme_scroll.bounds(),
            &forward(cx.entity(), Self::multiplan_point),
        );
        Some(overlay.into_any_element())
    }

    fn answer_pointer(&mut self, show: bool, cx: &mut Context<Self>) {
        let saving = self.runtime.team_documents().answer_pointer(show);
        self.spawn_tracked(copy::JOB_SAVING_SETTING, saving, cx, |panel, saved, cx| match saved {
            Ok(()) => {
                if panel.multiplan.presence.set_unanswered(false) {
                    cx.notify();
                }
            }
            Err(error) => panel.report_error(copy::SETTINGS_WRITE_FAILED, &error, cx),
        });
    }

    pub(super) fn multiplan_point(&mut self, at: Option<Point2>, cx: &mut Context<Self>) {
        self.multiplan.point_at(at);
        self.share_presence(cx);
    }

    fn share_presence(&mut self, cx: &mut Context<Self>) {
        let own = self.multiplan.own_presence(&self.graph_bounds.get());
        let shown = self.runtime.team_documents().show(own);
        self.report_unshared(shown, cx);
    }

    pub(super) fn share_typing(&mut self, plan: Option<&str>, cx: &mut Context<Self>) {
        let typed = self.runtime.team_documents().typed(plan);
        self.report_unshared(typed, cx);
    }

    fn report_unshared(&mut self, shared: Result<()>, cx: &mut Context<Self>) {
        if let Err(error) = shared {
            let key = MessageKey::bare(PROGRAMME_SERVE_GROUP, MessageKind::PresenceFailed);
            self.messages.update(cx, |messages, cx| {
                let detail = Some(error.to_string());
                messages.push_keyed(key, copy::MULTIPLAN_PRESENCE_FAILED, detail, cx)
            });
        }
    }

    pub(super) fn drive_sync(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let Some(panel) = this.upgrade() else {
                    break;
                };
                let waiting = panel.update(cx, |panel, _| panel.runtime.wait_for_sync());
                drop(panel);
                let result = waiting.await;
                let Some(panel) = this.upgrade() else {
                    break;
                };
                if let Err(error) = result {
                    panel.update(cx, |panel, cx| {
                        panel.report_error(copy::MULTIPLAN_SYNC_FAILED, &error, cx)
                    });
                    break;
                }
                let shared = panel.update(cx, |panel, cx| {
                    if panel.multiplan.selected {
                        panel.refresh_shared(cx);
                    }
                    panel.multiplan.is_shared()
                });
                if shared {
                    continue;
                }
                let (runtime, jobs, messages, programme, repository) =
                    panel.update(cx, |panel, _| {
                        (
                            Arc::clone(&panel.runtime),
                            panel.jobs.clone(),
                            panel.messages.clone(),
                            panel.multiplan.current().map(str::to_owned),
                            panel.multiplan.repositories().into_iter().find_map(|label| label.path),
                        )
                    });
                let (Some(programme), Some(repository)) = (programme, repository) else {
                    continue;
                };
                let syncing = runtime.sync_tick(programme.clone(), PathBuf::from(repository));
                let tick = track(
                    &jobs,
                    &messages,
                    copy::JOB_SYNCING_PROGRAMME,
                    async { syncing?.await },
                    cx,
                )
                .await;
                panel.update(cx, |panel, cx| panel.apply_sync(&programme, tick, cx));
            }
        })
        .detach();
    }

    fn apply_sync(&mut self, programme: &str, tick: Result<SyncTick>, cx: &mut Context<Self>) {
        let (changed, failures, skipped) = match tick {
            Ok(tick) => (tick.changed, tick.failures, tick.skipped),
            Err(error) => (false, vec![error.into()], Vec::new()),
        };
        let skipped_key =
            MessageKey::bare(PROGRAMME_SYNC_SKIPPED_GROUP, MessageKind::TeamDocumentSyncFailed);
        self.messages.update(cx, |messages, cx| {
            messages.report_failures(
                PROGRAMME_SYNC_GROUP,
                MessageKind::TeamDocumentSyncFailed,
                copy::MULTIPLAN_SYNC_FAILED,
                &failures,
                cx,
            );
            if skipped.is_empty() {
                messages.dismiss_group(PROGRAMME_SYNC_SKIPPED_GROUP, cx);
            } else {
                messages.push_keyed_severity(
                    skipped_key,
                    MessageSeverity::Warning,
                    copy::MULTIPLAN_SYNC_SKIPPED,
                    Some(skipped.join("\n")),
                    cx,
                );
            }
        });
        if changed && self.multiplan.current() == Some(programme) {
            self.refresh_multiplan(false, cx);
        }
    }

    fn apply_presence(&mut self, tick: Result<PresenceTick>, cx: &mut Context<Self>) {
        let tick = match tick {
            Ok(tick) => tick,
            Err(error) => {
                PresenceTick { serve_failure: Some(error.into()), ..PresenceTick::default() }
            }
        };
        let PresenceTick { names, pointer_unanswered, serve_failure, peer_failures } = tick;
        let named = self.multiplan.presence.set_peers(names);
        if self.multiplan.presence.set_unanswered(pointer_unanswered) || named {
            cx.notify();
        }
        self.messages.update(cx, |messages, cx| {
            messages.report_failures(
                PROGRAMME_SERVE_GROUP,
                MessageKind::PresenceFailed,
                copy::MULTIPLAN_PRESENCE_FAILED,
                serve_failure.as_slice(),
                cx,
            );
            messages.report_failures(
                PROGRAMME_PRESENCE_GROUP,
                MessageKind::PresenceFailed,
                copy::MULTIPLAN_PRESENCE_FAILED,
                &peer_failures,
                cx,
            );
        });
    }

    fn report_summary_failure(&self, error: &Error, cx: &mut Context<Self>) {
        let key =
            MessageKey::bare(PROGRAMME_SUMMARIES_GROUP, MessageKind::ProgrammeSummariesFailed);
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed(key, copy::MULTIPLAN_LIST_FAILED, Some(error.to_string()), cx)
        });
    }

    fn spawn_multiplan<T: 'static>(
        &self,
        label: &'static str,
        failure: &'static str,
        generation: u64,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        self.spawn_tracked(label, work, cx, move |panel, outcome, cx| {
            if panel.multiplan_generation != generation {
                return;
            }
            match outcome {
                Ok(value) => apply(panel, value, cx),
                Err(error) => {
                    if panel.multiplan.load == MultiplanLoad::Loading {
                        panel.multiplan.load = MultiplanLoad::Failed;
                    }
                    panel.report_error(failure, &error, cx);
                }
            }
        });
    }
}
