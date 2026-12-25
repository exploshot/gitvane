use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, div};
use gpui_base::v_flex;
use gpui_component::input::InputState;
use shared_types::AgentRunId;
use shared_types::flow::FlowExecution;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::element_ids::AGENT_MAP_SELECTOR;
use crate::model::{AgentRunAction, AgentsMode, FlowAction, MapTarget};
use crate::molecules::agent_no_repository;
use crate::organisms::{
    CanvasAction, CanvasHandler, agent_map, agent_map_console, pan_zoom_action,
};
use crate::runtime::RuntimeFuture;

impl AgentsView {
    pub(super) fn reload_map(&mut self, cx: &mut Context<Self>) {
        self.load_map(Some(copy::JOB_LOADING_AGENT_MAP), cx);
    }

    pub(super) fn load_map(&mut self, label: Option<&'static str>, cx: &mut Context<Self>) {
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
            RunsJob::new(label, copy::AGENT_MAP_LOAD_FAILED, copy::AGENT_MAP_LOAD_GROUP)
                .failing(|view| view.map.load_failed()),
            work,
            |view, (executions, ownership), _| view.map.apply(executions, ownership),
            cx,
        );
    }

    pub(super) fn open_flow_execution(&mut self, execution: FlowExecution, cx: &mut Context<Self>) {
        self.flow_action(FlowAction::Open(execution.flow_id.clone()), cx);
        if self.model.unsaved_name().is_none() && !self.model.yaml_unapplied() {
            self.runs.set_mode(AgentsMode::Flows);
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

    fn map_canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        if matches!(pan_zoom_action(&mut self.map.canvas, action), Some(CanvasAction::DragEnd)) {
            let map = self.map.current(self.runs.runs());
            let target = self.map.end_drag(&map).cloned();
            self.open_map_target(target, cx);
        }
        cx.notify();
    }

    fn open_map_target(&mut self, target: Option<MapTarget>, cx: &mut Context<Self>) {
        match target {
            Some(MapTarget::Run(run_id)) => self.run_action(AgentRunAction::Select(run_id), cx),
            Some(MapTarget::Flow(id)) => {
                if let Some(execution) = self.map.flow(&id).cloned() {
                    self.open_flow_execution(execution, cx);
                }
            }
            Some(MapTarget::Orchestrator | MapTarget::Worktree | MapTarget::Branch) | None => {}
        }
    }

    pub(super) fn map_surface(
        &mut self,
        now_seconds: i64,
        log_filter: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> Div {
        if let Some(reason) = self.runs.unavailable_reason() {
            agent_no_repository(reason).flex_1()
        } else if !self.runs.loaded() {
            div().flex_1()
        } else {
            let entity = cx.entity();
            let on_canvas: CanvasHandler = Rc::new(move |action, cx: &mut App| {
                entity.update(cx, |view, cx| view.map_canvas_action(action, cx))
            });
            let map = self.map.current(self.runs.runs());
            let area = self.map.bounds.get();
            self.map.canvas.settle(AGENT_MAP_SELECTOR, (area.width, area.height), map.scene.bounds);
            let entity = cx.entity();
            let on_action: ActionHandler<AgentRunAction> = Rc::new(move |action, cx: &mut App| {
                entity.update(cx, |view, cx| view.run_action(action, cx))
            });
            let focus = &self.canvas_focus;
            let selected = self.selected_run_id();
            let canvas =
                agent_map(&map, &self.runs, &self.map, selected, focus, &on_canvas, &on_action);
            let console = agent_map_console(
                &self.runs,
                now_seconds,
                &self.console_list,
                log_filter,
                &on_action,
            );
            v_flex().flex_1().min_w_0().min_h_0().child(canvas).children(console)
        }
    }
}
