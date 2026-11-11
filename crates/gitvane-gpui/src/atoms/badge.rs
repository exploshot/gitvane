use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{IconName, IconSize, icon_sized};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Accent,
    Success,
    Info,
    Warning,
    Danger,
}

impl BadgeTone {
    pub fn color(self) -> u32 {
        match self {
            Self::Neutral => theme::palette().text_muted,
            Self::Accent => theme::palette().accent,
            Self::Success => theme::palette().success,
            Self::Info => theme::palette().blue,
            Self::Warning => theme::palette().warning,
            Self::Danger => theme::palette().danger,
        }
    }
}

fn frame(tone: BadgeTone) -> Div {
    let color = rgb(tone.color());
    div().px_2().py_0p5().rounded_md().border_1().border_color(color).text_xs().text_color(color)
}

pub fn badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    frame(tone).child(label.into())
}

pub fn icon_badge(name: IconName, label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    frame(tone)
        .flex()
        .items_center()
        .gap_1()
        .child(icon_sized(name, IconSize::Chip, tone.color()))
        .child(div().min_w_0().truncate().child(label.into()))
}
