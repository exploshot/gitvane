use std::rc::Rc;

use gitvane_core::ci_runs::CiRunRead;
use gpui::{
    AnyElement, App, AsyncApp, Context, Div, FocusHandle, ScrollHandle, Task, WeakEntity, Window,
    point, px,
};
use shared_errors::{Error, Result};
use shared_types::ci_runs::{CiAction, CiRunFilter, CiRunState};
use shared_types::provider::ProviderRepository;

use super::operations::push_note;
use super::{RepositoryState, RepositoryView, guarded_destructive_overlay};
use crate::atoms::{ActionHandler, SearchInput};
use crate::copy;
use crate::element_ids::CI_CONFIRMATION;
use crate::model::{
    CheckDetail, CheckDuration, CheckLog, CiDialog, CiListPhase, CiRunsModel, CiStartForm,
    CiViewAction, PanZoom, RepositorySubview, ReviewCheck, ReviewCheckState, UNIT_SCALE, hit_test,
};
use crate::organisms::{
    CanvasAction, CanvasHandler, CheckLogModal, CiPanel, RerunUi, ReviewAction, ReviewHandler,
    check_log_modal, ci_panel, ci_start_dialog, discard_confirmation, pan_zoom_action,
};
use crate::theme;
use crate::views::{
    apply_log_reveal, copy_log_to_clipboard, open_external, spawn_ci_insights, toggle_log_wrap,
};

const FIRST_PAGE: u32 = 1;

pub(super) struct CiView {
    model: CiRunsModel,
    linked: Option<(String, String)>,
    canvas: PanZoom,
    bounds: crate::model::CanvasBounds,
    canvas_focus: FocusHandle,
    list_scroll: ScrollHandle,
    log: CheckDetail,
    log_generation: u64,
    log_scroll: ScrollHandle,
    log_focus: FocusHandle,
    log_focus_pending: bool,
    find: Option<SearchInput>,
    find_focus_pending: bool,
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
            log: CheckDetail::default(),
            log_generation: 0,
            log_scroll: ScrollHandle::new(),
            log_focus: cx.focus_handle(),
            log_focus_pending: false,
            find: None,
            find_focus_pending: false,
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
        self.close_log();
    }

    fn close_log(&mut self) {
        self.log_generation += 1;
        self.log = CheckDetail::default();
    }
}

impl RepositoryView {
    pub(super) fn show_ci(&mut self, cx: &mut Context<Self>) {
        self.sync_ci_link();
        if self.ci.model.session.is_some() {
            self.load_ci_runs(FIRST_PAGE, false, cx);
            self.load_ci_run(false, cx);
        } else {
            self.connect_ci(cx);
        }
        self.start_ci_ticks(cx);
    }

    pub(super) fn show_commit_ci(&mut self, oid: String, cx: &mut Context<Self>) {
        self.ci.model.draft = CiRunFilter { commit: Some(oid), ..CiRunFilter::default() };
        self.ci.model.apply_filter();
        self.show_subview(RepositorySubview::Ci, cx);
    }

    fn sync_ci_link(&mut self) {
        let linked = self
            .repository_pull_requests
            .repository()
            .map(|linked| (linked.connection_id.clone(), linked.remote_id.clone()));
        if linked != self.ci.linked {
            self.ci.linked = linked;
            self.ci.model.disconnect();
            self.ci.branch_insights = None;
            self.ci.close_log();
        }
    }

    fn connect_ci(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository_pull_requests.repository().cloned() else {
            self.ci.model.phase = CiListPhase::Unlinked;
            return;
        };
        self.ci.model.phase = CiListPhase::Loading;
        let generation = self.ci.model.generation();
        let connecting = self.runtime.ci_session(repository);
        self.spawn_loading(copy::CI_JOB_LOADING, connecting, cx, move |view, outcome, cx| {
            if view.ci.model.generation() != generation {
                return;
            }
            match outcome {
                Ok(session) => {
                    view.ci.model.session = Some(session);
                    view.load_ci_runs(FIRST_PAGE, false, cx);
                }
                Err(error) => {
                    view.ci.model.phase = CiListPhase::Failed;
                    view.report_operation_error(copy::CI_LOAD_FAILED, &error, cx);
                }
            }
        });
    }

    fn load_ci_runs(&mut self, page: u32, quiet: bool, cx: &mut Context<Self>) {
        let model = &self.ci.model;
        let Some(session) = model.session.clone() else {
            return;
        };
        let generation = model.generation();
        let validator = model.validator.clone().filter(|_| quiet);
        let loading = self.runtime.ci_runs(session, model.applied.clone(), page, validator);
        let apply = move |view: &mut Self, outcome: Result<_>, cx: &mut Context<Self>| {
            match outcome {
                Ok(fetched) => {
                    view.ci.model.apply_page(generation, page, fetched);
                }
                Err(error) => {
                    if view.ci.model.fail_page(generation) {
                        view.report_operation_error(copy::CI_LOAD_FAILED, &error, cx);
                    }
                }
            }
            cx.notify();
        };
        if quiet {
            self.spawn_restore(loading, cx, apply);
        } else {
            self.spawn_loading(copy::CI_JOB_LOADING, loading, cx, apply);
        }
    }

    fn load_ci_run(&mut self, quiet: bool, cx: &mut Context<Self>) {
        let model = &self.ci.model;
        let Some((session, selected)) = model.session.clone().zip(model.selected.as_ref()) else {
            return;
        };
        let generation = model.generation();
        let id = selected.id.clone();
        let planned = selected.plan.is_some();
        let validator = selected.validator.clone().filter(|_| quiet && selected.finished());
        let loading = self.runtime.ci_run(session, id.clone(), validator, selected.plan.clone());
        let apply = move |view: &mut Self, outcome: Result<CiRunRead>, cx: &mut Context<Self>| {
            match outcome {
                Ok(read) => {
                    let problem = match &read {
                        CiRunRead::Fresh { plan, .. } if !planned => plan.problem.clone(),
                        CiRunRead::Fresh { .. } | CiRunRead::Gone | CiRunRead::Unchanged => None,
                    };
                    let gone = read == CiRunRead::Gone;
                    if !view.ci.model.apply_run(generation, &id, read) {
                        return;
                    }
                    if let Some(problem) = problem {
                        push_note(&view.messages, copy::CI_GRAPH_FAILED, Some(problem), cx);
                    }
                    if gone {
                        push_note(&view.messages, copy::CI_RUN_REMOVED, None, cx);
                        view.ci.close_log();
                        view.load_ci_runs(FIRST_PAGE, false, cx);
                    }
                }
                Err(error) => view.report_operation_error(copy::CI_RUN_FAILED, &error, cx),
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
        if !std::mem::take(&mut self.ci.seen) {
            cx.notify();
            return;
        }
        self.load_ci_runs(FIRST_PAGE, true, cx);
        let unfinished = self
            .ci
            .model
            .selected
            .as_ref()
            .is_some_and(|selected| !selected.gone && !selected.finished());
        if unfinished {
            self.load_ci_run(true, cx);
        }
        if self.ci.log.log_mut().is_some_and(|log| log.running()) {
            let searched = self.ci.log.log().and_then(|log| log.searched().map(str::to_owned));
            self.load_ci_log(searched, cx);
        }
        cx.notify();
    }

    pub(super) fn prepare_ci(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.subview != RepositorySubview::Ci {
            return;
        }
        self.ci.seen = self.settings.tab().is_none();
        if self.ci.model.phase == CiListPhase::Unlinked
            && self.repository_pull_requests.repository().is_some()
        {
            self.sync_ci_link();
            self.connect_ci(cx);
        }
        if let Some(selected) = &self.ci.model.selected {
            let area = self.ci.bounds.get();
            self.ci.canvas.settle(&selected.id, (area.width, area.height), selected.scene.bounds);
        }
        if std::mem::take(&mut self.ci.dialog_focus_pending) {
            window.focus(&self.ci.dialog_focus, cx);
        }
        let Some(log) = self.ci.log.log_mut() else {
            return;
        };
        let find = self.ci.find.get_or_insert_with(|| {
            SearchInput::with_enter(
                copy::REVIEW_CHECK_LOG_FIND_PLACEHOLDER,
                window,
                cx,
                |view: &mut Self, query, _, cx| {
                    if let Some(log) = view.ci.log.log_mut() {
                        log.find_mut().set_query(query);
                    }
                    cx.notify();
                },
                |view: &mut Self, forward, cx| {
                    view.submit_ci_find(forward, cx);
                    cx.notify();
                },
            )
        });
        find.sync(log.find().query(), window, cx);
        if std::mem::take(&mut self.ci.log_focus_pending) {
            window.focus(&self.ci.log_focus, cx);
        }
        if std::mem::take(&mut self.ci.find_focus_pending) {
            find.focus(window, cx);
        }
        apply_log_reveal(log, &self.ci.log_scroll, window);
    }

    pub(super) fn ci_panel(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_action = Self::bind(&entity, Self::ci_action);
        let on_canvas: CanvasHandler = Self::bind(&entity, Self::ci_canvas_action);
        let props = CiPanel {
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
                    .and_then(|slot| selected.detail.as_ref()?.jobs.get(slot))
                    .map(|job| job.id.clone());
            }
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
                self.ci.model.draft = CiRunFilter::default();
                self.ci.model.apply_filter();
                self.show_ci(cx);
            }
            CiViewAction::EditBranch(value) => self.ci.model.edit_branch(value),
            CiViewAction::EditWorkflow(value) => self.ci.model.edit_workflow(value),
            CiViewAction::EditCommit(value) => self.ci.model.edit_commit(value),
            CiViewAction::FilterState(state) => self.filter_ci_state(state, cx),
            CiViewAction::LoadMore => {
                if let Some(page) = self.ci.model.next_page {
                    self.load_ci_runs(page, false, cx);
                }
            }
            CiViewAction::Select(id) => {
                self.ci.model.select(id);
                self.load_ci_run(false, cx);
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
            }
            CiViewAction::OpenLog(id) => self.open_ci_log(&id, cx),
            CiViewAction::Ask(action) => self.open_ci_dialog(CiDialog::Confirm(action)),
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
        let reference = self.ci.model.applied.branch.clone().or(current);
        let form =
            CiStartForm { reference: reference.into_iter().collect(), ..CiStartForm::default() };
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
        let (failure, sending) = match self.ci.model.dialog.take() {
            Some(CiDialog::Confirm(action)) => {
                let Some(selected) = &self.ci.model.selected else {
                    return;
                };
                let id = selected.id.clone();
                (copy::CI_ACTION_FAILED, self.runtime.ci_act(session, action, id))
            }
            Some(CiDialog::ConfirmStart(form)) => {
                let Some(workflow) = form.workflow() else {
                    return;
                };
                let values = form.start_values();
                let sending =
                    self.runtime.ci_start(session, workflow.id.clone(), form.reference, values);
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
                    view.load_ci_runs(FIRST_PAGE, false, cx);
                    view.load_ci_run(false, cx);
                }
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
        });
    }

    fn open_ci_log(&mut self, job_id: &str, cx: &mut Context<Self>) {
        let Some(selected) = &self.ci.model.selected else {
            return;
        };
        let Some((detail, job)) = selected
            .detail
            .as_ref()
            .and_then(|detail| Some((detail, detail.jobs.iter().find(|job| job.id == job_id)?)))
        else {
            return;
        };
        let state = match job.state {
            CiRunState::Success => ReviewCheckState::Passed,
            CiRunState::Failure | CiRunState::Unknown => ReviewCheckState::Failed,
            CiRunState::Cancelled => ReviewCheckState::Cancelled,
            CiRunState::Skipped => ReviewCheckState::Skipped,
            CiRunState::Queued | CiRunState::Running | CiRunState::Waiting => {
                ReviewCheckState::Running
            }
        };
        let check = ReviewCheck {
            job_id: None,
            name: job.name.clone().into(),
            state,
            workflow: Some(detail.run.name.clone().into()),
            url: job.web_url.clone(),
            outdated: false,
            duration: CheckDuration::Unavailable,
            bar: None,
            run_id: Some(detail.run.id.clone()),
            run_number: detail.run.number,
            attempt: detail.run.attempt,
            failure_excerpt: None,
        };
        let log = CheckLog::new(job.id.clone(), job.state.active());
        self.ci.close_log();
        self.ci.log = CheckDetail(Some((check, Some(log))));
        self.ci.log_scroll.set_offset(point(px(0.0), px(0.0)));
        self.ci.log_focus_pending = true;
        self.load_ci_log(None, cx);
    }

    fn load_ci_log(&mut self, searched: Option<String>, cx: &mut Context<Self>) {
        let session = self.ci.model.session.clone();
        let Some((session, log)) = session.zip(self.ci.log.log_mut()) else {
            return;
        };
        log.reload();
        let running = log.running();
        let fetching = self.runtime.ci_job_log(session, log.job_id().to_owned(), searched.clone());
        self.ci.log_generation += 1;
        let generation = self.ci.log_generation;
        let loading = async move {
            match fetching.await {
                Err(Error::ProviderJobLogUnavailable) if running => Ok(None),
                other => other.map(Some),
            }
        };
        self.spawn_loading(copy::JOB_LOADING_CHECK_LOG, loading, cx, move |view, outcome, cx| {
            if view.ci.log_generation != generation {
                return;
            }
            match (view.ci.log.log_mut(), outcome) {
                (Some(log), Ok(Some(job_log))) => log.apply(searched, job_log),
                (Some(log), Ok(None)) => log.pend(),
                (Some(log), Err(error)) => {
                    log.fail();
                    view.report_operation_error(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
                }
                (None, _) => {}
            }
        });
    }

    fn with_ci_log(&mut self, change: impl FnOnce(&mut CheckLog)) {
        if let Some(log) = self.ci.log.log_mut() {
            change(log);
        }
    }

    fn submit_ci_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(log) = self.ci.log.log_mut() else {
            return;
        };
        if !log.query_pending() {
            log.step(forward);
            return;
        }
        if let Some(reason) = log.find_refusal() {
            let error = Error::Validation { reason: reason.to_owned() };
            self.report_operation_error(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
            return;
        }
        let searched = log.search_query();
        self.load_ci_log(searched, cx);
    }

    fn ci_log_action(&mut self, action: ReviewAction, cx: &mut Context<Self>) {
        match action {
            ReviewAction::CloseCheckLog => self.ci.close_log(),
            ReviewAction::CopyCheckLog => {
                if let Err(error) =
                    copy_log_to_clipboard(self.ci.log.log(), &self.messages.clone(), cx)
                {
                    self.report_operation_error(copy::REVIEW_CHECK_LOG_COPY_FAILED, &error, cx);
                }
            }
            ReviewAction::OpenCheckUrl(url) => {
                open_external(Ok(url), copy::REVIEW_CHECK_OPEN_FAILED, &self.messages, None, cx)
            }
            ReviewAction::OpenCheckLogFind => self.ci.find_focus_pending = true,
            ReviewAction::CloseCheckLogFind => {
                self.with_ci_log(CheckLog::clear_find);
                self.ci.log_focus_pending = true;
            }
            ReviewAction::NextCheckLogError => self.with_ci_log(|log| log.step_error(true)),
            ReviewAction::PreviousCheckLogError => self.with_ci_log(|log| log.step_error(false)),
            ReviewAction::ToggleCheckLogWrap => {
                if let Some(log) = self.ci.log.log_mut() {
                    toggle_log_wrap(log, &self.ci.log_scroll);
                }
            }
            ReviewAction::ToggleCheckLogTimestamps => self.with_ci_log(CheckLog::toggle_timestamps),
            ReviewAction::CollapseCheckLogGroups(collapsed) => {
                self.with_ci_log(|log| log.set_all_collapsed(collapsed))
            }
            ReviewAction::ToggleCheckLogGroup(group) => {
                self.with_ci_log(|log| log.toggle_group(group))
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn ci_overlays(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if self.subview != RepositorySubview::Ci {
            return overlays;
        }
        let entity = cx.entity();
        let on_action: ActionHandler<CiViewAction> = Self::bind(&entity, Self::ci_action);
        if let Some(((check, log), find)) = self.ci.log.0.as_ref().zip(self.ci.find.as_ref()) {
            let on_log: ReviewHandler = Self::bind(&entity, Self::ci_log_action);
            overlays.push(check_log_modal(
                &CheckLogModal {
                    check,
                    log: log.as_ref(),
                    rerun: RerunUi { in_flight: false, confirming: None },
                    focus: &self.ci.log_focus,
                    find: find.state(),
                    scroll: &self.ci.log_scroll,
                },
                &on_log,
            ));
        }
        let confirming = match &self.ci.model.dialog {
            Some(CiDialog::Start(form)) => {
                overlays.push(ci_start_dialog(form, &self.ci.dialog_focus, &on_action));
                None
            }
            Some(CiDialog::Confirm(action)) => {
                let title = match action {
                    CiAction::RerunAll => copy::CI_CONFIRM_RERUN_ALL,
                    CiAction::RerunFailed => copy::CI_CONFIRM_RERUN_FAILED,
                    CiAction::Cancel => copy::CI_CONFIRM_CANCEL,
                    CiAction::Start => copy::CI_CONFIRM_START,
                };
                let subject = self
                    .ci
                    .model
                    .selected
                    .as_ref()
                    .and_then(|selected| selected.detail.as_ref())
                    .map(|detail| detail.run.name.clone());
                let label = match action {
                    CiAction::RerunAll => copy::CI_RERUN_ALL,
                    CiAction::RerunFailed => copy::CI_RERUN_FAILED,
                    CiAction::Cancel => copy::CI_CANCEL_RUN,
                    CiAction::Start => copy::CI_START,
                };
                Some((title, subject.into_iter().collect::<String>(), label))
            }
            Some(CiDialog::ConfirmStart(form)) => {
                let workflow = form.workflow().map(|workflow| workflow.name.as_str());
                let subject = [workflow, Some(form.reference.as_str())]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("  ");
                Some((copy::CI_CONFIRM_START, subject, copy::CI_START))
            }
            None => None,
        };
        if let Some((title, subject, label)) = confirming {
            let confirm = Rc::clone(&on_action);
            let cancel = Rc::clone(&on_action);
            let panel = discard_confirmation(
                CI_CONFIRMATION,
                title,
                &subject,
                copy::CI_CONFIRM_WARNING,
                label,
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
