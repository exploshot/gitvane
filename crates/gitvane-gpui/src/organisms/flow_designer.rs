use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{Div, FocusHandle};

use crate::atoms::BadgeTone;
use crate::copy;
use crate::element_ids::FLOW_DESIGNER_SELECTOR;
use crate::model::{
    CanvasBounds, CanvasView, EdgeLabels, FlowCanvasSession, FlowLibraryModel, Rect, flow_ports,
    node_state_label, node_state_tone, step_cards,
};
use crate::molecules::{FlowNodeCard, FlowPortChip, flow_node_card, flow_port_chip};
use crate::organisms::{
    CanvasHandler, CanvasLight, LayerFocus, canvas_layers, framed_canvas, visible_cards, wire_layer,
};
use workspace_runtime::flows::{FlowNodeProblem, node_problems};

pub struct FlowDesigner<'a> {
    pub session: &'a FlowCanvasSession,
    pub bounds: &'a CanvasBounds,
    pub focus: &'a FocusHandle,
    pub on_canvas: &'a CanvasHandler,
}

fn problem_label(problem: FlowNodeProblem) -> &'static str {
    match problem {
        FlowNodeProblem::Settings => copy::FLOW_PROBLEM_SETTINGS,
        FlowNodeProblem::UnwiredOutcome => copy::FLOW_PROBLEM_UNWIRED,
        FlowNodeProblem::Unreachable => copy::FLOW_PROBLEM_UNREACHABLE,
    }
}

pub fn flow_designer(
    props: &FlowDesigner<'_>,
    canvas: &CanvasView<'_>,
    model: &FlowLibraryModel,
) -> Div {
    let definition = canvas.definition;
    let scene = props.session.scene();
    let steps = step_cards(definition, model.accounts());
    let viewport = props.session.viewport();
    let mut states: HashMap<&str, (BadgeTone, &'static str)> = canvas
        .execution
        .into_iter()
        .flat_map(|execution| execution.nodes.iter())
        .map(|node| {
            (node.node_id.as_str(), (node_state_tone(node.state), node_state_label(node.state)))
        })
        .collect();
    states.extend(
        canvas.simulation.into_iter().flat_map(|simulation| &simulation.events).map(|event| {
            (event.node_id.as_str(), (BadgeTone::Success, copy::FLOW_SIMULATE_ON_PATH))
        }),
    );
    if !canvas.read_only {
        states.extend(
            node_problems(definition)
                .into_iter()
                .map(|(id, problem)| (id, (BadgeTone::Warning, problem_label(problem)))),
        );
    }
    let mut cards = visible_cards(scene, viewport, |slot, rect| {
        let card = steps.get(slot)?;
        Some(flow_node_card(&FlowNodeCard::step(
            card,
            rect,
            model.canvas_step() == Some(card.id.as_str()),
            states.get(card.id.as_str()).copied(),
            viewport.scale,
        )))
    });
    let ports = if canvas.read_only { Vec::new() } else { flow_ports(definition, scene, viewport) };
    let port_rects: Vec<Rect> = ports.iter().map(|port| port.rect).collect();
    cards.extend(ports.iter().filter_map(|port| {
        let node = definition.nodes.get(port.slot)?;
        Some(
            flow_port_chip(&FlowPortChip {
                node: &node.id,
                port,
                armed: props.session.wire_origin() == Some((port.slot, port.outcome)),
            })
            .into_any_element(),
        )
    }));
    let body = canvas_layers(
        (viewport, viewport.zoom_percent()),
        scene,
        Some(EdgeLabels { obstacles: &port_rects, strict: true }),
        cards,
        props.bounds,
        props.on_canvas,
        LayerFocus { fit_width: false, reset_zoom: false, lanes: false, light: CanvasLight::Even },
    )
    .children(props.session.wire_preview().map(wire_layer));
    framed_canvas(props.focus, props.bounds, body, props.on_canvas)
        .debug_selector(|| FLOW_DESIGNER_SELECTOR.to_owned())
        .flex_1()
        .min_h_0()
}
