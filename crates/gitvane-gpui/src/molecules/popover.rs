use std::cell::{Cell, RefCell};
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
    let on_hover = Rc::new(on_hover);
    deferred(
        anchored().anchor(Anchor::TopLeft).position(pointer).child(
            div()
                .id(HOVERCARD_BRIDGE_ID)
                .occlude()
                .pt(px(theme::HOVERCARD_OFFSET_Y_PX))
                .pl(px(theme::HOVERCARD_OFFSET_X_PX))
                .pr(px(theme::COMMIT_CARD_GAP_PX))
                .pb(px(theme::COMMIT_CARD_GAP_PX))
                .on_hover(move |hovered, window, cx| {
                    if *hovered {
                        let on_hover = Rc::clone(&on_hover);
                        window.defer(cx, move |window, cx| on_hover(&true, window, cx));
                    } else {
                        on_hover(hovered, window, cx);
                    }
                })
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
    let open = panel.is_some();
    let focus = Rc::new(RefCell::new(None));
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
    let slot = Rc::clone(&focus);
    let trigger = TriggerFocus { key: id.into(), slot, trigger: trigger.into_any_element() };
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
                    focus.borrow().iter().for_each(|handle| focus_handle(handle, window, cx));
                    cx.stop_propagation();
                }
            })
        })
        .child(trigger)
        .children(popover.map(|popover| edge.absolute().child(popover)))
}

#[derive(IntoElement)]
struct TriggerFocus {
    key: ElementId,
    slot: Rc<RefCell<Option<FocusHandle>>>,
    trigger: AnyElement,
}

impl RenderOnce for TriggerFocus {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle =
            window.use_keyed_state(self.key, cx, |_, cx| cx.focus_handle()).read(cx).clone();
        *self.slot.borrow_mut() = Some(handle.clone());
        div()
            .track_focus(&handle)
            .on_mouse_up(MouseButton::Left, move |_, window, cx| focus_handle(&handle, window, cx))
            .child(self.trigger)
    }
}

fn focus_handle(handle: &FocusHandle, window: &mut Window, cx: &mut App) {
    if !handle.contains_focused(window, cx) {
        window.focus(handle, cx);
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
