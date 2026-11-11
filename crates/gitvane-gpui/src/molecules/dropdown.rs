use gpui::prelude::*;
use gpui::{Anchor, AnyElement, Div, anchored, deferred, div, point, px};

use crate::theme;

pub fn dropdown_host(
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    width_px: f32,
    align_end: bool,
) -> Div {
    let (anchor, edge) = if align_end {
        (Anchor::TopRight, div().absolute().right_0().bottom_0())
    } else {
        (Anchor::TopLeft, div().absolute().left_0().bottom_0())
    };
    let popover = panel.map(|panel| {
        deferred(
            anchored()
                .anchor(anchor)
                .offset(point(px(0.), px(theme::MENU_GAP_PX)))
                .snap_to_window()
                .child(div().occlude().w(px(width_px)).child(panel)),
        )
        .with_priority(1)
    });
    div().relative().flex_none().child(trigger).children(popover.map(|popover| edge.child(popover)))
}

pub fn dropdown_panel(rows: impl IntoIterator<Item = impl IntoElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .py_1()
        .rounded(px(theme::CHROME_RADIUS_PX))
        .border_1()
        .border_color(gpui::rgb(theme::palette().border))
        .bg(gpui::rgb(theme::palette().surface_raised))
        .children(rows)
        .into_any_element()
}
