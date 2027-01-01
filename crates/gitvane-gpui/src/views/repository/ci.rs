use crate::messages::{MessageCentre, push_failure, push_note};
use crate::views::bind;
use std::rc::Rc;
use std::time::Duration;

use gitvane_core::ci_runs::CiRunRead;
use gitvane_core::stored_reads::{Stored, sign_in_needed};
use gpui::{
    AnyElement, App, AsyncApp, Context, Div, Entity, FocusHandle, ScrollHandle, SharedString, Task,
    WeakEntity, Window,
};
use providers::contract::identity::ProviderKind;
use shared_errors::{Error, Result};
use shared_types::ci_runs::{CiAction, CiJob, CiRunState, CiStep, span_seconds};
use shared_types::provider::{ProviderJobLog, ProviderRepository};
use tokio::sync::mpsc;

use super::{RepositoryState, RepositoryView, guarded_destructive_overlay};
use crate::atoms::ActionHandler;
use crate::copy;
use crate::element_ids::CI_CONFIRMATION;
use crate::jobs::BackgroundJobs;
use crate::model::{
    CheckLog, CiConfirm, CiDialog, CiFilterDraft, CiListPhase, CiRunsModel, CiSelection,
    CiStartForm, CiViewAction, LogSubject, PanZoom, RepositorySubview, UNIT_SCALE, hit_test,
    short_oid,
};
use crate::organisms::{
    CanvasAction, CanvasHandler, CheckLogModal, CiPanel, RerunUi, ReviewAction, ReviewHandler,
    check_log_modal, ci_check_state, ci_panel, ci_start_dialog, discard_confirmation,
    pan_zoom_action,
};
use crate::runtime::{CacheFaults, CiLogRequest, RuntimeFuture};
use crate::theme;
use crate::views::check_log_pane::{CheckJump, CheckLogHost, CheckLogPane};
use crate::views::{open_external, spawn_ci_insights};

const FIRST_PAGE: u32 = 1;

fn job_duration(job: &CiJob) -> Option<SharedString> {
    let seconds = span_seconds(job.started_at, job.finished_at)?;
    Some(copy::elapsed_label(Duration::from_secs(seconds)).into())
}

fn joined<const N: usize>(parts: [Option<String>; N]) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join("  ")
}

pub(super) struct CiView {
    pub(super) model: CiRunsModel,
    linked: Option<(String, String)>,
    canvas: PanZoom,
    bounds: crate::model::CanvasBounds,
    canvas_focus: FocusHandle,
    list_scroll: ScrollHandle,
    log: CheckLogPane<LogSubject>,
    dialog_focus: FocusHandle,
    dialog_focus_pending: bool,
    ticks: Option<Task<()>>,
    seen: bool,
    pub(super) branch_insights: Option<crate::model::CiInsightsBody>,
    insights_generation: u64,
}

impl CiView {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            model: CiRunsModel::default(),
            linked: None,
            canvas: PanZoom::with_fit_max(UNIT_SCALE),
            bounds: Default::default(),
            canvas_focus: cx.focus_handle(),
            list_scroll: ScrollHandle::new(),
            log: CheckLogPane::new(cx.focus_handle()),
            dialog_focus: cx.focus_handle(),
            dialog_focus_pending: false,
            ticks: None,
            seen: false,
            branch_insights: None,
            insights_generation: 0,
        }
    }

    pub(super) fn leave(&mut self) {
        self.ticks = None;
        self.model.dialog = None;
        self.log.close();
    }
}

impl CheckLogHost for RepositoryView {
    type Subject = LogSubject;

    fn log_pane(&mut self) -> &mut CheckLogPane<LogSubject> {
        &mut self.ci.log
    }

    fn log_tracking(&self) -> (Entity<BackgroundJobs>, Entity<MessageCentre>) {
        (self.jobs.clone(), self.messages.clone())
    }

    fn request_check_log(
        &mut self,
        job_id: String,
        searched: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<RuntimeFuture<ProviderJobLog>> {
        let repository = self.repository_pull_requests.repository()?.clone();
        let session = self.ci.model.session.clone();
        let selected = self.ci.model.selected.as_ref();
        let finished_at = selected
            .and_then(|selected| selected.job_by_id(&job_id))
            .filter(|job| !job.state.active())
            .and_then(|job| job.finished_at);
        let faults = self.cache_faults(cx);
        let request = CiLogRequest { job_id, searched, finished_at };
        Some(self.runtime.ci_job_log(repository, session, request, faults))
    }
}

impl RepositoryView {
    pub(super) fn show_ci(&mut self, cx: &mut Context<Self>) {
        self.sync_ci_link();
        self.ci.model.list_failing = false;
        self.ci.model.run_failing = false;
        if self.ci.model.session.is_some() {
            if self.ci.model.runs.is_empty() {
                self.ci.model.phase = CiListPhase::Loading;
                self.load_stored_ci_runs(cx);
            }
            self.load_ci_runs(FIRST_PAGE, false, cx);
            self.load_ci_run(false, cx);
        } else {
            self.connect_ci(cx);
        }
        self.start_ci_ticks(cx);
    }

    pub(super) fn show_commit_ci(&mut self, oid: String, cx: &mut Context<Self>) {
        self.ci.model.draft = CiFilterDraft { commit: oid, ..CiFilterDraft::default() };
        self.ci.model.apply_filter();
        self.show_subview(RepositorySubview::Ci, cx);
    }

    fn sync_ci_link(&mut self) -> bool {
        let linked = self
            .repository_pull_requests
            .repository()
            .map(|linked| (linked.connection_id.clone(), linked.remote_id.clone()));
        let changed = match &linked {
            Some(_) => linked != self.ci.linked,
            None => self.ci.linked.is_some() && self.repository_pull_requests.settled_unlinked(),
        };
        if changed {
            self.ci.linked = linked;
            self.ci.model.disconnect();
            self.ci.branch_insights = None;
            self.ci.insights_generation += 1;
            self.ci.log.close();
        }
        changed
    }

    fn connect_ci(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository_pull_requests.repository().cloned() else {
            self.ci.model.phase = CiListPhase::Unlinked;
            return;
        };
        if self.ci.model.runs.is_empty() {
            self.ci.model.phase = CiListPhase::Loading;
            self.load_stored_ci_runs(cx);
        }
        let generation = self.ci.model.generation();
        let connecting = self.runtime.ci_session(repository);
        self.spawn_loading(
            copy::COMMON_LOADING_CI_RUNS,
            connecting,
            cx,
            move |view, outcome, cx| {
                if view.ci.model.generation() != generation {
                    return;
                }
                match outcome {
                    Ok(session) => {
                        view.ci.model.session = Some(session);
                        view.load_ci_runs(FIRST_PAGE, false, cx);
                    }
                    Err(error) => {
                        view.ci.model.fail_connect(generation);
                        view.note_ci_sign_in(generation, &error);
                        view.report_operation_error(copy::CI_LOAD_FAILED, &error, cx);
                    }
                }
            },
        );
    }

    pub(super) fn cache_faults(&self, cx: &mut Context<Self>) -> CacheFaults {
        let (faults, mut arrivals) = mpsc::unbounded_channel::<(&'static str, Error)>();
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some((summary, error)) = arrivals.recv().await {
                push_failure(&messages, summary, &error, cx);
            }
        })
        .detach();
        faults
    }

    fn note_ci_sign_in(&mut self, generation: u64, error: &Error) {
        if sign_in_needed(error) {
            self.ci.model.require_sign_in(generation);
        }
    }

    fn load_stored_ci_runs(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository_pull_requests.repository().cloned() else {
            return;
        };
        let loading = self.runtime.stored_ci_runs(repository, self.ci.model.applied.clone());
        self.restore_stored_ci(loading, CiRunsModel::apply_stored_page, |_, _| {}, cx);
    }

    fn open_ci_run(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(repository) = self.repository_pull_requests.repository().cloned() else {
            self.load_ci_run(false, cx);
            return;
        };
        let loading = self.runtime.stored_ci_run(repository, id);
        let then = |view: &mut Self, cx: &mut Context<Self>| view.load_ci_run(false, cx);
        self.restore_stored_ci(loading, CiRunsModel::apply_stored_run, then, cx);
    }

    fn restore_stored_ci<T: 'static>(
        &mut self,
        loading: RuntimeFuture<Option<Stored<T>>>,
        apply: fn(&mut CiRunsModel, u64, T, i64),
        then: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        let generation = self.ci.model.generation();
        self.spawn_restore(loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(Some(stored)) => {
                    let fetched = stored.fetched_at_millis;
                    apply(&mut view.ci.model, generation, stored.value, fetched)
                }
                Ok(None) => {}
                Err(error) => {
                    view.report_operation_error(copy::STORED_COPY_READ_FAILED, &error, cx)
                }
            }
            then(view, cx);
            cx.notify();
        });
    }

    fn load_ci_runs(&mut self, page: u32, quiet: bool, cx: &mut Context<Self>) {
        let model = &self.ci.model;
        let Some(session) = model.session.clone() else {
            return;
        };
        let generation = model.generation();
        let validator = model.validator.clone().filter(|_| quiet);
        let faults = self.cache_faults(cx);
        let loading = self.runtime.ci_runs(session, model.applied.clone(), page, validator, faults);
        let apply = move |view: &mut Self, outcome: Result<_>, cx: &mut Context<Self>| {
            match outcome {
                Ok(fetched) => {
                    view.ci.model.apply_page(generation, page, quiet, fetched);
                }
                Err(error) => {
                    view.note_ci_sign_in(generation, &error);
                    let told = quiet && view.ci.model.list_failing;
                    if view.ci.model.fail_page(generation) && !told {
                        view.ci.model.list_failing = true;
                        view.report_operation_error(copy::CI_LOAD_FAILED, &error, cx);
                    }
                }
            }
            cx.notify();
        };
        if quiet {
            self.spawn_restore(loading, cx, apply);
        } else {
            self.spawn_loading(copy::COMMON_LOADING_CI_RUNS, loading, cx, apply);
        }
    }

    fn load_ci_run(&mut self, quiet: bool, cx: &mut Context<Self>) {
        let model = &self.ci.model;
        if model.settled() {
            return;
        }
        let Some((session, selected)) = model.session.clone().zip(model.selected.as_ref()) else {
            return;
        };
        let generation = model.generation();
        let id = selected.id.clone();
        let planned = selected.plan.is_some();
        let known = selected.snapshot.clone();
        let reported = known.as_ref().and_then(|known| known.detail.problem.clone());
        let plan = selected.plan.clone();
        let faults = self.cache_faults(cx);
        let loading = self.runtime.ci_run(session, id.clone(), known, plan, faults);
        let apply = move |view: &mut Self, outcome: Result<CiRunRead>, cx: &mut Context<Self>| {
            match outcome {
                Ok(read) => {
                    let problem = match &read {
                        CiRunRead::Fresh { plan, .. } if !planned => plan.problem.clone(),
                        CiRunRead::Fresh { .. } | CiRunRead::Gone | CiRunRead::Unchanged => None,
                    };
                    let partial = match &read {
                        CiRunRead::Fresh { snapshot, .. } => snapshot.detail.problem.clone(),
                        CiRunRead::Gone | CiRunRead::Unchanged => None,
                    };
                    let gone = read == CiRunRead::Gone;
                    if !view.ci.model.apply_run(generation, &id, read) {
                        return;
                    }
                    if let Some(problem) = problem {
                        push_note(&view.messages, copy::CI_GRAPH_FAILED, Some(problem), cx);
                    }
                    if let Some(partial) =
                        partial.filter(|partial| reported.as_ref() != Some(partial))
                    {
                        push_note(&view.messages, copy::CI_RUN_PARTIAL, Some(partial), cx);
                    }
                    if gone {
                        push_note(&view.messages, copy::CI_RUN_REMOVED, None, cx);
                        view.ci.log.close();
                        view.load_ci_runs(FIRST_PAGE, false, cx);
                    }
                    view.settle_ci_log(cx);
                    view.load_ci_steps(cx);
                }
                Err(error) => {
                    view.note_ci_sign_in(generation, &error);
                    if !(quiet && view.ci.model.run_failing) {
                        view.ci.model.run_failing = true;
                        view.report_operation_error(copy::CI_RUN_FAILED, &error, cx);
                    }
                }
            }
            cx.notify();
        };
        if quiet {
            self.spawn_restore(loading, cx, apply);
        } else {
            self.spawn_loading(copy::CI_JOB_LOADING_RUN, loading, cx, apply);
        }
    }

    fn start_ci_ticks(&mut self, cx: &mut Context<Self>) {
        if self.ci.ticks.is_some() {
            return;
        }
        self.ci.ticks = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(theme::CI_REFRESH_INTERVAL).await;
                let Some(view) = this.upgrade() else {
                    break;
                };
                view.update(cx, |view, cx| view.ci_tick(cx));
            }
        }));
    }

    fn ci_tick(&mut self, cx: &mut Context<Self>) {
        if self.subview != RepositorySubview::Ci {
            self.ci.ticks = None;
            return;
        }
        if !std::mem::take(&mut self.ci.seen) {
            cx.notify();
            return;
        }
        self.load_ci_runs(FIRST_PAGE, true, cx);
        if self.ci.model.selected.as_mut().is_some_and(CiSelection::take_poll) {
            self.load_ci_run(true, cx);
        }
        cx.notify();
    }

    fn load_ci_steps(&mut self, cx: &mut Context<Self>) {
        let model = &self.ci.model;
        let Some((session, selected)) = model.session.clone().zip(model.selected.as_ref()) else {
            return;
        };
        let Some(job) = selected.picked_job().filter(|job| job.steps.is_empty()) else {
            return;
        };
        if session.kind() != ProviderKind::Forgejo {
            return;
        }
        let generation = model.generation();
        let job_id = job.id.clone();
        let loading = self.runtime.ci_job_steps(session, job_id.clone());
        self.spawn_restore(loading, cx, move |view, outcome: Result<Vec<CiStep>>, cx| {
            if view.ci.model.generation() != generation {
                return;
            }
            match outcome {
                Ok(steps) => {
                    if let Some(selected) = &mut view.ci.model.selected {
                        selected.steps = Some((job_id, steps));
                    }
                    view.sync_ci_log_steps();
                }
                Err(error) => view.report_operation_error(copy::CI_STEPS_FAILED, &error, cx),
            }
            cx.notify();
        });
    }

    fn sync_ci_log_steps(&mut self) {
        let selected = self.ci.model.selected.as_ref();
        let Some(log) = self.ci.log.detail.log_mut() else {
            return;
        };
        let job = selected.zip(selected.and_then(|selected| selected.job_by_id(log.job_id())));
        if let Some((selected, job)) = job {
            let steps = selected.steps_of(job);
            if !steps.is_empty() {
                log.set_steps(steps.to_vec());
            }
        }
    }

    fn settle_ci_log(&mut self, cx: &mut Context<Self>) {
        self.sync_ci_log_steps();
        let job_id = self.ci.log.detail.log().map(CheckLog::job_id);
        let selected = self.ci.model.selected.as_ref();
        let job = selected.zip(job_id).and_then(|(selected, id)| selected.job_by_id(id));
        let Some((state, duration)) = job.map(|job| (job.state, job_duration(job))) else {
            return;
        };
        if let Some((subject, _)) = &mut self.ci.log.detail.0 {
            subject.state = ci_check_state(state);
            subject.duration = duration;
        }
        self.settle_check_log(state.active(), cx);
    }

    pub(super) fn prepare_ci(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.subview != RepositorySubview::Ci {
            return;
        }
        self.ci.seen = self.settings.tab().is_none();
        let relinked = self.sync_ci_link();
        let unlinked = self.ci.model.phase == CiListPhase::Unlinked
            && self.repository_pull_requests.repository().is_some();
        if relinked || unlinked {
            self.connect_ci(cx);
        }
        if let Some(selected) = &self.ci.model.selected {
            let area = self.ci.bounds.get();
            self.ci.canvas.settle(&selected.id, (area.width, area.height), selected.scene.bounds);
        }
        if std::mem::take(&mut self.ci.dialog_focus_pending) {
            window.focus(&self.ci.dialog_focus, cx);
        }
        if self.ci.seen && self.ci.log.detail.0.is_some() {
            self.prepare_check_log(window, cx);
        }
    }

    pub(super) fn ci_panel(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_action = bind(&entity, Self::ci_action);
        let on_canvas: CanvasHandler = bind(&entity, Self::ci_canvas_action);
        let links = self.title_links(&cx.entity());
        let props = CiPanel {
            links: Some(&links),
            model: &self.ci.model,
            canvas: &self.ci.canvas,
            bounds: &self.ci.bounds,
            focus: &self.ci.canvas_focus,
            list_scroll: &self.ci.list_scroll,
        };
        ci_panel(&props, &on_action, &on_canvas)
    }

    fn ci_canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        if matches!(pan_zoom_action(&mut self.ci.canvas, action), Some(CanvasAction::DragEnd))
            && let Some(click) = self.ci.canvas.end_drag()
        {
            let world = self.ci.canvas.viewport().to_world(click);
            if let Some(selected) = &mut self.ci.model.selected {
                let slot = hit_test(&selected.scene.nodes, world);
                selected.job = slot
                    .and_then(|slot| selected.detail()?.jobs.get(slot))
                    .map(|job| job.id.clone());
            }
            self.load_ci_steps(cx);
        }
        cx.notify();
    }

    pub(super) fn ci_action(&mut self, action: CiViewAction, cx: &mut Context<Self>) {
        match action {
            CiViewAction::Reload => {
                self.sync_ci_link();
                self.ci.model.validator = None;
                self.show_ci(cx);
            }
            CiViewAction::ApplyFilter => {
                self.ci.model.apply_filter();
                self.show_ci(cx);
            }
            CiViewAction::ClearFilter => {
                self.ci.model.draft = CiFilterDraft::default();
                self.ci.model.apply_filter();
                self.show_ci(cx);
            }
            CiViewAction::EditBranch(value) => self.ci.model.draft.branch = value,
            CiViewAction::EditWorkflow(value) => self.ci.model.draft.workflow = value,
            CiViewAction::EditCommit(value) => self.ci.model.draft.commit = value,
            CiViewAction::FilterState(state) => self.filter_ci_state(state, cx),
            CiViewAction::LoadMore => {
                if let Some(page) = self.ci.model.next_page {
                    self.load_ci_runs(page, false, cx);
                }
            }
            CiViewAction::Select(id) => {
                self.ci.model.select(id.clone());
                self.open_ci_run(id, cx);
            }
            CiViewAction::CloseRun => self.ci.model.selected = None,
            CiViewAction::ShowCommit(oid) => {
                self.show_subview(RepositorySubview::History, cx);
                self.reveal_commit(&oid, cx);
            }
            CiViewAction::OpenUrl(url) => open_external(
                Ok(Some(url)),
                copy::REVIEW_CHECK_OPEN_FAILED,
                &self.messages,
                None,
                cx,
            ),
            CiViewAction::PickJob(id) => {
                if let Some(selected) = &mut self.ci.model.selected {
                    selected.job = Some(id);
                }
                self.load_ci_steps(cx);
            }
            CiViewAction::OpenLog(id) => self.open_ci_log(&id, cx),
            CiViewAction::Ask(action) => self.ask_ci(action),
            CiViewAction::Confirm => self.confirm_ci(cx),
            CiViewAction::Dismiss => {
                self.ci.model.dialog = match self.ci.model.dialog.take() {
                    Some(CiDialog::ConfirmStart(form)) => Some(CiDialog::Start(form)),
                    Some(CiDialog::Start(_) | CiDialog::Confirm(_)) | None => None,
                };
            }
            CiViewAction::OpenStart => self.open_ci_start(),
            CiViewAction::EditReference(value) => self.edit_ci_start(|form| {
                if form.reference != value {
                    *form = CiStartForm { reference: value, ..CiStartForm::default() };
                }
            }),
            CiViewAction::LoadWorkflows => self.load_ci_workflows(cx),
            CiViewAction::ChooseWorkflow(position) => self.edit_ci_start(|form| {
                form.chosen = Some(position);
                form.values.clear();
            }),
            CiViewAction::SetInput(name, value) => self.edit_ci_start(|form| {
                form.values.insert(name, value);
            }),
            CiViewAction::SubmitStart => {
                self.ci.model.dialog = match self.ci.model.dialog.take() {
                    Some(CiDialog::Start(form)) if form.complete() => {
                        Some(CiDialog::ConfirmStart(form))
                    }
                    other => other,
                };
                self.ci.dialog_focus_pending = true;
            }
        }
        cx.notify();
    }

    fn ask_ci(&mut self, action: CiAction) {
        let selected = self.ci.model.selected.as_ref();
        if let Some(run) = selected.and_then(|selected| selected.detail()).map(|d| d.run.clone()) {
            self.open_ci_dialog(CiDialog::Confirm(Box::new(CiConfirm { action, run })));
        }
    }

    fn filter_ci_state(&mut self, state: Option<CiRunState>, cx: &mut Context<Self>) {
        self.ci.model.draft.state = state;
        self.ci.model.apply_filter();
        self.show_ci(cx);
    }

    fn open_ci_dialog(&mut self, dialog: CiDialog) {
        self.ci.model.dialog = Some(dialog);
        self.ci.dialog_focus_pending = true;
    }

    fn open_ci_start(&mut self) {
        let current = match &self.state {
            RepositoryState::Ready(data) => data.current_branch().map(str::to_owned),
            RepositoryState::Loading
            | RepositoryState::Remote
            | RepositoryState::Unavailable(_)
            | RepositoryState::Failed(_) => None,
        };
        let mut form = CiStartForm::default();
        if let Some(reference) = self.ci.model.applied.branch.clone().or(current) {
            form.reference = reference;
        }
        self.open_ci_dialog(CiDialog::Start(form));
    }

    fn edit_ci_start(&mut self, edit: impl FnOnce(&mut CiStartForm)) {
        if let Some(CiDialog::Start(form)) = &mut self.ci.model.dialog {
            edit(form);
        }
    }

    fn load_ci_workflows(&mut self, cx: &mut Context<Self>) {
        let session = self.ci.model.session.clone();
        let Some((session, CiDialog::Start(form))) = session.zip(self.ci.model.dialog.as_mut())
        else {
            return;
        };
        form.loading = true;
        let reference = form.reference.clone();
        let loading = self.runtime.ci_workflows(session, reference.clone());
        self.spawn_loading(
            copy::CI_JOB_LOADING_WORKFLOWS,
            loading,
            cx,
            move |view, outcome, cx| {
                let Some(CiDialog::Start(form)) = &mut view.ci.model.dialog else {
                    return;
                };
                if form.reference != reference {
                    return;
                }
                form.loading = false;
                match outcome {
                    Ok(listed) => {
                        for problem in &listed.problems {
                            push_note(
                                &view.messages,
                                copy::CI_WORKFLOW_UNREADABLE,
                                Some(problem.clone()),
                                cx,
                            );
                        }
                        form.chosen = (listed.workflows.len() == 1).then_some(0);
                        form.listed = Some(listed);
                    }
                    Err(error) => {
                        view.report_operation_error(copy::CI_WORKFLOWS_FAILED, &error, cx)
                    }
                }
            },
        );
    }

    fn confirm_ci(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.ci.model.session.clone() else {
            return;
        };
        let awaits = matches!(self.ci.model.dialog, Some(CiDialog::Confirm(_)));
        let (failure, sending) = match self.ci.model.dialog.take() {
            Some(CiDialog::Confirm(confirm)) => {
                let CiConfirm { action, run } = *confirm;
                (copy::CI_ACTION_FAILED, self.runtime.ci_act(session, action, run.id))
            }
            Some(CiDialog::ConfirmStart(form)) => {
                let Some(workflow) = form.workflow() else {
                    return;
                };
                let id = workflow.id.clone();
                let values = form.start_values();
                let commit = form.listed.map(|listed| listed.commit);
                let sending = self.runtime.ci_start(session, id, form.reference, commit, values);
                (copy::CI_START_FAILED, sending)
            }
            other => {
                self.ci.model.dialog = other;
                return;
            }
        };
        self.ci.model.sending = true;
        self.spawn_loading(copy::CI_JOB_SENDING, sending, cx, move |view, outcome, cx| {
            view.ci.model.sending = false;
            match outcome {
                Ok(()) => {
                    push_note(&view.messages, copy::CI_REQUESTED, None, cx);
                    if let Some(selected) = view.ci.model.selected.as_mut().filter(|_| awaits) {
                        selected.await_change();
                    }
                    view.load_ci_runs(FIRST_PAGE, false, cx);
                    view.load_ci_run(false, cx);
                }
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
        });
    }

    fn open_ci_log(&mut self, job_id: &str, cx: &mut Context<Self>) {
        let selected = self.ci.model.selected.as_ref();
        let Some((detail, job)) =
            selected.and_then(|selected| selected.detail().zip(selected.job_by_id(job_id)))
        else {
            return;
        };
        let subject = LogSubject {
            job_id: None,
            name: job.name.clone().into(),
            state: ci_check_state(job.state),
            workflow: Some(detail.run.name.clone().into()),
            url: job.web_url.clone(),
            attempt: detail.run.attempt,
            duration: job_duration(job),
            excerpt: None,
            rerunnable: false,
        };
        let log = CheckLog::new(job.id.clone(), job.state.active());
        self.show_check_log(subject, Some(log), CheckJump::AtTop, cx);
        self.sync_ci_log_steps();
    }

    fn ci_log_action(&mut self, action: ReviewAction, cx: &mut Context<Self>) {
        self.check_log_action(action, cx);
        cx.notify();
    }

    pub(super) fn ci_overlays(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if self.subview != RepositorySubview::Ci {
            return overlays;
        }
        let entity = cx.entity();
        let on_action: ActionHandler<CiViewAction> = bind(&entity, Self::ci_action);
        if let Some(((subject, log), find)) =
            self.ci.log.detail.0.as_ref().zip(self.ci.log.find_state())
        {
            let on_log: ReviewHandler = bind(&entity, Self::ci_log_action);
            overlays.push(check_log_modal(
                &CheckLogModal {
                    subject,
                    log: log.as_ref(),
                    rerun: RerunUi { in_flight: false, confirming: None },
                    focus: &self.ci.log.focus,
                    find,
                    scroll: &self.ci.log.scroll,
                },
                &on_log,
            ));
        }
        let confirming = match &self.ci.model.dialog {
            Some(CiDialog::Start(form)) => {
                overlays.push(ci_start_dialog(form, &self.ci.dialog_focus, &on_action));
                None
            }
            Some(CiDialog::Confirm(confirm)) => {
                let CiConfirm { action, run } = confirm.as_ref();
                let (title, label) = match action {
                    CiAction::RerunAll => (copy::CI_CONFIRM_RERUN_ALL, copy::CI_RERUN_ALL),
                    CiAction::RerunFailed => (copy::CI_CONFIRM_RERUN_FAILED, copy::CI_RERUN_FAILED),
                    CiAction::Cancel => (copy::CI_CONFIRM_CANCEL, copy::COMMON_CANCEL_RUN),
                    CiAction::Start => (copy::CI_CONFIRM_START, copy::CI_START),
                };
                let number = run.number.map(|number| format!("#{number}"));
                let parts = [
                    Some(run.name.clone()),
                    number,
                    run.ref_name.clone(),
                    Some(short_oid(&run.head_oid)),
                ];
                Some((title, joined(parts), label))
            }
            Some(CiDialog::ConfirmStart(form)) => {
                let parts = [
                    form.workflow().map(|workflow| workflow.name.clone()),
                    Some(form.reference.clone()),
                    form.listed.as_ref().map(|listed| short_oid(&listed.commit)),
                ];
                Some((copy::CI_CONFIRM_START, joined(parts), copy::CI_START))
            }
            None => None,
        };
        if let Some((title, subject, label)) = confirming {
            let confirm = Rc::clone(&on_action);
            let cancel = Rc::clone(&on_action);
            let panel = discard_confirmation(
                CI_CONFIRMATION,
                title.as_str(),
                &subject,
                copy::CI_CONFIRM_WARNING.as_str(),
                label.as_str(),
                Box::new(move |_, _, cx| confirm(CiViewAction::Confirm, cx)),
                Box::new(move |_, _, cx| cancel(CiViewAction::Dismiss, cx)),
            );
            overlays.push(guarded_destructive_overlay(
                panel,
                &self.ci.dialog_focus,
                cx,
                |view, _, cx| view.ci_action(CiViewAction::Dismiss, cx),
            ));
        }
        overlays
    }

    pub(super) fn load_branch_ci(&mut self, cx: &mut Context<Self>) {
        self.sync_ci_link();
        if self.repository_pull_requests.ci().is_some() {
            return;
        }
        let branch = match &self.state {
            RepositoryState::Ready(data) => data.current_branch().map(str::to_owned),
            RepositoryState::Loading
            | RepositoryState::Remote
            | RepositoryState::Unavailable(_)
            | RepositoryState::Failed(_) => None,
        };
        let repository: Option<ProviderRepository> =
            self.repository_pull_requests.repository().cloned();
        let Some((repository, branch)) = repository.zip(branch) else {
            return;
        };
        self.ci.insights_generation += 1;
        let generation = self.ci.insights_generation;
        let loading = self.runtime.repository_branch_ci_insights(repository, branch);
        spawn_ci_insights(
            self.jobs.clone(),
            self.messages.clone(),
            loading,
            cx,
            move |view: &mut Self, outcome, cx| {
                if view.ci.insights_generation != generation {
                    return;
                }
                match outcome {
                    Ok(body) => view.ci.branch_insights = Some(body),
                    Err(error) => {
                        view.report_operation_error(copy::CI_LOAD_FAILED, &error, cx);
                    }
                }
            },
        );
    }
}
