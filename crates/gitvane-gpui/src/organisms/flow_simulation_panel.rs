use gpui::prelude::*;
use gpui::{Div, SharedString, div};
use shared_types::flow::{FlowDefinition, FlowSimulation};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, action_click, action_press, button,
    icon_button, info_hint, meta_text, muted_text, press, text_action,
};
use crate::copy;
use crate::element_ids::{
    FLOW_RELEASE_PATH_HINT_ID, FLOW_SIMULATE_HINT_ID, FLOW_SIMULATE_NEXT_ID,
    FLOW_SIMULATE_PREVIOUS_ID, FLOW_SIMULATE_RUN_ID, flow_outcome_id, flow_simulation_step_id,
};
use crate::model::{FlowAction, FlowLibraryModel};
use crate::molecules::content_layout as layout;
use crate::molecules::selectable_tab;
use crate::organisms::flow_designer::{FlowDesigner, flow_designer};
use crate::organisms::flow_steps::{section, side_column};

fn choices(
    model: &FlowLibraryModel,
    definition: &FlowDefinition,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let rows = model.simulation().choices(definition).into_iter().map(|choice| {
        let tabs = choice.outcomes.iter().filter_map(|&outcome| {
            let pick = FlowAction::ChooseOutcome { node: choice.node.id.clone(), outcome };
            Some(selectable_tab(
                flow_outcome_id(&choice.node.id, outcome),
                copy::flow_outcome_text(outcome)?,
                choice.chosen == outcome,
                action_click(on_action, pick),
            ))
        });
        layout::column(layout::COMPACT)
            .child(muted_text(SharedString::from(copy::step_name(
                &choice.node.id,
                &choice.node.label,
            ))))
            .child(layout::wrap(layout::COMPACT).children(tabs))
    });
    layout::column(layout::NORMAL).children(rows)
}

fn trace(
    definition: &FlowDefinition,
    simulation: &FlowSimulation,
    position: usize,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let step = |id: &'static str, glyph, label, target: Option<usize>| {
        let handler = target
            .filter(|target| *target < simulation.events.len())
            .and_then(|target| press(action_click(on_action, FlowAction::SimulationStep(target))));
        icon_button(id, glyph, label, IconButtonKind::Compact, handler)
    };
    let rows = simulation.events.iter().enumerate().map(|(index, event)| {
        let node = definition.nodes.iter().find(|node| node.id == event.node_id);
        let name = node
            .map_or_else(|| event.node_id.clone(), |node| copy::step_name(&node.id, &node.label));
        let pick = action_press(on_action, FlowAction::SimulationStep(index));
        layout::inline(layout::NORMAL)
            .child(meta_text((index + 1).to_string()))
            .child(text_action(flow_simulation_step_id(index), name, pick))
            .children((index == position).then(|| meta_text(copy::FLOW_SIMULATE_ON_PATH)))
    });
    section(&copy::flow_path_title(simulation.events.len()))
        .child(
            layout::inline(layout::NORMAL)
                .child(step(
                    FLOW_SIMULATE_PREVIOUS_ID,
                    IconName::ChevronLeft,
                    copy::FLOW_SIMULATE_PREVIOUS,
                    position.checked_sub(1),
                ))
                .child(step(
                    FLOW_SIMULATE_NEXT_ID,
                    IconName::ChevronRight,
                    copy::FLOW_SIMULATE_NEXT,
                    position.checked_add(1),
                )),
        )
        .children(rows)
}

fn side(
    model: &FlowLibraryModel,
    definition: &FlowDefinition,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let releases = definition.nodes.iter().any(|node| node.settings.release.is_some());
    let (id, title, paragraphs) = if releases {
        (FLOW_RELEASE_PATH_HINT_ID, copy::FLOW_TAB_SIMULATE, copy::FLOW_RELEASE_PATH_HINT)
    } else {
        (FLOW_SIMULATE_HINT_ID, copy::FLOW_SIMULATE_IF, copy::FLOW_SIMULATE_HINT)
    };
    let head = layout::inline(layout::NORMAL)
        .child(muted_text(title))
        .child(info_hint(id, title, paragraphs));
    let result = model.simulation().result(definition);
    layout::column(layout::LOOSE)
        .child(head)
        .child(choices(model, definition, on_action))
        .child(button(
            ButtonKind::Primary,
            FLOW_SIMULATE_RUN_ID,
            copy::FLOW_SIMULATE_RUN,
            action_press(on_action, FlowAction::RunSimulation),
        ))
        .children(result.map(|simulation| {
            trace(definition, simulation, model.simulation().position(), on_action)
        }))
}

pub(super) fn flow_simulation(
    model: &FlowLibraryModel,
    designer: &FlowDesigner<'_>,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let body = div().flex().flex_1().min_h_0().gap_3();
    let (Some(canvas), Some(definition)) = (model.canvas(), model.working()) else {
        return body;
    };
    body.child(
        layout::column(layout::NORMAL)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(flow_designer(designer, &canvas, model)),
    )
    .child(side_column(side(model, definition, on_action)))
}
