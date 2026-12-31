use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, MouseButton, SharedString, Stateful, div};

use crate::atoms::{info_hint, section_title};
use crate::copy::About;
use crate::element_ids::info_hint_id;

pub fn explained_title(
    name: impl IntoElement,
    key: &str,
    title: impl Into<SharedString>,
    about: &'static About,
) -> Div {
    noted_title(name, key, title, about, None)
}

pub fn noted_title(
    name: impl IntoElement,
    key: &str,
    title: impl Into<SharedString>,
    about: &'static About,
    note: Option<SharedString>,
) -> Div {
    layout::inline(layout::NORMAL).child(name).child(title_hint(key, title, about, note))
}

fn title_hint(
    key: &str,
    title: impl Into<SharedString>,
    about: &'static About,
    note: Option<SharedString>,
) -> Div {
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(info_hint(info_hint_id(key), title, about).noted(note))
}

pub fn explained_menu_row(
    entry: Stateful<Div>,
    key: &str,
    title: impl Into<SharedString>,
    about: &'static About,
) -> Stateful<Div> {
    entry.child(title_hint(key, title, about, None))
}

pub fn explained_heading(key: &str, label: impl Into<SharedString>, about: &'static About) -> Div {
    let label = label.into();
    explained_title(section_title(label.clone()), key, label, about)
}

pub fn explained_input(
    key: &str,
    label: impl Into<SharedString>,
    about: &'static About,
    input: impl IntoElement,
) -> Div {
    layout::column(layout::COMPACT).child(explained_heading(key, label, about)).child(input)
}
