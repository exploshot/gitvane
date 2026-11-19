use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, div, rgb};

use crate::atoms::BadgeTone;
use crate::element_ids::FLOW_DESIGNER_SELECTOR;
use crate::model::{
    CULL_MARGIN_PX, CanvasBounds, FlowCanvasSession, FlowLibraryModel, Rect, RunFilter, flow_ports,
    node_state_label, node_state_tone, port_rect, step_cards, visible_indices,
};
use crate::molecules::{FlowNodeCard, FlowPortChip, flow_node_card, flow_port_chip};
use crate::organisms::{CanvasHandler, canvas_frame, canvas_layers, wire_layer};
use crate::theme;
use shared_types::flow::FlowDefinition;

pub struct FlowDesigner<'a> {
    pub session: &'a FlowCanvasSession,
    pub bounds: &'a CanvasBounds,
    pub focus: &'a FocusHandle,
    pub on_canvas: &'a CanvasHandler,
}

pub fn flow_designer(
    props: &FlowDesigner<'_>,
    definition: &FlowDefinition,
    model: &FlowLibraryModel,
) -> Div {
    let scene = props.session.scene();
    let steps = step_cards(definition);
    let viewport = props.session.viewport();
    let states: HashMap<&str, (BadgeTone, &'static str)> = model
        .runs()
        .selected()
        .filter(|execution| RunFilter::Running.admits(execution.state))
        .into_iter()
        .flat_map(|execution| execution.nodes.iter())
        .map(|node| {
            (node.node_id.as_str(), (node_state_tone(node.state), node_state_label(node.state)))
        })
        .collect();
    let cards: Vec<AnyElement> = visible_indices(&scene.nodes, viewport, CULL_MARGIN_PX)
        .into_iter()
        .filter_map(|slot| {
            let card = steps.get(slot)?;
            let rect = viewport.screen_rect(scene.nodes.get(slot)?);
            Some(
                flow_node_card(&FlowNodeCard {
                    card,
                    rect,
                    selected: model.step() == Some(card.id.as_str()),
                    state: states.get(card.id.as_str()).copied(),
                    scale: viewport.scale,
                })
                .into_any_element(),
            )
        })
        .collect();
    let ports = flow_ports(definition, scene);
    let port_rects: Vec<Rect> = ports.iter().map(|port| port_rect(viewport, port)).collect();
    let chips: Vec<AnyElement> = ports
        .iter()
        .zip(port_rects.iter().copied())
        .filter_map(|(port, rect)| {
            let node = definition.nodes.get(port.slot)?;
            Some(
                flow_port_chip(&FlowPortChip {
                    node: &node.id,
                    port,
                    rect,
                    armed: props.session.wire_origin() == Some((port.slot, port.outcome)),
                })
                .into_any_element(),
            )
        })
        .collect();
    let body = canvas_layers(
        viewport,
        scene,
        Some(&port_rects),
        cards.into_iter().chain(chips).collect(),
        props.bounds,
        props.on_canvas,
        false,
    )
    .children(props.session.wire_preview().map(wire_layer));
    div()
        .debug_selector(|| FLOW_DESIGNER_SELECTOR.to_owned())
        .flex()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .rounded(gpui::px(theme::CANVAS_CARD_RADIUS_PX))
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(canvas_frame(props.focus, props.bounds, body, props.on_canvas))
}
