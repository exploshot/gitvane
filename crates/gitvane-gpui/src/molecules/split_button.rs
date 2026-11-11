use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};

use crate::theme;

pub fn ghost_split(primary: Stateful<Div>, chevron: Stateful<Div>) -> Div {
    div().flex().items_center().child(primary).child(chevron)
}

pub fn split_button(primary: Stateful<Div>, chevron: Stateful<Div>) -> Div {
    let border = rgb(theme::palette().border);
    div()
        .flex()
        .items_stretch()
        .overflow_hidden()
        .rounded(px(theme::CONTROL_BUTTON_RADIUS_PX))
        .border(px(theme::PANEL_BORDER_PX))
        .border_color(border)
        .child(primary)
        .child(
            div().flex().border_l(px(theme::PANEL_BORDER_PX)).border_color(border).child(chevron),
        )
}
