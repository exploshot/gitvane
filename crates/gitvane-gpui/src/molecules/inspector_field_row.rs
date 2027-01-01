use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};
use gpui_base::h_flex;

use crate::atoms::muted_text;
use crate::element_ids::LABELLED_ROW_LABEL_SELECTOR;
use crate::theme::{self, ThemeStyle};

pub fn labelled_row(label: impl Into<SharedString>, value: impl IntoElement) -> Div {
    let label =
        muted_text(label).min_w_0().debug_selector(|| LABELLED_ROW_LABEL_SELECTOR.to_owned());
    field_row(label, h_flex().flex_auto().max_w_full(), value).flex_wrap()
}

fn truncating_row(label: impl Into<SharedString>, value: impl IntoElement) -> Div {
    field_row(muted_text(label), h_flex().flex_1(), value)
}

fn field_row(label: Div, slot: Div, value: impl IntoElement) -> Div {
    layout::inline(layout::NORMAL)
        .justify_between()
        .type_primary()
        .child(label)
        .child(slot.min_w_0().justify_end().child(value))
}

pub fn inspector_field_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    trailing: Option<Stateful<Div>>,
) -> Div {
    truncating_row(label, div().min_w_0().truncate().child(value.into())).children(trailing)
}

pub fn inspector_mono_field_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> Div {
    truncating_row(
        label,
        div().min_w_0().truncate().font_family(theme::MONO_FONT_FAMILY).child(value.into()),
    )
}
