use crate::element_ids::{SCROLLBAR_OVERLAY_SELECTOR, SCROLLBAR_SUFFIX};
use gpui::prelude::*;
use gpui::{Div, ElementId, ScrollHandle, Stateful, div};
use gpui_base::{Scrollbar, ScrollbarHandle, ScrollbarMode, v_flex};
use gpui_component::scroll::{Scrollable, ScrollableElement};

pub trait ScrollRegion: ScrollableElement + Sized {
    fn scroll_y(self, id: impl Into<ElementId>) -> Scrollable<Self> {
        self.overflow_y_scrollbar().id(id)
    }

    fn scroll_x(self, id: impl Into<ElementId>) -> Scrollable<Self> {
        self.overflow_x_scrollbar().id(id)
    }

    fn scroll_xy(self, id: impl Into<ElementId>) -> Scrollable<Self> {
        self.overflow_scrollbar().id(id)
    }

    fn scroll_y_fit(self, id: impl Into<ElementId>) -> Scrollable<Self> {
        self.h_auto().scroll_y(id)
    }
}

impl<T: ScrollableElement> ScrollRegion for T {}

pub fn scroll_column(id: impl Into<ElementId>) -> Scrollable<Div> {
    v_flex().flex_1().min_h_0().scroll_y(id)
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
    with_scrollbar(id, scroller.overflow_y_scroll().track_scroll(handle).flex_1().min_h_0(), bar)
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
