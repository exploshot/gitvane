use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{SurfaceVariant, badge, count_badge, meta_text, section_title, surface};
use crate::model::PillView;

pub fn inline_row() -> Div {
    div().flex().items_center().gap_2()
}

pub fn labelled_pill(text: impl Into<SharedString>, pill: &PillView) -> Div {
    inline_row().child(meta_text(text)).child(badge(pill.label.clone(), pill.tone))
}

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
