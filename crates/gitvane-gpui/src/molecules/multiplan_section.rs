use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{badge, meta_text};
use crate::model::PillView;

pub fn inline_row() -> Div {
    div().flex().items_center().gap_2()
}

pub fn labelled_pill(text: impl Into<SharedString>, pill: &PillView) -> Div {
    inline_row().child(meta_text(text)).child(badge(pill.label.clone(), pill.tone))
}
