use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, IconName, IconSize, TooltipExt, action_click, count_badge, icon_sized, press,
    pressable,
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
        press(action_click(on_action, DependencyAction::ToggleFacet(row.value))),
    )
}

pub fn dependency_facet_chip(
    row: &FacetRowView,
    label: &'static str,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let (text, count, border) = if row.selected {
        (
            palette.accent,
            palette.accent,
            theme::tint(palette.accent, theme::DEPENDENCY_FACET_SELECTED_BORDER_PERCENT).rgba(),
        )
    } else {
        (palette.text_muted, palette.text_faint, rgb(palette.border))
    };
    let selected_fill =
        theme::tint(palette.accent, theme::DEPENDENCY_FACET_SELECTED_BACKGROUND_PERCENT).rgba();
    let body = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::DEPENDENCY_CHIP_PADDING_X_PX))
        .h(px(theme::DEPENDENCY_FACET_CHIP_HEIGHT_PX))
        .px(px(theme::DEPENDENCY_FACET_CHIP_PADDING_X_PX))
        .rounded_full()
        .border_1()
        .border_color(border)
        .text_size(px(theme::DEPENDENCY_TABLE_TEXT_PX))
        .text_color(rgb(text))
        .map(|chip| {
            if row.selected {
                chip.bg(selected_fill)
            } else {
                chip.hover(|chip| chip.bg(rgb(palette.wash_hover)))
            }
        })
        .child(SharedString::from(label))
        .child(
            div()
                .text_size(px(theme::TYPE_CAPTION_PX))
                .text_color(rgb(count))
                .font_features(theme::tabular_figures())
                .child(row.count.to_string()),
        );
    pressable(
        body,
        dependencies_chip_id(&row.value.slug()),
        press(action_click(on_action, DependencyAction::ToggleFacet(row.value))),
    )
}
