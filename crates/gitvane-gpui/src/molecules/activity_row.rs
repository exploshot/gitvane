use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use crate::atoms::{ButtonKind, button};
use crate::element_ids::activity_action_selector;
use crate::theme;

pub fn activity_row(
    slug: &str,
    index: usize,
    title: String,
    detail: Div,
    action: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py(px(theme::palette().row_padding_y_px))
        .border_t_1()
        .border_color(rgb(theme::palette().panel_border))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().truncate().text_sm().child(SharedString::from(title)))
                .child(detail),
        )
        .child(button(
            ButtonKind::Secondary,
            SharedString::from(activity_action_selector(slug, index)),
            action,
            true,
            on_click,
        ))
}
