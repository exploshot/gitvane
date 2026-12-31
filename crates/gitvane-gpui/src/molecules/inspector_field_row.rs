use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};
use gpui_base::h_flex;

use crate::atoms::muted_text;
use crate::theme::{self, ThemeStyle};

pub fn labelled_row(label: impl Into<SharedString>, value: impl IntoElement) -> Div {
    layout::inline(layout::NORMAL)
        .justify_between()
        .type_primary()
        .child(muted_text(label))
        .child(h_flex().flex_1().min_w_0().justify_end().child(value))
}

pub fn inspector_field_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    trailing: Option<Stateful<Div>>,
) -> Div {
    labelled_row(label, div().min_w_0().truncate().child(value.into())).children(trailing)
}

pub fn inspector_mono_field_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> Div {
    labelled_row(
        label,
        div().min_w_0().truncate().font_family(theme::MONO_FONT_FAMILY).child(value.into()),
    )
}
