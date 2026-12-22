use gpui::prelude::*;
use gpui::{Div, FontWeight, div, px, rgb};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, press};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_CHIPS_SELECTOR, DEPENDENCIES_CLEAR_ID, DEPENDENCIES_DELTA_SUMMARY_SELECTOR,
};
use crate::model::{
    CHIP_FACETS, DependencyAction, DependencyCompareSummary, DependencyInventoryView,
};
use crate::molecules::dependency_facet_chip;
use crate::theme;

fn summary_row(summary: &DependencyCompareSummary) -> Div {
    let palette = theme::palette();
    div()
        .debug_selector(|| DEPENDENCIES_DELTA_SUMMARY_SELECTOR.to_owned())
        .ml_auto()
        .flex()
        .items_center()
        .gap_3()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(theme::TEXT_DETAIL_PX))
        .text_color(rgb(palette.text_secondary))
        .children(
            summary
                .kinds
                .iter()
                .map(|&(kind, count)| copy::dependency_delta_count(kind.label(), count)),
        )
        .children(
            [
                (summary.introduced, copy::DEPENDENCY_SUMMARY_INTRODUCED),
                (summary.fixed, copy::DEPENDENCY_SUMMARY_FIXED),
                (summary.incomparable, copy::DEPENDENCY_SUMMARY_INCOMPARABLE),
            ]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, label)| copy::dependency_delta_count(label, count)),
        )
}

pub fn dependency_chips(
    view: &DependencyInventoryView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    div()
        .debug_selector(|| DEPENDENCIES_CHIPS_SELECTOR.to_owned())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(CHIP_FACETS.into_iter().filter_map(|(value, label)| {
            let row =
                view.facets.iter().flat_map(|group| &group.rows).find(|row| row.value == value)?;
            Some(dependency_facet_chip(row, label, on_action))
        }))
        .children(view.summary.as_ref().map(summary_row))
        .when(view.filtered, |chips| {
            chips.child(button(
                ButtonKind::Ghost,
                DEPENDENCIES_CLEAR_ID,
                copy::DEPENDENCY_CLEAR_FILTERS,
                press(action_click(on_action, DependencyAction::ClearFilters)),
            ))
        })
}
