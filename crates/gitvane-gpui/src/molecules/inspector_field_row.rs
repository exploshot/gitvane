use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::theme;

pub fn labelled_row(label: &'static str, value: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_sm()
        .child(
            div()
                .text_size(px(theme::TYPE_ROW_SECONDARY_PX))
                .text_color(rgb(theme::palette().text_faint))
                .child(label),
        )
        .child(value)
}

pub fn inspector_field_row(
    label: &'static str,
    value: impl Into<SharedString>,
    trailing: Option<Stateful<Div>>,
) -> Div {
    labelled_row(label, div().min_w_0().truncate().child(value.into())).children(trailing)
}

pub fn inspector_mono_field_row(label: &'static str, value: impl Into<SharedString>) -> Div {
    labelled_row(
        label,
        div().min_w_0().truncate().font_family(theme::MONO_FONT_FAMILY).child(value.into()),
    )
}
