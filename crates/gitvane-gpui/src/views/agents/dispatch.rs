use crate::element_ids;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AsyncApp, Context, WeakEntity};

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::jobs::{JobCanceller, JobOutcome, JobTracking};
use crate::messages::failure_detail;
use crate::model::{AgentTaskDraft, PendingAgentStart, RunControl, TaskSubmission, flow_package};
use crate::runtime::RuntimeFuture;
use shared_errors::Error;
use shared_types::{AgentRun, AgentRunId};
use tokio::sync::{oneshot, watch};

impl AgentsView {
    pub(super) fn rerun(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        if self.rerun_pending {
            return;
        }
        self.rerun_pending = true;
        self.start_question.cancel();
        self.perform_rerun(run_id, cx);
    }

    pub(super) fn perform_rerun(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        let (admitted, run_exists) = oneshot::channel();
        let work = self.runs_backend.rerun(run_id, admitted);
        let (stop, stopped) = watch::channel(false);
        Self::follow_admitted(run_exists, stopped, Self::show_admitted, cx);
        let folder = self.runs.folder_of(run_id);
        let start = folder.map(|path| PendingAgentStart::Rerun { path, run_id });
        self.begin_agent_run(
            work,
            stop,
            start,
            |view| view.rerun_pending = false,
            |view| view.rerun_pending = false,
            cx,
        );
    }

    pub(super) fn task_pending(&self) -> bool {
        self.task.as_ref().is_some_and(AgentTaskDraft::is_pending)
    }

    pub(super) fn update_task(&mut self, update: impl FnOnce(&mut AgentTaskDraft)) {
        if let Some(draft) = self.task.as_mut() {
            update(draft);
        }
    }

    pub(super) fn load_task_branches(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.task_repository.as_ref() else {
            return;
        };
        let path = match self.task.as_ref().and_then(AgentTaskDraft::base) {
            Some(base) => base.path().to_path_buf(),
            None => repository.clone(),
        };
        let work = self.runs_backend.branches(path);
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_TASK_BRANCHES.as_str())),
            work,
            |view, branches, _| view.update_task(|draft| draft.set_branches(branches)),
            cx,
        );
    }

    pub(super) fn load_accounts(&mut self, cx: &mut Context<Self>) {
        let work = self.runs_backend.accounts();
        self.runs_job(
            RunsJob::load(None),
            work,
            |view, accounts, _| view.model.accounts = accounts,
            cx,
        );
    }

    pub(super) fn release_task(&mut self) {
        self.update_task(|draft| draft.set_pending(false));
    }

    pub(super) fn submit_task(&mut self, cx: &mut Context<Self>) {
        let (Some(repository), Some(draft)) = (self.task_repository.as_ref(), self.task.as_mut())
        else {
            return;
        };
        let path = match draft.base() {
            Some(base) => base.path().to_path_buf(),
            None => repository.clone(),
        };
        let Some(submission) = draft.submission() else {
            return;
        };
        draft.set_pending(true);
        self.start_question.cancel();
        self.continue_submit(path, submission, cx);
    }

    pub(super) fn continue_submit(
        &mut self,
        path: PathBuf,
        submission: TaskSubmission,
        cx: &mut Context<Self>,
    ) {
        if submission.account.is_some() {
            self.perform_submit(path, submission, cx);
        } else {
            self.check_account_preference(path, submission, cx);
        }
    }

    fn check_account_preference(
        &mut self,
        path: PathBuf,
        submission: TaskSubmission,
        cx: &mut Context<Self>,
    ) {
        let work = self.runs_backend.account_preference_question_for(path.clone());
        self.runs_job(
            RunsJob::new(
                None,
                copy::AGENT_RUNS_START_FAILED.as_str(),
                element_ids::AGENT_RUNS_START_GROUP,
            )
            .failing(Self::release_task),
            work,
            move |view, question, cx| match question {
                Some(question) => {
                    view.start_question.open_account_preference(path, submission, question);
                    view.release_task();
                }
                None => view.perform_submit(path, submission, cx),
            },
            cx,
        );
    }

    pub(super) fn perform_submit(
        &mut self,
        path: PathBuf,
        submission: TaskSubmission,
        cx: &mut Context<Self>,
    ) {
        if let Some(flow) = &submission.flow {
            let package = submission.base_branch.as_deref().map(|branch| {
                flow_package(&path, &submission.title, &submission.instructions, branch)
            });
            match package {
                Some(Ok(package)) => {
                    self.start_flow(flow.id.clone(), flow.version, Box::new(package), cx)
                }
                Some(Err(error)) => {
                    self.release_task();
                    self.report_flow_start(&error, cx);
                }
                None => self.release_task(),
            }
            return;
        }
        let (admitted, run_exists) = oneshot::channel();
        let work = self.runs_backend.submit(path.clone(), submission.clone(), admitted);
        let (stop, stopped) = watch::channel(false);
        Self::follow_admitted(run_exists, stopped, Self::task_started, cx);
        let start = Some(PendingAgentStart::Submit { path, submission });
        self.begin_agent_run(work, stop, start, |_| {}, Self::release_task, cx);
    }

    fn follow_admitted(
        run_exists: oneshot::Receiver<AgentRun>,
        mut stopped: watch::Receiver<bool>,
        on_admitted: fn(&mut Self, AgentRun, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(run) = run_exists.await else { return };
            let control = (run.run_id, run.revision, RunControl::Cancel);
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| on_admitted(view, run, cx));
            }
            if stopped.wait_for(|stop| *stop).await.is_ok()
                && let Some(view) = this.upgrade()
            {
                view.update(cx, |view, cx| view.run_control(control, cx));
            }
        })
        .detach();
    }

    fn task_started(&mut self, run: AgentRun, cx: &mut Context<Self>) {
        if self.task_pending() {
            self.task = None;
        }
        self.show_admitted(run, cx);
    }

    fn show_admitted(&mut self, run: AgentRun, cx: &mut Context<Self>) {
        let run_id = run.run_id;
        self.runs.apply_run(run);
        self.runs.select(run_id);
        self.load_detail(run_id, false, cx);
        cx.notify();
    }

    fn begin_agent_run(
        &mut self,
        work: RuntimeFuture<AgentRun>,
        stop: watch::Sender<bool>,
        start: Option<PendingAgentStart>,
        on_started: fn(&mut Self),
        on_failed: fn(&mut Self),
        cx: &mut Context<Self>,
    ) {
        let cancel_requested = stop.subscribe();
        let canceller: JobCanceller = Rc::new(move |_, _| {
            stop.send_replace(true);
        });
        let backend = self.runs_backend.clone();
        let work: RuntimeFuture<StartedRun> = Box::pin(async move {
            let run = work.await?;
            if !*cancel_requested.borrow() {
                return Ok(StartedRun { run, cancelled: false, cancel_error: None });
            }
            let cancelled = match backend.detail(run.run_id, None, None).await {
                Ok(current) => backend.cancel(run.run_id, current.run.revision).await,
                Err(error) => Err(error),
            };
            Ok(match cancelled {
                Ok(run) => StartedRun { run, cancelled: true, cancel_error: None },
                Err(error) => StartedRun { run, cancelled: false, cancel_error: Some(error) },
            })
        });
        let earlier = match &start {
            Some(PendingAgentStart::Rerun { run_id, .. }) => Some(*run_id),
            _ => None,
        };
        let mut job = RunsJob::new(
            Some(copy::JOB_STARTING_AGENT_RUN.as_str()),
            copy::AGENT_RUNS_START_FAILED.as_str(),
            element_ids::AGENT_RUNS_START_GROUP,
        )
        .failing(on_failed);
        if let Some(start) = start {
            job = job.starting(start);
        }
        self.runs_job_cancellable(
            job,
            JobTracking {
                routine: false,
                canceller: Some(canceller),
                classify: StartedRun::outcome,
                residual: StartedRun::cancel_notice,
            },
            work,
            move |view, started, cx| {
                on_started(view);
                let run_id = started.run.run_id;
                view.runs.apply_run(started.run);
                if let Some(earlier) = earlier {
                    view.runs.note_rerun(run_id, earlier);
                }
                view.runs.select(run_id);
                view.reload_runs(cx);
                view.load_detail(run_id, false, cx);
            },
            cx,
        );
    }
}

struct StartedRun {
    run: AgentRun,
    cancelled: bool,
    cancel_error: Option<Error>,
}

impl StartedRun {
    fn cancel_notice(&self) -> Option<(&'static str, String)> {
        self.cancel_error.as_ref().map(|error| {
            (copy::AGENT_RUNS_CANCEL_AFTER_START_FAILED.as_str(), failure_detail(error))
        })
    }

    fn outcome(&self) -> JobOutcome {
        if self.cancelled { JobOutcome::Cancelled } else { JobOutcome::Finished }
    }
}
