use gpui::prelude::*;
use gpui::{AnyElement, Div, Stateful, div, px};

use crate::atoms::{ActionHandler, action_click, section_title};
use crate::copy;
use crate::element_ids::FLOW_OVERVIEW_SELECTOR;
use crate::model::{FlowAction, FlowLibraryModel, flow_detail_rows, step_cards};
use crate::molecules::{flow_step_card, flow_step_connector, inspector_field_row};
use crate::theme;
use shared_types::flow::FlowRecord;

fn pipeline(
    record: &FlowRecord,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let cards = step_cards(record);
    let last = cards.len().saturating_sub(1);
    let steps: Vec<AnyElement> = cards
        .iter()
        .enumerate()
        .flat_map(|(position, card)| {
            let selected = model.step() == Some(card.id.as_str());
            let connector =
                (position < last).then(|| flow_step_connector(card.branch).into_any_element());
            [
                Some(
                    flow_step_card(
                        card,
                        selected,
                        action_click(on_action, FlowAction::SelectStep(card.id.clone())),
                    )
                    .into_any_element(),
                ),
                connector,
            ]
        })
        .flatten()
        .collect();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(section_title(copy::FLOW_STEPS_TITLE))
        .child(div().flex().flex_col().pt_2().children(steps))
}

fn details(record: &FlowRecord) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(theme::FLOW_DETAILS_WIDTH_PX))
        .gap_2()
        .child(section_title(copy::FLOW_DETAILS_TITLE))
        .children(
            flow_detail_rows(record)
                .into_iter()
                .map(|row| inspector_field_row(row.label, row.value, None)),
        )
}

pub fn flow_overview(
    record: &FlowRecord,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Stateful<Div> {
    div()
        .id(FLOW_OVERVIEW_SELECTOR)
        .debug_selector(|| FLOW_OVERVIEW_SELECTOR.to_owned())
        .flex()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .gap(px(theme::FLOW_DETAILS_GAP_PX))
        .child(pipeline(record, model, on_action))
        .child(details(record))
}
