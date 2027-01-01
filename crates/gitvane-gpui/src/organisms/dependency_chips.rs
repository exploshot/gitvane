use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, FontWeight, px, rgb};

use crate::atoms::{ActionHandler, ButtonKind, action_press, button};
use crate::copy;
use crate::element_ids::{DEPENDENCIES_CLEAR_ID, DEPENDENCIES_DELTA_SUMMARY_SELECTOR};
use crate::model::{
    CHIP_FACETS, DependencyAction, DependencyCompareSummary, DependencyInventoryView,
};
use crate::molecules::dependency_facet_chip;
use crate::theme;

fn summary_row(summary: &DependencyCompareSummary) -> Div {
    let palette = theme::palette();
    layout::inline(layout::LOOSE)
        .flex_wrap()
        .debug_selector(|| DEPENDENCIES_DELTA_SUMMARY_SELECTOR.to_owned())
        .ml_auto()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(theme::sized(theme::TEXT_DETAIL_PX)))
        .text_color(rgb(palette.text_secondary))
        .children(
            summary
                .kinds
                .iter()
                .map(|&(kind, count)| copy::dependency_delta_count(kind.label().as_str(), count)),
        )
        .children(
            [
                (summary.introduced, copy::DEPENDENCY_SUMMARY_INTRODUCED),
                (summary.fixed, copy::DEPENDENCY_SUMMARY_FIXED),
                (summary.incomparable, copy::DEPENDENCY_SUMMARY_INCOMPARABLE),
            ]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, label)| copy::dependency_delta_count(label.as_str(), count)),
        )
        .children(summary.deny_toml_changed.then(|| copy::DEPENDENCY_DENY_CHANGED.to_string()))
        .children(summary.licenses_unread.as_deref().map(copy::dependency_licences_unread))
}

pub fn dependency_chips(
    view: &DependencyInventoryView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    layout::inline(layout::COMPACT)
        .min_h(px(theme::sized(theme::BUTTON_H_PX)))
        .flex_wrap()
        .children(CHIP_FACETS.into_iter().filter_map(|(value, label)| {
            let row =
                view.facets.iter().flat_map(|group| &group.rows).find(|row| row.value == value)?;
            if row.count.is_none_or(|count| count == 0) && !row.selected {
                return None;
            }
            Some(dependency_facet_chip(row, label, on_action))
        }))
        .children(view.summary.as_ref().map(summary_row))
        .when(view.filtered, |chips| {
            chips.child(button(
                ButtonKind::Ghost,
                DEPENDENCIES_CLEAR_ID,
                copy::DEPENDENCY_CLEAR_FILTERS,
                action_press(on_action, DependencyAction::ClearFilters),
            ))
        })
}
