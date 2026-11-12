use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Bounds, Deferred, Div, MouseDownEvent, Pixels, Window, anchored,
    canvas, deferred, div, point, px,
};

use crate::atoms::{SurfaceVariant, surface};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropdownAlign {
    Start,
    End,
}

pub fn popover_host(
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    width_px: f32,
) -> Div {
    let popover = panel.map(|panel| {
        floating(
            panel,
            Anchor::BottomLeft,
            -theme::MESSAGE_POPOVER_GAP_PX,
            width_px,
            SurfaceVariant::Island,
        )
    });
    div()
        .relative()
        .flex_none()
        .child(canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().size_full())
        .child(trigger)
        .children(popover.map(|popover| div().absolute().top_0().left_0().child(popover)))
}

pub fn hovercard_host(panel: AnyElement, width_px: f32) -> Div {
    div().absolute().top_0().left_0().child(
        deferred(
            anchored()
                .anchor(Anchor::TopLeft)
                .offset(point(px(0.), px(theme::COMMIT_ROW_HEIGHT_PX + theme::COMMIT_CARD_GAP_PX)))
                .child(surface(SurfaceVariant::Island).occlude().w(px(width_px)).child(panel)),
        )
        .with_priority(1),
    )
}

pub fn dropdown_host(
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    width_px: f32,
    align: DropdownAlign,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let open = panel.is_some();
    let (anchor, edge) = match align {
        DropdownAlign::Start => (Anchor::TopLeft, div().left_0()),
        DropdownAlign::End => (Anchor::TopRight, div().right_0()),
    };
    let area = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let tracked = Rc::clone(&area);
    let popover = panel.map(|panel| {
        let panel = div()
            .relative()
            .child(
                canvas(move |bounds, _, _| tracked.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(panel)
            .into_any_element();
        floating(panel, anchor, theme::MENU_GAP_PX, width_px, SurfaceVariant::Menu)
    });
    div()
        .relative()
        .flex_none()
        .when(open, |host| {
            host.on_mouse_down_out(move |event, window, cx| {
                if !area.get().contains(&event.position) {
                    on_dismiss(event, window, cx);
                }
            })
        })
        .child(trigger)
        .children(popover.map(|popover| edge.absolute().bottom_0().child(popover)))
}

fn floating(
    panel: AnyElement,
    anchor: Anchor,
    offset_y_px: f32,
    width_px: f32,
    variant: SurfaceVariant,
) -> Deferred {
    deferred(
        anchored()
            .anchor(anchor)
            .offset(point(px(0.), px(offset_y_px)))
            .snap_to_window()
            .child(surface(variant).occlude().w(px(width_px)).child(panel)),
    )
    .with_priority(1)
}
