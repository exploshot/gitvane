use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use crate::atoms::muted_text;

pub fn option_row(label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div().flex().flex_wrap().items_center().gap_3().child(muted_text(label)).child(control)
}

pub fn muted_row(line: impl Into<SharedString>) -> Div {
    div().child(muted_text(line))
}

pub fn recovery_row(label: impl Into<SharedString>, controls: Vec<AnyElement>) -> Div {
    div().flex().items_center().gap_3().child(muted_text(label)).children(controls)
}
