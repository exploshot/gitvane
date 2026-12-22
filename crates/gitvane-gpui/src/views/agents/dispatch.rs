use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::Context;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::jobs::{JobCanceller, JobOutcome, JobTracking};
use crate::messages::failure_detail;
use crate::model::AgentTaskDraft;
use crate::runtime::RuntimeFuture;
use shared_errors::Error;
use shared_types::{AgentRun, AgentRunId};

impl AgentsView {
    pub(super) fn rerun(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        if self.rerun_pending {
            return;
        }
        self.rerun_pending = true;
        let work = self.runs_backend.rerun(run_id);
        self.begin_agent_run(
            work,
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
        let Some(repository) = self.repository.as_ref() else {
            return;
        };
        let path = match self.task.as_ref().and_then(AgentTaskDraft::base) {
            Some(base) => base.path().to_path_buf(),
            None => repository.clone(),
        };
        let work = self.runs_backend.branches(path);
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_TASK_BRANCHES)),
            work,
            |view, branches, _| view.update_task(|draft| draft.set_branches(branches)),
            cx,
        );
    }

    pub(super) fn load_task_agents(&mut self, cx: &mut Context<Self>) {
        let work = self.runs_backend.task_agents();
        self.runs_job(
            RunsJob::load(Some(copy::JOB_LOADING_TASK_AGENTS)),
            work,
            |view, agents, _| view.update_task(|draft| draft.set_agents(agents)),
            cx,
        );
    }

    pub(super) fn release_task(&mut self) {
        self.update_task(|draft| draft.set_pending(false));
    }

    pub(super) fn submit_task(&mut self, cx: &mut Context<Self>) {
        let (Some(repository), Some(draft)) = (self.repository.as_ref(), self.task.as_mut()) else {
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
        let work = self.runs_backend.submit(path, submission);
        self.begin_agent_run(work, |view| view.task = None, Self::release_task, cx);
    }

    fn begin_agent_run(
        &mut self,
        work: RuntimeFuture<AgentRun>,
        on_started: fn(&mut Self),
        on_failed: fn(&mut Self),
        cx: &mut Context<Self>,
    ) {
        let cancel_requested = Arc::new(AtomicBool::new(false));
        let canceller: JobCanceller = {
            let cancel_requested = Arc::clone(&cancel_requested);
            Rc::new(move |_, _| cancel_requested.store(true, Ordering::SeqCst))
        };
        let backend = self.runs_backend.clone();
        let work: RuntimeFuture<StartedRun> = Box::pin(async move {
            let run = work.await?;
            if !cancel_requested.load(Ordering::SeqCst) {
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
        self.runs_job_cancellable(
            RunsJob::new(
                Some(copy::JOB_STARTING_AGENT_RUN),
                copy::AGENT_RUNS_START_FAILED,
                copy::AGENT_RUNS_START_GROUP,
            )
            .failing(on_failed),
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
        self.cancel_error
            .as_ref()
            .map(|error| (copy::AGENT_RUNS_CANCEL_AFTER_START_FAILED, failure_detail(error)))
    }

    fn outcome(&self) -> JobOutcome {
        if self.cancelled { JobOutcome::Cancelled } else { JobOutcome::Finished }
    }
}
