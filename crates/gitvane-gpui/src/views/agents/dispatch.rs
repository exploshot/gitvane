use gpui::Context;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::model::{AgentTaskDraft, ReviewTargetKind, TaskField, TaskKind};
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

    pub(super) fn release_task(&mut self) {
        if let Some(draft) = self.task.as_mut() {
            draft.set_pending(false);
        }
    }

    fn close_submitted_task(&mut self) {
        if self.task.as_ref().is_some_and(AgentTaskDraft::is_pending) {
            self.task = None;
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
        self.begin_agent_run(work, Self::close_submitted_task, Self::release_task, cx);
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
