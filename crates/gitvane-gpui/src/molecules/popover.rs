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
    host(trigger, panel, bounds, width_px, Anchor::BottomLeft, -theme::MESSAGE_POPOVER_GAP_PX)
}

pub fn dropdown_host(trigger: impl IntoElement, panel: Option<AnyElement>, width_px: f32) -> Div {
    let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    host(
        trigger,
        panel,
        bounds,
        width_px,
        Anchor::TopRight,
        theme::MESSAGE_POPOVER_GAP_PX + theme::CENTRE_TAB_HEIGHT_PX,
    )
}

fn host(
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    width_px: f32,
    anchor: Anchor,
    offset_y_px: f32,
) -> Div {
    let popover = panel.map(|panel| {
        deferred(
            anchored()
                .anchor(anchor)
                .offset(point(px(0.), px(offset_y_px)))
                .snap_to_window()
                .child(surface(SurfaceVariant::Island).occlude().w(px(width_px)).child(panel)),
        )
        .with_priority(1)
    });
    let corner = if matches!(anchor, Anchor::TopRight) { div().right_0() } else { div().left_0() };
    div()
        .relative()
        .flex_none()
        .child(canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().size_full())
        .child(trigger)
        .children(popover.map(|popover| corner.absolute().top_0().child(popover)))
}
