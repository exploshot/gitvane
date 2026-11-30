use gpui::Context;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::model::TaskField;
use crate::runtime::RuntimeFuture;
use shared_types::{AgentRun, AgentRunId};

impl AgentsView {
    pub(super) fn rerun(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        let work = self.runs_backend.rerun(run_id);
        self.begin_agent_run(work, cx);
    }

    pub(super) fn release_task(&mut self) {
        if let Some(draft) = self.task.as_mut() {
            draft.set_pending(false);
        }
    }

    pub(super) fn edit_task(&mut self, field: TaskField, text: String) {
        if let Some(draft) = self.task.as_mut() {
            draft.set(field, text);
        }
    }

    pub(super) fn submit_task(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(draft)) = (self.repository.clone(), self.task.as_mut()) else {
            return;
        };
        let Some((title, instructions)) = draft.submission() else {
            return;
        };
        draft.set_pending(true);
        let work = self.runs_backend.submit(path, title, instructions);
        self.begin_agent_run(work, cx);
    }

    fn begin_agent_run(&mut self, work: RuntimeFuture<AgentRun>, cx: &mut Context<Self>) {
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_STARTING_AGENT_RUN),
                copy::AGENT_RUNS_START_FAILED,
                copy::AGENT_RUNS_START_GROUP,
            ),
            work,
            |view, run, cx| {
                view.task = None;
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
