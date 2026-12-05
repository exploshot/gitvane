use gpui::Div;
use gpui::prelude::*;
use gpui::rgb;
use gpui_base::v_flex;

use crate::theme;

pub fn outlined_card() -> Div {
    v_flex().rounded_md().border_1().border_color(rgb(theme::palette().border))
}
