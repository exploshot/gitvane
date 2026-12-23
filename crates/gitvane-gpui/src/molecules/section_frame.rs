use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, div};

use gpui_base::h_flex;

pub fn section_frame(
    title: impl IntoElement,
    action: Option<AnyElement>,
    body: Option<AnyElement>,
) -> Div {
    layout::column(layout::COMPACT)
        .child(h_flex().justify_between().child(title).children(action))
        .children(body.map(|body| div().min_w_0().child(body)))
}
