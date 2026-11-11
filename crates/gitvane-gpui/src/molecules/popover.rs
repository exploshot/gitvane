use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Anchor, AnyElement, Bounds, Div, Pixels, anchored, canvas, deferred, div, point, px};

use crate::atoms::{SurfaceVariant, surface};
use crate::theme;

pub fn popover_host(
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    width_px: f32,
) -> Div {
    let popover = panel.map(|panel| {
        deferred(
            anchored()
                .anchor(Anchor::BottomLeft)
                .offset(point(px(0.), px(-theme::MESSAGE_POPOVER_GAP_PX)))
                .snap_to_window()
                .child(surface(SurfaceVariant::Island).occlude().w(px(width_px)).child(panel)),
        )
        .with_priority(1)
    });
    div()
        .relative()
        .flex_none()
        .child(canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().size_full())
        .child(trigger)
        .children(popover.map(|popover| div().absolute().top_0().left_0().child(popover)))
}
