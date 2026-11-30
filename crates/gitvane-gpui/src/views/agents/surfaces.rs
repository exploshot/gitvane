use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Context, Div, div};
use shared_types::AgentRunId;
use shared_types::flow::FlowExecution;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::model::{AgentRunAction, AgentsMode, FlowAction, MapTarget, metrics_view};
use crate::molecules::agent_no_repository;
use crate::organisms::{
    CanvasAction, CanvasHandler, agent_map, agent_metrics, agent_mode_header, pan_zoom_action,
};
use crate::runtime::RuntimeFuture;

impl AgentsView {
    pub(super) fn reload_map(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.repository_key() else {
            return;
        };
        let flows = self.backend.clone();
        let runs = self.runs_backend.clone();
        let work: RuntimeFuture<_> = Box::pin(async move {
            let ownership = runs.ownership(key).await?;
            Ok((flows.live_executions().await?, ownership))
        });
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_LOADING_AGENT_MAP),
                copy::AGENT_MAP_LOAD_FAILED,
                copy::AGENT_MAP_LOAD_GROUP,
            ),
            work,
            |view, (executions, ownership), _| view.map.apply(executions, ownership),
            cx,
        );
    }

    pub(super) fn open_flow_execution(&mut self, execution: FlowExecution, cx: &mut Context<Self>) {
        self.flow_action(FlowAction::Open(execution.flow_id.clone()), cx);
        if self.model.unsaved_name().is_none() {
            self.runs.set_mode(AgentsMode::Flows);
            self.model.show_started(execution);
        }
    }

    pub fn show_run(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        self.run_action(AgentRunAction::SetMode(AgentsMode::Runs), cx);
        self.run_action(AgentRunAction::Select(run_id), cx);
    }

    fn map_canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        if matches!(pan_zoom_action(&mut self.map.canvas, action), Some(CanvasAction::DragEnd)) {
            let map = self.map.build(self.runs.runs());
            let target = self.map.end_drag(&map).cloned();
            self.open_map_target(target, cx);
        }
        cx.notify();
    }

    fn open_map_target(&mut self, target: Option<MapTarget>, cx: &mut Context<Self>) {
        match target {
            Some(MapTarget::Run(run_id)) => self.show_run(run_id, cx),
            Some(MapTarget::Flow(id)) => {
                if let Some(execution) = self.map.flow(&id).cloned() {
                    self.open_flow_execution(execution, cx);
                }
            }
            Some(MapTarget::Orchestrator | MapTarget::Worktree) | None => {}
        }
    }

    pub(super) fn map_surface(
        &mut self,
        layout: Div,
        on_run_action: &ActionHandler<AgentRunAction>,
        cx: &mut Context<Self>,
    ) -> Div {
        let body = if self.runs.unavailable() {
            agent_no_repository().flex_1()
        } else if !self.runs.loaded() {
            div().flex_1()
        } else {
            let entity = cx.entity();
            let on_canvas: CanvasHandler = Rc::new(move |action, cx: &mut App| {
                entity.update(cx, |view, cx| view.map_canvas_action(action, cx))
            });
            let map = self.map.build(self.runs.runs());
            let area = self.map.bounds.get();
            self.map.settle((area.width, area.height), &map);
            agent_map(
                &map,
                &self.map,
                self.selected_run_id(),
                &self.map.bounds,
                &self.canvas_focus,
                &on_canvas,
            )
        };
        self.surface(layout, on_run_action, body)
    }

    pub(super) fn metrics_surface(
        &self,
        layout: Div,
        on_run_action: &ActionHandler<AgentRunAction>,
    ) -> Div {
        self.surface(layout, on_run_action, agent_metrics(&metrics_view(&self.runs)))
    }

    fn surface(
        &self,
        layout: Div,
        on_run_action: &ActionHandler<AgentRunAction>,
        body: impl IntoElement,
    ) -> Div {
        let header = agent_mode_header(&self.runs, on_run_action);
        div().size_full().child(layout.flex_col().child(header).child(body))
    }
}
