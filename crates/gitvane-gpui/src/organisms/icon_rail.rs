use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::rail_item;
use crate::element_ids::RAIL_DASHBOARD_ID;
use crate::theme;

const DASHBOARD_GLYPH: &str = "▦";
const RAIL_PADDING_PX: f32 = 8.0;

pub fn icon_rail() -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .w(px(theme::RAIL_WIDTH_PX))
        .p(px(RAIL_PADDING_PX))
        .h_full()
        .border_r_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE))
        .child(rail_item(RAIL_DASHBOARD_ID, DASHBOARD_GLYPH, true))
}
