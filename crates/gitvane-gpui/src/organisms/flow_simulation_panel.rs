use gpui::prelude::*;
use gpui::{Div, SharedString, rgb};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, action_click, button, icon_button,
    muted_text, press, press_if, pressable,
};
use crate::copy;
use crate::element_ids::{
    FLOW_SIMULATE_NEXT_ID, FLOW_SIMULATE_PREVIOUS_ID, FLOW_SIMULATE_RUN_ID, flow_outcome_id,
    flow_simulation_step_id,
};
use crate::model::{FlowAction, FlowLibraryModel, simulation_rows};
use crate::molecules::content_layout as layout;
use crate::molecules::{selectable_tab, timeline_rows_with};
use crate::theme;
use shared_types::flow::{FlowDefinition, FlowSimulation};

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
            .child(muted_text(SharedString::from(choice.node.label.clone())))
            .child(layout::wrap(layout::COMPACT).children(tabs))
    });
    layout::column(layout::NORMAL).children(rows)
}

fn trace(
    simulation: &FlowSimulation,
    position: usize,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let step = |id: &'static str, glyph, label, target: Option<usize>| {
        let target = target.filter(|target| *target < simulation.events.len());
        let action = FlowAction::SimulationStep(match target {
            Some(target) => target,
            None => position,
        });
        icon_button(
            id,
            glyph,
            label,
            IconButtonKind::Compact,
            press_if(target.is_some(), action_click(on_action, action)),
        )
    };
    let rows = timeline_rows_with(&simulation_rows(simulation), |index, row| {
        let select = action_click(on_action, FlowAction::SimulationStep(index));
        pressable(row, flow_simulation_step_id(index), press(select))
            .when(index == position, |row| row.bg(rgb(theme::palette().surface_raised)))
            .into_any_element()
    });
    layout::column(layout::NORMAL)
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
        .child(rows)
}

pub(super) fn flow_simulation_panel(
    model: &FlowLibraryModel,
    definition: &FlowDefinition,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let body = match model.simulation().result(definition) {
        Some(simulation) => trace(simulation, model.simulation().position(), on_action),
        None => layout::column(layout::NORMAL).child(muted_text(copy::FLOW_SIMULATE_EMPTY)),
    };
    layout::column(layout::LOOSE)
        .child(choices(model, definition, on_action))
        .child(button(
            ButtonKind::Primary,
            FLOW_SIMULATE_RUN_ID,
            copy::FLOW_SIMULATE_RUN,
            press(action_click(on_action, FlowAction::RunSimulation)),
        ))
        .child(body)
}
