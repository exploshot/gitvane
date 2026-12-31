use crate::element_ids;
use gpui::Context;
use shared_types::AgentRunId;
use shared_types::flow::FlowExecution;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::model::{AgentRunAction, AgentsMode, FlowAction};

impl AgentsView {
    pub(super) fn load_worktrees(&mut self, label: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(key) = self.home_path() else {
            return;
        };
        let work = self.runs_backend.ownership(key);
        let job = RunsJob::new(
            label,
            copy::AGENT_WORKTREES_LOAD_FAILED.as_str(),
            element_ids::AGENT_WORKTREES_LOAD_GROUP,
        )
        .failing(|view| view.worktrees.load_failed());
        self.runs_job(job, work, |view, ownership, _| view.worktrees.apply(ownership), cx);
    }

    pub(super) fn open_flow_execution(&mut self, execution: FlowExecution, cx: &mut Context<Self>) {
        self.flow_action(FlowAction::Open(execution.flow_id.clone()), cx);
        if self.model.unsaved_name().is_none() && !self.model.yaml_unapplied() {
            self.runs.mode = AgentsMode::Flows;
            self.model.show_started(execution);
        }
    }

    pub fn show_run(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        self.show_run_with_thread(run_id, None, cx);
    }

    pub(super) fn show_run_with_thread(
        &mut self,
        run_id: AgentRunId,
        thread: Option<shared_types::agent_bus::BusThreadId>,
        cx: &mut Context<Self>,
    ) {
        self.run_action(AgentRunAction::SetMode(AgentsMode::Runs), cx);
        self.runs.close_window();
        self.runs.pin(run_id);
        self.select_run_with_thread(run_id, thread, cx);
    }

    pub(super) fn select_run_with_thread(
        &mut self,
        run_id: AgentRunId,
        thread: Option<shared_types::agent_bus::BusThreadId>,
        cx: &mut Context<Self>,
    ) {
        match thread {
            Some(thread) => self.channels.model.show_thread(run_id, thread),
            None => self.channels.model.open(run_id),
        }
        self.runs.select(run_id);
        self.load_detail(run_id, true, cx);
        self.channel_tab_opened(cx);
    }
}
