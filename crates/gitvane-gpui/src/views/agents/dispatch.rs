use gpui::Context;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::model::{ReviewTargetKind, TaskField, TaskKind};
use crate::runtime::RuntimeFuture;
use shared_errors::{AgentRunError, Error, InvalidRequestSite};
use shared_types::{AgentRun, AgentRunId};

fn explain_rerun_refusal(error: &Error) -> Option<&'static str> {
    match error {
        Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::FlowOwnedRerun },
        } => Some(copy::AGENT_RUNS_RERUN_FLOW_OWNED),
        _ => None,
    }
}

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
            Some(explain_rerun_refusal),
            cx,
        );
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
        self.begin_agent_run(work, |view| view.task = None, Self::release_task, None, cx);
    }

    fn begin_agent_run(
        &mut self,
        work: RuntimeFuture<AgentRun>,
        on_started: fn(&mut Self),
        on_failed: fn(&mut Self),
        explain: Option<fn(&Error) -> Option<&'static str>>,
        cx: &mut Context<Self>,
    ) {
        let job = RunsJob::new(
            Some(copy::JOB_STARTING_AGENT_RUN),
            copy::AGENT_RUNS_START_FAILED,
            copy::AGENT_RUNS_START_GROUP,
        )
        .failing(on_failed);
        self.runs_job(
            match explain {
                Some(explain) => job.explaining(explain),
                None => job,
            },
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
