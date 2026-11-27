use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{SurfaceVariant, count_badge, section_title, surface};

pub fn multiplan_section(title: &'static str, count: impl Into<SharedString>) -> Div {
    surface(SurfaceVariant::Standard).p_3().gap_2().child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(section_title(title))
            .child(count_badge(count)),
    )
}
