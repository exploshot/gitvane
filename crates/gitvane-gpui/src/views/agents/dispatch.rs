use gpui::Context;

use super::reload_state::RunsJob;
use super::{AgentsView, report_to};
use crate::copy;
use crate::messages::MessageKind;
use crate::model::{AgentTaskDraft, TaskField};
use shared_types::AgentRunId;

impl AgentsView {
    pub(super) fn begin_task(&mut self, cx: &mut Context<Self>) {
        self.open_task(AgentTaskDraft::blank(), cx);
    }

    pub(super) fn begin_rerun(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        if let Some(title) = self.runs.title_of(run_id) {
            self.open_task(AgentTaskDraft::rerun(title), cx);
        }
    }

    fn open_task(&mut self, draft: AgentTaskDraft, cx: &mut Context<Self>) {
        if self.repository.is_none() {
            report_to(
                &self.messages,
                copy::AGENT_RUNS_START_GROUP,
                MessageKind::AgentRunFailed,
                None,
                copy::AGENT_RUNS_START_FAILED,
                copy::AGENT_TASK_NO_REPOSITORY.to_owned(),
                cx,
            );
            return;
        }
        self.task = Some(draft);
    }

    pub(super) fn edit_task(&mut self, field: TaskField, text: String) {
        if let Some(draft) = self.task.as_mut() {
            draft.set(field, text);
        }
    }

    pub(super) fn submit_task(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(submission)) =
            (self.repository.clone(), self.task.as_ref().and_then(AgentTaskDraft::submission))
        else {
            return;
        };
        self.task = None;
        let work = self.runs_backend.submit(path, submission.title, submission.instructions);
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_STARTING_AGENT_RUN),
                copy::AGENT_RUNS_START_FAILED,
                copy::AGENT_RUNS_START_GROUP,
            ),
            work,
            |view, run, cx| {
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
