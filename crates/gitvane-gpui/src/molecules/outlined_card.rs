use gpui::Div;
use gpui::prelude::*;
use gpui::rgb;
use gpui_base::v_flex;

use crate::theme::{self, ThemeStyle};

pub fn outlined_card() -> Div {
    v_flex().radius_md().border_1().border_color(rgb(theme::palette().border))
}
