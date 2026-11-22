use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, badge, button, count_badge, pressable, tab_pill,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_CHIPS_SELECTOR, DEPENDENCIES_CLEAR_ID, DEPENDENCIES_DELTA_SUMMARY_SELECTOR,
    dependencies_chip_id,
};
use crate::model::{
    CHIP_FACETS, DependencyAction, DependencyCompareSummary, DependencyInventoryView,
};
use crate::molecules::advisory_chips;

fn summary_row(summary: &DependencyCompareSummary) -> Div {
    div()
        .debug_selector(|| DEPENDENCIES_DELTA_SUMMARY_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .children(summary.kinds.iter().map(|&(kind, count)| {
            badge(copy::dependency_delta_count(kind.label(), count), kind.tone())
        }))
        .child(advisory_chips(count_label(summary.introduced), count_label(summary.fixed)))
}

fn count_label(count: usize) -> Vec<String> {
    (count > 0).then(|| count.to_string()).into_iter().collect()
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
            let body = div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(SharedString::from(label))
                .child(count_badge(row.count.to_string()));
            Some(pressable(
                tab_pill(body, row.selected),
                dependencies_chip_id(&value.slug()),
                true,
                action_click(on_action, DependencyAction::ToggleFacet(value)),
            ))
        }))
        .children(view.summary.as_ref().map(summary_row))
        .when(view.filtered, |chips| {
            chips.child(button(
                ButtonKind::Ghost,
                DEPENDENCIES_CLEAR_ID,
                copy::DEPENDENCY_CLEAR_FILTERS,
                true,
                action_click(on_action, DependencyAction::ClearFilters),
            ))
        })
}
