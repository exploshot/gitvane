use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, TooltipExt, action_click, meta_text, press, pressable, status_dot,
};
use crate::element_ids::review_timeline_row_id;
use crate::model::TimelineRow;
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn timeline_row(index: usize, row: &TimelineRow, last: bool) -> Div {
    let palette = theme::palette();
    let color = row.tone.color();
    let node = status_dot(color).mt_1();
    let rail = div()
        .flex_1()
        .w(px(theme::AGENT_TIMELINE_RAIL_PX))
        .min_h(px(theme::SPACE_8_PX))
        .when(!last, |rail| rail.bg(rgb(palette.border)));
    layout::row(px(theme::SPACE_8_PX))
        .child(v_flex().flex_none().items_center().child(node).child(rail))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .justify_between()
                .gap_2()
                .pb(px(theme::SPACE_8_PX))
                .child(
                    v_flex()
                        .min_w_0()
                        .child(div().type_primary().child(SharedString::from(row.label.clone())))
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

pub fn pickable_timeline_rows<A: Clone + 'static>(
    rows: &[TimelineRow],
    on_action: &ActionHandler<A>,
    pick: impl Fn(usize) -> Option<(SharedString, A, bool)>,
) -> Div {
    let last = rows.len().saturating_sub(1);
    v_flex().children(rows.iter().enumerate().map(|(index, row)| {
        let row = timeline_row(index, row, index == last);
        let Some((id, action, selected)) = pick(index) else {
            return row.into_any_element();
        };
        pressable(row, id, press(action_click(on_action, action)))
            .when(selected, |row| row.bg(rgb(theme::palette().surface_raised)))
            .into_any_element()
    }))
}
