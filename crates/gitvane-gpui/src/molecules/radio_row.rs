use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{ClickHandler, hover_wash, meta_text, pressable, selected_wash};
use crate::theme;

fn radio(selected: bool) -> Div {
    let palette = theme::palette();
    let edge = if selected { palette.accent } else { palette.control_border };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::RADIO_SIZE_PX))
        .rounded_full()
        .border_1()
        .border_color(rgb(edge))
        .when(selected, |ring| {
            ring.child(div().size(px(theme::RADIO_DOT_PX)).rounded_full().bg(rgb(palette.accent)))
        })
}

pub fn radio_row(
    id: SharedString,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    selected: bool,
    on_click: ClickHandler,
) -> Stateful<Div> {
    let selector = id.clone();
    let row = pressable(
        selected_wash(
            div()
                .flex()
                .items_center()
                .w_full()
                .gap(px(theme::SPACE_3_PX))
                .px(px(theme::SPACE_3_PX))
                .py(px(theme::SPACE_2_PX))
                .rounded(px(theme::RADIUS_MD_PX)),
            selected,
        )
        .child(radio(selected))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().text_sm().child(label.into()))
                .children(detail.map(meta_text)),
        ),
        id,
        true,
        move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
            if !selected {
                on_click(event, window, cx);
            }
        },
    )
    .debug_selector(move || selector.to_string());
    hover_wash(row)
}
