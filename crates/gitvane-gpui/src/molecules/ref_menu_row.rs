use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::{IconSize, icon_sized, tone_colors, tone_glyph};
use crate::copy;
use crate::model::{GraphRefView, RefRowKind};
use crate::theme;

fn kind_detail(kind: RefRowKind) -> &'static str {
    match kind {
        RefRowKind::RemoteBranch => copy::GRAPH_REF_KIND_REMOTE,
        RefRowKind::Tag => copy::GRAPH_REF_KIND_TAG,
        _ => copy::GRAPH_REF_KIND_LOCAL,
    }
}

pub fn ref_menu_row(entry: &GraphRefView) -> Div {
    let palette = theme::palette();
    let text = tone_colors(entry.tone).text;
    let read_only = entry.kind != RefRowKind::LocalBranch;
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::GRAPH_MENU_ROW_HEIGHT_PX))
        .gap(px(theme::GRAPH_MENU_ROW_GAP_PX))
        .px(px(theme::GRAPH_MENU_ROW_PADDING_X_PX))
        .text_size(px(theme::GRAPH_MENU_ROW_TEXT_PX))
        .text_color(rgb(palette.text))
        .child(icon_sized(tone_glyph(entry.tone), IconSize::Chip, text))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(SharedString::from(entry.id.clone())))
                .child(
                    div()
                        .truncate()
                        .text_size(px(theme::GRAPH_MENU_DETAIL_TEXT_PX))
                        .text_color(rgb(palette.text_muted))
                        .child(kind_detail(entry.kind)),
                ),
        )
        .when(entry.current(), |row| {
            row.child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(palette.success))
                    .child(copy::GRAPH_REF_MENU_CURRENT),
            )
        })
        .when(read_only && !entry.current(), |row| {
            row.child(
                div()
                    .flex_none()
                    .text_color(rgb(palette.text_muted))
                    .child(copy::GRAPH_REF_MENU_READ_ONLY),
            )
        })
}
