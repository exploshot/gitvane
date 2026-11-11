use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Accent,
    Warning,
    Danger,
}

impl BadgeTone {
    pub fn color(self) -> u32 {
        match self {
            Self::Neutral => theme::palette().text_muted,
            Self::Accent => theme::palette().accent,
            Self::Warning => theme::palette().warning,
            Self::Danger => theme::palette().danger,
        }
    }
}

pub fn badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    let color = rgb(tone.color());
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
