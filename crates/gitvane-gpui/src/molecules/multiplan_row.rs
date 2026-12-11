use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, div, px, rgb, transparent_black};
use gpui_base::v_flex;

use crate::atoms::{
    Avatar, ButtonKind, ClickHandler, avatar, button, inline_row, meta_text, pressable,
};
use crate::model::MultiplanQueueRow;
use crate::theme;

pub fn queue_row(
    row: &MultiplanQueueRow,
    selected: bool,
    row_id: impl Into<ElementId>,
    action_id: impl Into<ElementId>,
    on_focus: ClickHandler,
    on_action: ClickHandler,
) -> Div {
    inline_row()
        .rounded(px(theme::RADIUS_MD_PX))
        .when(selected, |item| item.bg(theme::palette().accent_bg.rgba()))
        .child(
            pressable(
                v_flex()
                    .py_1()
                    .child(meta_text(row.key.clone()))
                    .child(div().truncate().child(SharedString::from(row.title.clone())))
                    .child(meta_text(row.repository.clone())),
                row_id,
                Some(on_focus),
            )
            .flex_1()
            .min_w_0(),
        )
        .child(button(ButtonKind::Secondary, action_id, row.action, Some(on_action)).flex_none())
}

pub fn step_circle(number: usize) -> Avatar {
    let palette = theme::palette();
    avatar(number.to_string(), theme::MULTIPLAN_STEP_CIRCLE_PX)
        .bg(transparent_black())
        .border_1()
        .border_color(rgb(palette.control_border))
        .text_color(rgb(palette.text_muted))
}
