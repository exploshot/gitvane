use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb, rgba};

use crate::atoms::{BadgeTone, IconName, IconSize, icon_sized, meta_text};
use crate::model::TimelineRow;
use crate::theme;

fn node_icon(tone: BadgeTone) -> IconName {
    match tone {
        BadgeTone::Success => IconName::CircleCheck,
        BadgeTone::Danger => IconName::CircleX,
        BadgeTone::Warning => IconName::Loader,
        _ => IconName::CircleDot,
    }
}

fn timeline_row(row: &TimelineRow, last: bool) -> Div {
    let palette = theme::palette();
    let color = row.tone.color();
    let node = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::AGENT_TIMELINE_NODE_PX))
        .rounded_full()
        .bg(rgba((color << 8) | theme::AGENT_TONE_WASH_ALPHA))
        .child(icon_sized(node_icon(row.tone), IconSize::Chip, color));
    let rail = div()
        .flex_1()
        .w(px(theme::AGENT_TIMELINE_RAIL_PX))
        .min_h(px(theme::AGENT_TIMELINE_GAP_PX))
        .when(!last, |rail| rail.bg(rgb(palette.border)));
    div()
        .flex()
        .gap(px(theme::AGENT_TIMELINE_GAP_PX))
        .child(div().flex().flex_col().flex_none().items_center().child(node).child(rail))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .justify_between()
                .gap_2()
                .pb(px(theme::AGENT_TIMELINE_GAP_PX))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div().text_sm().truncate().child(SharedString::from(row.label.clone())),
                        )
                        .child(meta_text(row.state)),
                )
                .children(row.timing.clone().map(|timing| {
                    meta_text(timing).flex_none().font_family(theme::MONO_FONT_FAMILY)
                })),
        )
}

pub fn timeline_rows(rows: &[TimelineRow]) -> Div {
    let last = rows.len().saturating_sub(1);
    div()
        .flex()
        .flex_col()
        .children(rows.iter().enumerate().map(|(index, row)| timeline_row(row, index == last)))
}
