use gpui::prelude::*;
use gpui::{Div, px, rgb};
use gpui_base::v_flex;

use crate::theme::{self, ThemeStyle};

pub fn sunken_list_box(height_px: f32) -> Div {
    v_flex()
        .h(px(height_px))
        .px_2()
        .radius_md()
        .border_1()
        .border_color(rgb(theme::palette().control_border))
        .bg(rgb(theme::palette().surface_sunken))
}
