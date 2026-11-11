use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{BadgeTone, ClickHandler, badge, pressable};
use crate::copy;
use crate::element_ids::{UNCOMMITTED_ROW_ID, UNCOMMITTED_ROW_SELECTOR};
use crate::theme;

pub fn uncommitted_row(count: usize, selected: bool, on_click: ClickHandler) -> Stateful<Div> {
    let base = div()
        .debug_selector(|| UNCOMMITTED_ROW_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .h(px(theme::COMMIT_ROW_HEIGHT_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .text_sm()
        .text_color(rgb(theme::palette().text_muted))
        .when(selected, |element| element.bg(rgb(theme::palette().surface_raised)))
        .child(SharedString::from(copy::UNCOMMITTED_CHANGES))
        .child(badge(SharedString::from(copy::uncommitted_count(count)), BadgeTone::Warning));
    pressable(base, UNCOMMITTED_ROW_ID, true, move |event, window, cx| on_click(event, window, cx))
}
