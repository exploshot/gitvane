use crate::element_ids::{SCROLLBAR_OVERLAY_SELECTOR, SCROLLBAR_SUFFIX};
use crate::theme;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Div, ElementId, Pixels, ScrollHandle, Stateful, Window, canvas, div,
    point, px,
};
use gpui_base::{Scrollbar, ScrollbarHandle, ScrollbarMode, v_flex};
use gpui_component::scroll::{Scrollable, ScrollableElement};

pub trait ScrollRegion: ScrollableElement + Sized {
    fn scroll_y(self, id: impl Into<ElementId>) -> Scrollable<Self> {
        self.overflow_y_scrollbar().id(id)
    }

    fn scroll_x(self, id: impl Into<ElementId>) -> Scrollable<Self> {
        self.overflow_x_scrollbar().id(id)
    }

    fn scroll_y_fit(self, id: impl Into<ElementId>) -> Scrollable<Self> {
        self.h_auto().scroll_y(id)
    }
}

impl<T: ScrollableElement> ScrollRegion for T {}

pub fn scroll_column(id: impl Into<ElementId>) -> Scrollable<Div> {
    v_flex().flex_1().min_h_0().scroll_y(id)
}

#[derive(IntoElement)]
pub struct RevealOnFocus {
    id: &'static str,
    handle: ScrollHandle,
    child: AnyElement,
}

pub fn reveal_on_focus(
    id: &'static str,
    handle: &ScrollHandle,
    child: impl IntoElement,
) -> RevealOnFocus {
    RevealOnFocus { id, handle: handle.clone(), child: child.into_any_element() }
}

impl RenderOnce for RevealOnFocus {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, cx| (cx.focus_handle(), false));
        let focus = state.read(cx).0.clone();
        let (tracked, handle, id) = (focus.clone(), self.handle, self.id);
        let watch = canvas(
            move |bounds, window, cx| {
                let focused = tracked.contains_focused(window, cx);
                let had = state.update(cx, |state, _| std::mem::replace(&mut state.1, focused));
                if focused && !had {
                    reveal(&handle, bounds, window);
                }
            },
            |_, _, _, _| {},
        );
        div()
            .relative()
            .flex_none()
            .track_focus(&focus)
            .debug_selector(move || id.to_owned())
            .child(self.child)
            .child(watch.absolute().size_full())
    }
}

fn reveal(handle: &ScrollHandle, field: Bounds<Pixels>, window: &mut Window) {
    let view = handle.bounds();
    let above = view.top() - field.top();
    let below = field.bottom() - view.bottom();
    let shift = if above > px(0.) {
        above
    } else if below > px(0.) {
        -below.min(-above)
    } else {
        return;
    };
    let offset = handle.offset();
    handle.set_offset(point(offset.x, offset.y + shift));
    window.request_animation_frame();
}

pub fn scrollbar_frame(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    scroller: Stateful<Div>,
) -> Stateful<Div> {
    framed(id.into(), handle, scroller.overflow_y_scroll().track_scroll(handle).flex_1().min_h_0())
}

pub(super) fn framed<H: ScrollbarHandle + Clone>(
    id: ElementId,
    handle: &H,
    body: impl IntoElement,
) -> Stateful<Div> {
    let bar = Scrollbar::vertical(handle).id((id.clone(), SCROLLBAR_SUFFIX));
    with_scrollbar(id, body, bar)
}

fn with_scrollbar(id: ElementId, body: impl IntoElement, bar: Scrollbar) -> Stateful<Div> {
    div().id(id).relative().flex().flex_col().flex_1().min_h_0().child(body).child(
        div()
            .debug_selector(|| SCROLLBAR_OVERLAY_SELECTOR.to_owned())
            .absolute()
            .inset_0()
            .child(bar.viewport_from_layout()),
    )
}

pub fn steady_scrollbar_frame(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    scroller: Stateful<Div>,
) -> Stateful<Div> {
    let id = id.into();
    let bar =
        Scrollbar::vertical(handle).id((id.clone(), SCROLLBAR_SUFFIX)).mode(ScrollbarMode::Always);
    let body = scroller
        .overflow_y_scroll()
        .track_scroll(handle)
        .flex_1()
        .min_h_0()
        .pr(px(theme::SPACE_16_PX));
    with_scrollbar(id, body, bar)
}

pub fn scrollbar_frame_x(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    scroller: Stateful<Div>,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .child(scroller.overflow_x_scroll().track_scroll(handle).flex_1().min_w_0())
        .child(
            div().absolute().inset_0().child(
                Scrollbar::horizontal(handle).id((id, SCROLLBAR_SUFFIX)).viewport_from_layout(),
            ),
        )
}
