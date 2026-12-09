use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::theme;

pub fn selected_wash<E: Styled>(element: E, selected: bool) -> E {
    if selected { element.bg(theme::palette().accent_bg.rgba()) } else { element }
}

pub fn selected_row<E: Styled + ParentElement>(element: E, selected: bool) -> E {
    let element = selected_wash(element, selected);
    if !selected {
        return element;
    }
    element
        .child(edge_bar(theme::GRAPH_ROW_ACCENT_BAR_PX).left_0().bg(rgb(theme::palette().accent)))
}

pub fn edge_bar(width_px: f32) -> Div {
    div().absolute().top_0().bottom_0().w(px(width_px))
}

pub fn hover_wash<E: StatefulInteractiveElement + Styled>(element: E) -> E {
    element.hover(|hover| hover.bg(rgb(theme::palette().wash_hover)))
}
