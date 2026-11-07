use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Warning,
    Danger,
    Success,
}

fn tone_color(tone: BadgeTone) -> u32 {
    match tone {
        BadgeTone::Neutral => theme::TEXT_MUTED,
        BadgeTone::Warning => theme::WARNING,
        BadgeTone::Danger => theme::DANGER,
        BadgeTone::Success => theme::SUCCESS,
    }
}

pub fn badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    let color = rgb(tone_color(tone));
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(color)
        .text_xs()
        .text_color(color)
        .child(label.into())
}
