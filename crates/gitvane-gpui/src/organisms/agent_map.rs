use gpui::prelude::*;
use gpui::{Div, FocusHandle, div, px};
use shared_types::AgentRunId;

use crate::atoms::{ActionHandler, BadgeTone, action_click, secondary_button};
use crate::copy;
use crate::element_ids::{
    AGENT_MAP_EMPTY_SELECTOR, AGENT_MAP_NEW_TASK_ID, AGENT_MAP_NODE_PREFIX,
    AGENT_MAP_OPEN_FLOWS_ID, AGENT_MAP_SELECTOR, prefixed_id,
};
use crate::model::{
    AgentMap, AgentMapSession, AgentRunAction, AgentRunsModel, AgentsMode, MapNode, MapTarget, Rect,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{FlowNodeCard, empty_state, flow_node_card};
use crate::organisms::{
    CanvasHandler, CanvasLight, LayerFocus, canvas_layers, framed_canvas, visible_cards,
};
use crate::theme;

fn card(slot: usize, node: &MapNode, asks: bool, selected: bool, rect: Rect, scale: f32) -> Div {
    let state =
        if asks { Some((BadgeTone::Warning, copy::QUEUE_LABEL_AGENT_ASKS)) } else { node.state };
    flow_node_card(&FlowNodeCard {
        selector: prefixed_id(AGENT_MAP_NODE_PREFIX, &slot.to_string()),
        kind: node.kind,
        label: &node.label,
        meta: node.meta.clone(),
        accent: state.map_or(theme::palette().text_muted, |(tone, _)| tone.color()),
        bar: node.lit,
        rect,
        selected,
        state,
        scale,
        label_lines: theme::MULTIPLAN_LABEL_LINES,
        compact: false,
    })
}

pub fn agent_map(
    map: &AgentMap,
    runs: &AgentRunsModel,
    session: &AgentMapSession,
    selected: Option<AgentRunId>,
    focus: &FocusHandle,
    on_canvas: &CanvasHandler,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let body = if map.nodes.len() > 1 {
        let viewport = session.canvas.viewport();
        let cards = visible_cards(&map.scene, viewport, |slot, rect| {
            let node = map.nodes.get(slot)?;
            let picked = matches!(&node.target, MapTarget::Run(id) if Some(*id) == selected);
            let asks =
                matches!(&node.target, MapTarget::Run(id) if runs.calls_of(*id).next().is_some());
            Some(card(slot, node, asks, picked, rect, viewport.scale))
        });
        framed_canvas(
            focus,
            &session.bounds,
            canvas_layers(
                (viewport, viewport.zoom_percent()),
                &map.scene,
                None,
                cards,
                &session.bounds,
                on_canvas,
                LayerFocus {
                    fit_width: false,
                    reset_zoom: false,
                    lanes: false,
                    light: CanvasLight::Even,
                },
            ),
            on_canvas,
        )
        .size_full()
    } else {
        empty_state(
            copy::AGENT_MAP_EMPTY,
            Some(copy::AGENT_MAP_EMPTY_DETAIL),
            AGENT_MAP_EMPTY_SELECTOR,
        )
        .child(
            layout::row(layout::NORMAL)
                .child(secondary_button(
                    AGENT_MAP_NEW_TASK_ID,
                    copy::AGENT_RUNS_NEW,
                    action_click(on_action, AgentRunAction::NewTask),
                ))
                .child(secondary_button(
                    AGENT_MAP_OPEN_FLOWS_ID,
                    copy::AGENT_MAP_OPEN_FLOWS,
                    action_click(on_action, AgentRunAction::SetMode(AgentsMode::Flows)),
                )),
        )
    };
    div()
        .debug_selector(|| AGENT_MAP_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .p(px(theme::SPACE_16_PX))
        .child(body)
}
