use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, IconName, IconSize, action_click, button, icon_sized, pressable,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_CHIPS_SELECTOR, DEPENDENCIES_CLEAR_ID, dependencies_chip_id,
};
use crate::model::{DependencyAction, DependencyInventoryView};
use crate::theme;

pub fn dependency_chips(
    view: &DependencyInventoryView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    let selected: Vec<_> =
        view.facets.iter().flat_map(|group| &group.rows).filter(|row| row.selected).collect();
    (!selected.is_empty()).then(|| {
        let palette = theme::palette();
        div()
            .debug_selector(|| DEPENDENCIES_CHIPS_SELECTOR.to_owned())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(selected.into_iter().map(|row| {
                pressable(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .text_xs()
                        .rounded_full()
                        .bg(palette.accent_bg.rgba())
                        .text_color(gpui::rgb(palette.accent))
                        .child(SharedString::from(row.label.clone()))
                        .child(icon_sized(IconName::X, IconSize::Tiny, palette.accent)),
                    dependencies_chip_id(&format!("{:?}", row.value)),
                    true,
                    action_click(on_action, DependencyAction::ToggleFacet(row.value)),
                )
            }))
            .child(button(
                ButtonKind::Ghost,
                DEPENDENCIES_CLEAR_ID,
                copy::DEPENDENCY_CLEAR_FILTERS,
                true,
                action_click(on_action, DependencyAction::ClearFilters),
            ))
    })
}
