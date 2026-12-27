use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, MouseButton, SharedString, div};

use crate::atoms::info_hint;
use crate::copy::About;

pub fn explained_title(
    name: impl IntoElement,
    id: SharedString,
    title: &'static str,
    about: &'static About,
) -> Div {
    let hint = div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(info_hint(id, title, about));
    layout::inline(layout::NORMAL).child(name).child(hint)
}
