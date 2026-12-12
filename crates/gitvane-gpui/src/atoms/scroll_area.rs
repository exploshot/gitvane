use crate::element_ids::{SCROLLBAR_OVERLAY_SELECTOR, SCROLLBAR_SUFFIX};
use gpui::prelude::*;
use gpui::{Div, ElementId, ScrollHandle, Stateful, div};
use gpui_base::{Scrollbar, v_flex};
use gpui_component::scroll::{Scrollable, ScrollableElement};

pub fn scroll_column(id: impl Into<ElementId>) -> Scrollable<Div> {
    v_flex().flex_1().min_h_0().overflow_y_scrollbar().id(id)
}

pub fn scrollbar_frame(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    scroller: Stateful<Div>,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(scroller.flex_1().min_h_0())
        .child(
            div()
                .debug_selector(|| SCROLLBAR_OVERLAY_SELECTOR.to_owned())
                .absolute()
                .inset_0()
                .child(
                    Scrollbar::vertical(handle).id((id, SCROLLBAR_SUFFIX)).viewport_from_layout(),
                ),
        )
}
