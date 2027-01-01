use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Deferred, Div, ElementId, Entity, FocusHandle,
    MouseButton, MouseDownEvent, Pixels, Point, Stateful, Window, anchored, canvas, deferred, div,
    point, px, rgb,
};

use crate::atoms::{HoverHandler, SurfaceVariant, opaque_surface, tab_reachable};
use crate::element_ids::{HOVERCARD_BRIDGE_ID, KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_SPACE, KEY_UP};
use crate::model::HighlightStep;
use crate::molecules::IssueHover;
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const INPUT_KEY_CONTEXT: &str = "Input";
const PANEL_KEY_CONTEXT: &str = "DropdownPanel";
const PANEL_STOPS_SUFFIX: &str = "panel-stops";

pub type DismissHandler = Rc<dyn Fn(&mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropdownAlign {
    Start,
    End,
    StartAbove,
    EndAbove,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PanelWidth {
    Fixed(f32),
    AtLeast(f32),
    Between(f32, f32),
    Trigger,
}

impl From<f32> for PanelWidth {
    fn from(width_px: f32) -> Self {
        Self::Fixed(width_px)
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
            Anchor::BottomLeft,
            -theme::MESSAGE_POPOVER_GAP_PX,
            width_px.into(),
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
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    tab_reachable(trigger).on_key_down(move |event, window, cx| {
        if !open && matches!(event.keystroke.key.as_str(), KEY_DOWN | KEY_UP) {
            on_open(&ClickEvent::default(), window, cx);
            cx.stop_propagation();
        }
    })
}

pub fn keyed_hover(hover: &IssueHover, key: &str) -> HoverHandler {
    let hover = Rc::clone(hover);
    let key = key.to_owned();
    Box::new(move |hovered, window, cx| hover(&key, *hovered, window.mouse_position(), cx))
}

fn sized_surface(surface: Div, width: PanelWidth) -> Div {
    match width {
        PanelWidth::Fixed(width_px) => surface.w(px(width_px)),
        PanelWidth::AtLeast(width_px) => surface.min_w(px(width_px)),
        PanelWidth::Between(min_px, max_px) => surface.min_w(px(min_px)).max_w(px(max_px)),
        PanelWidth::Trigger => surface.min_w(px(theme::MENU_WIDTH_PX)),
    }
}

pub fn hovercard_host(
    panel: AnyElement,
    width_px: f32,
    pointer: Point<Pixels>,
    on_hover: HoverHandler,
    on_dismiss: Option<DismissHandler>,
) -> Deferred {
    toned_hovercard_host(panel, width_px.into(), pointer, on_hover, on_dismiss, None)
}

pub fn toned_hovercard_host(
    panel: AnyElement,
    width: PanelWidth,
    pointer: Point<Pixels>,
    on_hover: HoverHandler,
    on_dismiss: Option<DismissHandler>,
    border: Option<u32>,
) -> Deferred {
    let on_hover = Rc::new(on_hover);
    deferred(
        anchored().anchor(Anchor::TopLeft).position(pointer).child(
            div()
                .id(HOVERCARD_BRIDGE_ID)
                .occlude()
                .pt(px(theme::HOVERCARD_OFFSET_Y_PX))
                .pl(px(theme::HOVERCARD_OFFSET_X_PX))
                .pr(px(theme::SPACE_8_PX))
                .pb(px(theme::SPACE_8_PX))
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
                    sized_surface(opaque_surface(SurfaceVariant::Island), width)
                        .when_some(border, |surface, color| surface.border_color(rgb(color)))
                        .occlude()
                        .child(panel),
                ),
        ),
    )
    .with_priority(1)
}

pub fn dropdown_host(
    id: impl Into<ElementId>,
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    width: impl Into<PanelWidth>,
    align: DropdownAlign,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let open = panel.is_some();
    let width = width.into();
    let key: ElementId = id.into();
    let focus = Rc::new(RefCell::new(None::<Entity<TriggerState>>));
    let (anchor, edge, gap_px) = match align {
        DropdownAlign::Start => (Anchor::TopLeft, div().left_0().bottom_0(), theme::SPACE_4_PX),
        DropdownAlign::End => (Anchor::TopRight, div().right_0().bottom_0(), theme::SPACE_4_PX),
        DropdownAlign::StartAbove => {
            (Anchor::BottomLeft, div().left_0().top_0(), -theme::SPACE_4_PX)
        }
        DropdownAlign::EndAbove => {
            (Anchor::BottomRight, div().right_0().top_0(), -theme::SPACE_4_PX)
        }
    };
    let sized = Rc::clone(&focus);
    let area = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let tracked = Rc::clone(&area);
    let stops = Rc::new(RefCell::new(None::<Stops>));
    let panel_stops = Rc::clone(&stops);
    let panel_key = key.clone();
    let popover = panel.map(|panel| {
        let panel = div()
            .relative()
            .child(
                canvas(move |bounds, _, _| tracked.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(PanelStops { key: panel_key, slot: panel_stops, panel })
            .into_any_element();
        AnchoredPanel { panel, anchor, gap_px, width, trigger: Rc::clone(&sized) }
    });
    let dismiss = Rc::new(on_dismiss);
    let dismiss_on_escape = Rc::clone(&dismiss);
    let slot = Rc::clone(&focus);
    let picker = Rc::clone(&focus);
    let trigger =
        TriggerFocus { key: key.clone(), open, slot, trigger: trigger.into_any_element() };
    div()
        .relative()
        .flex_none()
        .when(open, |host| {
            host.on_mouse_down_out(move |event, window, cx| {
                if !area.get().contains(&event.position) {
                    dismiss(event, window, cx);
                }
            })
            .capture_key_down(move |event, window, cx| {
                let pressed = event.keystroke.key.as_str();
                if (pressed == KEY_ENTER || pressed == KEY_SPACE && !typing(window))
                    && context_is_active(window, PANEL_KEY_CONTEXT)
                {
                    let picking = window.focused(cx);
                    picker.borrow().iter().for_each(|state| {
                        state.update(cx, |state, _| state.picking = picking.clone())
                    });
                }
            })
            .on_key_down(move |event, window, cx| {
                let pressed = event.keystroke.key.as_str();
                if pressed == KEY_ESCAPE {
                    dismiss_on_escape(&MouseDownEvent::default(), window, cx);
                    focus.borrow().iter().for_each(|state| return_focus(state, window, cx));
                    cx.stop_propagation();
                } else if (pressed == KEY_ENTER || pressed == KEY_SPACE && !typing(window))
                    && context_is_active(window, PANEL_KEY_CONTEXT)
                {
                    if !typing(window) {
                        cx.stop_propagation();
                    }
                } else if !typing(window)
                    && let Some(step) = HighlightStep::from_key(pressed)
                {
                    focus
                        .borrow()
                        .iter()
                        .zip(stops.borrow().iter())
                        .for_each(|(state, stops)| move_in_panel(step, stops, state, window, cx));
                    cx.stop_propagation();
                }
            })
        })
        .child(trigger)
        .children(popover.map(|popover| edge.absolute().child(popover)))
}

struct TriggerState {
    handle: FocusHandle,
    opener: FocusHandle,
    picking: Option<FocusHandle>,
    width: Option<Pixels>,
}

#[derive(IntoElement)]
struct AnchoredPanel {
    panel: AnyElement,
    anchor: Anchor,
    gap_px: f32,
    width: PanelWidth,
    trigger: Rc<RefCell<Option<Entity<TriggerState>>>>,
}

impl RenderOnce for AnchoredPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let measured = self.trigger.borrow().as_ref().and_then(|state| state.read(cx).width);
        let width = match (self.width, measured) {
            (PanelWidth::Trigger, Some(width)) => PanelWidth::Fixed(f32::from(width)),
            (width, _) => width,
        };
        floating(self.panel, self.anchor, self.gap_px, width, SurfaceVariant::Menu)
    }
}

#[derive(IntoElement)]
struct TriggerFocus {
    key: ElementId,
    open: bool,
    slot: Rc<RefCell<Option<Entity<TriggerState>>>>,
    trigger: AnyElement,
}

impl RenderOnce for TriggerFocus {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.key, cx, |_, cx| {
            let handle = cx.focus_handle();
            TriggerState { opener: handle.clone(), handle, picking: None, width: None }
        });
        if !self.open {
            let picked = state.update(cx, |state, _| state.picking.take());
            if picked.is_some() && picked == window.focused(cx) {
                return_focus(&state, window, cx);
            }
            remember_opener(&state, window, cx);
        }
        let handle = state.read(cx).handle.clone();
        let pressed = state.clone();
        let measured = state.clone();
        *self.slot.borrow_mut() = Some(state);
        div()
            .on_children_prepainted(move |children, _, cx| {
                measured.update(cx, |state, _| {
                    state.width = children.first().map(|trigger| trigger.size.width)
                })
            })
            .track_focus(&handle)
            .on_mouse_up(MouseButton::Left, move |_, window, cx| {
                if !handle.contains_focused(window, cx) {
                    window.focus(&handle, cx);
                }
                remember_opener(&pressed, window, cx);
            })
            .child(self.trigger)
    }
}

fn remember_opener(state: &Entity<TriggerState>, window: &Window, cx: &mut App) {
    let handle = state.read(cx).handle.clone();
    let focused = window.focused(cx).filter(|_| handle.contains_focused(window, cx));
    focused.into_iter().for_each(|focused| state.update(cx, |state, _| state.opener = focused));
}

type Stops = (FocusHandle, FocusHandle);

#[derive(IntoElement)]
struct PanelStops {
    key: ElementId,
    slot: Rc<RefCell<Option<Stops>>>,
    panel: AnyElement,
}

impl RenderOnce for PanelStops {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let stops = window.use_keyed_state((self.key, PANEL_STOPS_SUFFIX), cx, |_, cx| {
            (cx.focus_handle(), cx.focus_handle())
        });
        let (start, end) = stops.read(cx).clone();
        *self.slot.borrow_mut() = Some((start.clone(), end.clone()));
        div()
            .child(div().track_focus(&start))
            .child(div().key_context(PANEL_KEY_CONTEXT).child(self.panel))
            .child(div().track_focus(&end))
    }
}

fn context_is_active(window: &Window, name: &str) -> bool {
    window.context_stack().iter().any(|context| context.contains(name))
}

fn typing(window: &Window) -> bool {
    context_is_active(window, INPUT_KEY_CONTEXT) || context_is_active(window, TEXT_FIELD_CONTEXT)
}

fn move_in_panel(
    step: HighlightStep,
    (start, end): &Stops,
    state: &Entity<TriggerState>,
    window: &mut Window,
    cx: &mut App,
) {
    let before = window.focused(cx);
    let inside = context_is_active(window, PANEL_KEY_CONTEXT);
    match step {
        HighlightStep::Next if inside => window.focus_next(cx),
        HighlightStep::Previous if inside => window.focus_prev(cx),
        _ => {}
    }
    let stepped = inside && matches!(step, HighlightStep::Next | HighlightStep::Previous);
    if stepped && context_is_active(window, PANEL_KEY_CONTEXT) {
        return;
    }
    if matches!(step, HighlightStep::Next | HighlightStep::First) {
        window.focus(start, cx);
        window.focus_next(cx);
    } else {
        window.focus(end, cx);
        window.focus_prev(cx);
    }
    let landed = context_is_active(window, PANEL_KEY_CONTEXT);
    before.into_iter().for_each(|before| {
        if !landed {
            window.focus(&before, cx);
        } else if !inside {
            state.update(cx, |state, _| state.opener = before);
        }
    });
}

fn return_focus(state: &Entity<TriggerState>, window: &mut Window, cx: &mut App) {
    let (handle, opener) = {
        let state = state.read(cx);
        (state.handle.clone(), state.opener.clone())
    };
    if !handle.contains_focused(window, cx) {
        window.focus(&opener, cx);
    }
}

fn floating(
    panel: AnyElement,
    anchor: Anchor,
    offset_y_px: f32,
    width: PanelWidth,
    variant: SurfaceVariant,
) -> Deferred {
    let surface = sized_surface(opaque_surface(variant).occlude(), width);
    deferred(
        anchored()
            .anchor(anchor)
            .offset(point(px(0.), px(offset_y_px)))
            .snap_to_window()
            .child(surface.child(panel)),
    )
    .with_priority(1)
}
