use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Bounds, Deferred, Div, MouseDownEvent, Pixels, Point, Stateful,
    Window, anchored, canvas, deferred, div, point, px,
};

use crate::atoms::{HoverHandler, SurfaceVariant, opaque_surface};
use crate::element_ids::{HOVERCARD_BRIDGE_ID, KEY_DOWN, KEY_ESCAPE, KEY_UP};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropdownAlign {
    Start,
    End,
    StartAbove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    Snap,
    Switch,
}

#[derive(Debug, Clone, Copy)]
struct Placement {
    anchor: Anchor,
    position: Option<Point<Pixels>>,
    offset_y_px: f32,
    inset_px: f32,
    fit: Fit,
}

impl Placement {
    fn snap(anchor: Anchor, offset_y_px: f32) -> Self {
        Self { anchor, position: None, offset_y_px, inset_px: 0.0, fit: Fit::Snap }
    }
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
            Placement::snap(Anchor::BottomLeft, -theme::MESSAGE_POPOVER_GAP_PX),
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

pub fn open_on_arrows(
    trigger: Stateful<Div>,
    open: bool,
    on_change: impl Fn(bool, &mut App) + 'static,
) -> Stateful<Div> {
    trigger.tab_index(0).on_key_down(move |event, _, cx| {
        let key = event.keystroke.key.as_str();
        let next = match (open, key) {
            (false, KEY_DOWN | KEY_UP) => true,
            (true, KEY_ESCAPE) => false,
            _ => return,
        };
        on_change(next, cx);
        cx.stop_propagation();
    })
}

pub fn hovercard_host(
    panel: AnyElement,
    width_px: f32,
    pointer: Point<Pixels>,
    on_hover: HoverHandler,
) -> Deferred {
    deferred(
        anchored().anchor(Anchor::TopLeft).position(pointer).child(
            div()
                .id(HOVERCARD_BRIDGE_ID)
                .occlude()
                .pt(px(theme::HOVERCARD_OFFSET_Y_PX))
                .pl(px(theme::HOVERCARD_OFFSET_X_PX))
                .pr(px(theme::COMMIT_CARD_GAP_PX))
                .pb(px(theme::COMMIT_CARD_GAP_PX))
                .on_hover(move |hovered, window, cx| on_hover(hovered, window, cx))
                .child(
                    opaque_surface(SurfaceVariant::Island).occlude().w(px(width_px)).child(panel),
                ),
        ),
    )
    .with_priority(1)
}

pub fn dropdown_host(
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    width_px: f32,
    align: DropdownAlign,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let open = panel.is_some();
    let (anchor, edge, gap_px) = match align {
        DropdownAlign::Start => (Anchor::TopLeft, div().left_0().bottom_0(), theme::MENU_GAP_PX),
        DropdownAlign::End => (Anchor::TopRight, div().right_0().bottom_0(), theme::MENU_GAP_PX),
        DropdownAlign::StartAbove => {
            (Anchor::BottomLeft, div().left_0().top_0(), -theme::MENU_GAP_PX)
        }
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
        floating(panel, Placement::snap(anchor, gap_px), width_px, SurfaceVariant::Menu)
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
        .children(popover.map(|popover| edge.absolute().child(popover)))
}

fn floating(
    panel: AnyElement,
    placement: Placement,
    width_px: f32,
    variant: SurfaceVariant,
) -> Deferred {
    let placed =
        anchored().anchor(placement.anchor).offset(point(px(0.), px(placement.offset_y_px)));
    let placed = match placement.position {
        Some(position) => placed.position(position),
        None => placed,
    };
    let placed = match placement.fit {
        Fit::Snap => placed.snap_to_window(),
        Fit::Switch => placed,
    };
    deferred(
        placed.child(
            div()
                .p(px(placement.inset_px))
                .child(opaque_surface(variant).occlude().w(px(width_px)).child(panel)),
        ),
    )
    .with_priority(1)
}
