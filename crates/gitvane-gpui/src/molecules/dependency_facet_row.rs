use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, IconName, IconSize, TooltipExt, action_press, count_badge, icon_sized, pressable,
};
use crate::element_ids::{
    DEPENDENCIES_PART_FACET_LABEL, dependencies_chip_id, dependencies_facet_id,
    dependencies_part_id,
};
use crate::model::{DependencyAction, FacetRowView, FacetValue};
use crate::theme::{self, ThemeStyle};

fn shown_label(row: &FacetRowView) -> &str {
    let folders = matches!(row.value, FacetValue::Manifest(_));
    match row.label.rmatch_indices('/').nth(1).filter(|_| folders) {
        Some((cut, slash)) => &row.label[cut + slash.len()..],
        None => &row.label,
    }
}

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
    let body = layout::inline(layout::NORMAL)
        .type_primary()
        .child(icon_sized(glyph, IconSize::Tiny, colour))
        .child(
            div()
                .id(dependencies_part_id(DEPENDENCIES_PART_FACET_LABEL, row.value.slug()))
                .min_w_0()
                .truncate()
                .hint(SharedString::from(row.label.clone()))
                .child(SharedString::from(shown_label(row).to_owned())),
        )
        .child(div().ml_auto().child(count_badge(row.count_text())));
    pressable(
        body,
        dependencies_facet_id(&row.value.slug()),
        action_press(on_action, DependencyAction::ToggleFacet(row.value)),
    )
}

pub fn dependency_facet_chip(
    row: &FacetRowView,
    label: impl Into<SharedString>,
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
    let body = layout::inline(px(theme::SPACE_6_PX))
        .flex_none()
        .h(px(theme::sized(theme::DEPENDENCY_FACET_CHIP_HEIGHT_PX)))
        .px(px(theme::SPACE_10_PX))
        .rounded_full()
        .border_1()
        .border_color(border)
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .text_color(rgb(text))
        .map(|chip| {
            if row.selected {
                chip.bg(selected_fill)
            } else {
                chip.hover(|chip| chip.bg(rgb(palette.wash_hover)))
            }
        })
        .child(label.into())
        .child(
            div()
                .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                .text_color(rgb(count))
                .font_features(theme::tabular_figures())
                .child(row.count_text()),
        );
    pressable(
        body,
        dependencies_chip_id(&row.value.slug()),
        action_press(on_action, DependencyAction::ToggleFacet(row.value)),
    )
}
