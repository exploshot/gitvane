use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Bounds, Deferred, Div, ElementId, FocusHandle, MouseButton,
    MouseDownEvent, Pixels, Point, Stateful, Window, anchored, canvas, deferred, div, point, px,
};

use crate::atoms::{HoverHandler, SurfaceVariant, opaque_surface};
use crate::element_ids::{HOVERCARD_BRIDGE_ID, KEY_DOWN, KEY_ESCAPE, KEY_UP};
use crate::molecules::IssueHover;
use crate::theme;

pub type DismissHandler = Rc<dyn Fn(&mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropdownAlign {
    Start,
    End,
    StartAbove,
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

pub fn open_on_arrows(
    trigger: Stateful<Div>,
    on_open: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    trigger.tab_index(0).on_key_down(move |event, _, cx| {
        if matches!(event.keystroke.key.as_str(), KEY_DOWN | KEY_UP) {
            on_open(cx);
            cx.stop_propagation();
        }
    })
}

pub fn keyed_hover(hover: &IssueHover, key: &str) -> HoverHandler {
    let hover = Rc::clone(hover);
    let key = key.to_owned();
    Box::new(move |hovered, window, cx| hover(&key, *hovered, window.mouse_position(), cx))
}

pub fn hovercard_host(
    panel: AnyElement,
    width_px: f32,
    pointer: Point<Pixels>,
    on_hover: HoverHandler,
    on_dismiss: Option<DismissHandler>,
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
                .when_some(on_dismiss, |bridge, dismiss| {
                    bridge.on_mouse_down_out(move |_, _, cx| dismiss(cx))
                })
                .child(
                    opaque_surface(SurfaceVariant::Island).occlude().w(px(width_px)).child(panel),
                ),
        ),
    )
    .with_priority(1)
}

pub fn dropdown_host(
    id: impl Into<ElementId>,
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    width_px: f32,
    align: DropdownAlign,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let id = id.into();
    let open = panel.is_some();
    let focus = focus_of(&id);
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
        floating(panel, anchor, gap_px, width_px, SurfaceVariant::Menu)
    });
    let dismiss = Rc::new(on_dismiss);
    let dismiss_on_escape = Rc::clone(&dismiss);
    let (opener_id, escape_id) = (id.clone(), id);
    let trigger = div()
        .when_some(focus, |wrapper, focus| wrapper.track_focus(&focus))
        .on_mouse_up(MouseButton::Left, move |_, window, cx| {
            focus_trigger(&opener_id, window, cx);
        })
        .child(trigger);
    div()
        .relative()
        .flex_none()
        .when(open, |host| {
            host.on_mouse_down_out(move |event, window, cx| {
                if !area.get().contains(&event.position) {
                    dismiss(event, window, cx);
                }
            })
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    dismiss_on_escape(&MouseDownEvent::default(), window, cx);
                    focus_trigger(&escape_id, window, cx);
                    cx.stop_propagation();
                }
            })
        })
        .child(trigger)
        .children(popover.map(|popover| edge.absolute().child(popover)))
}

thread_local! {
    static DROPDOWN_FOCUS: RefCell<HashMap<ElementId, FocusHandle>> = RefCell::new(HashMap::new());
}

fn focus_of(id: &ElementId) -> Option<FocusHandle> {
    DROPDOWN_FOCUS.with(|registry| registry.borrow().get(id).cloned())
}

fn focus_trigger(id: &ElementId, window: &mut Window, cx: &mut App) {
    let handle = DROPDOWN_FOCUS.with(|registry| {
        registry.borrow_mut().entry(id.clone()).or_insert_with(|| cx.focus_handle()).clone()
    });
    if !handle.contains_focused(window, cx) {
        window.focus(&handle, cx);
    }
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
            .child(opaque_surface(variant).occlude().w(px(width_px)).child(panel)),
    )
    .with_priority(1)
}
