use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use crate::atoms::secondary_button;
use crate::element_ids::activity_action_selector;
use crate::theme::{self, ThemeStyle};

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
        .px(px(theme::SPACE_16_PX))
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
                .child(div().truncate().type_primary().child(SharedString::from(title)))
                .child(detail),
        )
        .child(secondary_button(
            SharedString::from(activity_action_selector(slug, index)),
            action,
            on_click,
        ))
}
