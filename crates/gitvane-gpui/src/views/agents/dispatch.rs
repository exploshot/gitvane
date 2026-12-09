use gpui::Context;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::model::AgentTaskDraft;
use crate::runtime::RuntimeFuture;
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
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_STARTING_AGENT_RUN),
                copy::AGENT_RUNS_START_FAILED,
                copy::AGENT_RUNS_START_GROUP,
            )
            .failing(on_failed),
            work,
            move |view, run, cx| {
                on_started(view);
                let run_id = run.run_id;
                view.runs.apply_run(run);
                view.runs.select(run_id);
                view.reload_runs(cx);
                view.load_detail(run_id, false, cx);
            },
            cx,
        );
    }
}
