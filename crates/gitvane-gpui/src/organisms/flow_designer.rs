use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, div, rgb};

use crate::atoms::BadgeTone;
use crate::element_ids::FLOW_DESIGNER_SELECTOR;
use crate::model::{
    CULL_MARGIN_PX, CanvasBounds, FlowCanvasSession, FlowLibraryModel, RunFilter, node_state_label,
    node_state_tone, step_cards, visible_indices,
};
use crate::molecules::{FlowNodeCard, flow_node_card};
use crate::organisms::{CanvasHandler, canvas_frame, canvas_layers};
use crate::theme;
use shared_types::flow::FlowRecord;

pub struct FlowDesigner<'a> {
    pub session: &'a FlowCanvasSession,
    pub bounds: &'a CanvasBounds,
    pub focus: &'a FocusHandle,
    pub on_canvas: &'a CanvasHandler,
}

pub fn flow_designer(
    props: &FlowDesigner<'_>,
    record: &FlowRecord,
    model: &FlowLibraryModel,
) -> Div {
    let scene = props.session.scene();
    let steps = step_cards(record);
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
    let body = canvas_layers(viewport, scene, true, cards, props.bounds, props.on_canvas);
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
