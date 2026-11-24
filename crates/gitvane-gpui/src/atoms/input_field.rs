use gpui::prelude::*;
use gpui::{Entity, IntoElement};
use gpui_component::input::{Input, InputState};

use crate::atoms::{IconName, icon};
use crate::theme;

pub fn input_field(state: &Entity<InputState>) -> impl IntoElement {
    Input::new(state)
        .prefix(icon(IconName::Search, theme::palette().text_muted))
        .cleanable(true)
        .w_full()
        .text_sm()
}
