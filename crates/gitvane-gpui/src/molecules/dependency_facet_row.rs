use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{
    ActionHandler, IconName, IconSize, TooltipExt, action_click, count_badge, icon_sized,
    pressable, tab_pill,
};
use crate::element_ids::{
    DEPENDENCIES_PART_FACET_LABEL, dependencies_chip_id, dependencies_facet_id,
    dependencies_part_id,
};
use crate::model::{DependencyAction, FacetRowView};
use crate::theme;

pub fn dependency_facet_row(
    row: &FacetRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let (glyph, colour) = if row.selected {
        (IconName::Check, palette.accent)
    } else {
        (IconName::Square, palette.text_muted)
    };
    let body = div()
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .child(icon_sized(glyph, IconSize::Tiny, colour))
        .child(
            div()
                .id(dependencies_part_id(DEPENDENCIES_PART_FACET_LABEL, row.value.slug()))
                .min_w_0()
                .truncate()
                .hint(SharedString::from(row.label.clone()))
                .child(SharedString::from(row.label.clone())),
        )
        .child(div().ml_auto().child(count_badge(row.count.to_string())));
    pressable(
        body,
        dependencies_facet_id(&row.value.slug()),
        true,
        action_click(on_action, DependencyAction::ToggleFacet(row.value)),
    )
}

pub fn dependency_facet_chip(
    row: &FacetRowView,
    label: &'static str,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let body = div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .child(SharedString::from(label))
        .child(count_badge(row.count.to_string()));
    pressable(
        tab_pill(body, row.selected),
        dependencies_chip_id(&row.value.slug()),
        true,
        action_click(on_action, DependencyAction::ToggleFacet(row.value)),
    )
}
