use gpui::Context;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::model::{AgentTaskDraft, ReviewTargetKind, TaskField, TaskKind};
use shared_types::AgentRunId;

impl AgentsView {
    pub(super) fn begin_rerun(&mut self, run_id: AgentRunId) {
        if let Some(title) = self.runs.title_of(run_id) {
            self.task = Some(AgentTaskDraft::rerun(title));
        }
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

    pub(super) fn set_task_kind(&mut self, kind: TaskKind) {
        if let Some(draft) = self.task.as_mut() {
            draft.set_kind(kind);
        }
    }

    pub(super) fn set_review_target_kind(&mut self, mode: ReviewTargetKind) {
        if let Some(draft) = self.task.as_mut() {
            draft.set_review_target_kind(mode);
        }
    }

    pub(super) fn submit_task(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(draft)) = (self.repository.clone(), self.task.as_mut()) else {
            return;
        };
        let Some(submission) = draft.submission() else {
            return;
        };
        draft.set_pending(true);
        let work = self.runs_backend.submit(path, submission);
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
