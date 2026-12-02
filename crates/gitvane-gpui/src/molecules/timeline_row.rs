use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb, rgba};

use crate::atoms::{BadgeTone, IconName, IconSize, TooltipExt, icon_sized, meta_text};
use crate::element_ids::review_timeline_row_id;
use crate::model::TimelineRow;
use crate::theme;
use gpui_base::v_flex;

fn node_icon(tone: BadgeTone) -> IconName {
    match tone {
        BadgeTone::Success => IconName::CircleCheck,
        BadgeTone::Danger => IconName::CircleX,
        BadgeTone::Warning => IconName::Loader,
        _ => IconName::CircleDot,
    }
}

fn timeline_row(index: usize, row: &TimelineRow, last: bool) -> Div {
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
        .child(v_flex().flex_none().items_center().child(node).child(rail))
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
                    v_flex()
                        .min_w_0()
                        .child(
                            div().text_sm().truncate().child(SharedString::from(row.label.clone())),
                        )
                        .children(row.state.map(meta_text)),
                )
                .children(row.timing.clone().map(|timing| {
                    meta_text(timing)
                        .id(review_timeline_row_id(index))
                        .flex_none()
                        .font_family(theme::MONO_FONT_FAMILY)
                        .when_some(row.absolute.clone(), |timing, absolute| timing.hint(absolute))
                })),
        )
}

pub fn timeline_rows(rows: &[TimelineRow]) -> Div {
    let last = rows.len().saturating_sub(1);
    v_flex().children(
        rows.iter().enumerate().map(|(index, row)| timeline_row(index, row, index == last)),
    )
}
