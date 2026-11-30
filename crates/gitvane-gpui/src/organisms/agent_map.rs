use gpui::prelude::*;
use gpui::{Div, FocusHandle, div, px};
use shared_types::AgentRunId;

use crate::atoms::BadgeTone;
use crate::copy;
use crate::element_ids::{
    AGENT_MAP_EMPTY_SELECTOR, AGENT_MAP_NODE_PREFIX, AGENT_MAP_SELECTOR, prefixed_id,
};
use crate::model::{AgentMap, AgentMapSession, CanvasBounds, MapNode, MapTarget, Rect};
use crate::molecules::{FlowNodeCard, empty_state, flow_node_card};
use crate::organisms::{CanvasHandler, canvas_layers, framed_canvas, visible_cards};
use crate::theme;

fn tone_accent(tone: Option<BadgeTone>) -> u32 {
    let palette = theme::palette();
    match tone {
        Some(BadgeTone::Accent) => palette.accent,
        Some(BadgeTone::Success) => palette.success,
        Some(BadgeTone::Danger) => palette.danger,
        Some(BadgeTone::Warning) => palette.warning,
        Some(BadgeTone::Info) => palette.blue,
        Some(BadgeTone::Teal) => palette.teal,
        Some(BadgeTone::Pink) => palette.pink,
        Some(BadgeTone::Neutral) | None => palette.text_muted,
    }
}

fn card(slot: usize, node: &MapNode, selected: bool, rect: Rect, scale: f32) -> Div {
    flow_node_card(&FlowNodeCard {
        selector: prefixed_id(AGENT_MAP_NODE_PREFIX, &slot.to_string()),
        kind: node.kind,
        label: &node.label,
        meta: node.meta.clone(),
        accent: tone_accent(node.state.map(|(tone, _)| tone)),
        bar: node.lit,
        rect,
        selected,
        state: node.state,
        scale,
        label_lines: theme::AGENT_MAP_LABEL_LINES,
    })
}

pub fn agent_map(
    map: &AgentMap,
    session: &AgentMapSession,
    selected: Option<AgentRunId>,
    bounds: &CanvasBounds,
    focus: &FocusHandle,
    on_canvas: &CanvasHandler,
) -> Div {
    let body = if map.nodes.len() > 1 {
        let viewport = session.canvas.viewport();
        let cards = visible_cards(&map.scene, viewport, |slot, rect| {
            let node = map.nodes.get(slot)?;
            let picked = matches!(&node.target, MapTarget::Run(id) if Some(*id) == selected);
            Some(card(slot, node, picked, rect, viewport.scale))
        });
        framed_canvas(
            focus,
            bounds,
            canvas_layers(viewport, &map.scene, None, cards, bounds, on_canvas, false),
            on_canvas,
        )
        .size_full()
    } else {
        empty_state(
            copy::AGENT_MAP_EMPTY,
            Some(copy::AGENT_MAP_EMPTY_DETAIL),
            AGENT_MAP_EMPTY_SELECTOR,
        )
    };
    div()
        .debug_selector(|| AGENT_MAP_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .p(px(theme::DASHBOARD_PADDING_PX))
        .child(body)
}
