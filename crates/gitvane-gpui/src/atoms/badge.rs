use gpui::prelude::*;
use gpui::{Div, FontWeight, Rgba, SharedString, Stateful, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon_sized, status_dot, text_tooltip};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
}

struct PillColors {
    text: u32,
    border: Rgba,
    background: Rgba,
}

impl BadgeTone {
    pub fn color(self) -> u32 {
        match self {
            Self::Neutral => theme::palette().text_secondary,
            Self::Accent => theme::palette().accent,
            Self::Success => theme::palette().success,
            Self::Warning => theme::palette().warning,
            Self::Danger => theme::palette().danger,
            Self::Info => theme::palette().blue,
        }
    }

    fn colors(self) -> PillColors {
        let palette = theme::palette();
        let (border, background) = match self {
            Self::Neutral => (rgb(palette.border), rgb(palette.surface_raised)),
            Self::Accent => (rgb(palette.accent), palette.accent_bg.rgba()),
            Self::Success => (rgb(palette.success), palette.passed_bg.rgba()),
            Self::Warning => (rgb(palette.border), rgb(palette.surface_raised)),
            Self::Danger => (rgb(palette.danger), palette.failed_bg.rgba()),
            Self::Info => (palette.ref_blue_edge.rgba(), palette.ref_blue.rgba()),
        };
        PillColors { text: self.color(), border, background }
    }
}

fn frame(tone: BadgeTone) -> Div {
    let colors = tone.colors();
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::STATUS_PILL_HEIGHT_PX))
        .px(px(theme::STATUS_PILL_PADDING_X_PX))
        .rounded(px(theme::STATUS_PILL_RADIUS_PX))
        .border_1()
        .border_color(colors.border)
        .bg(colors.background)
        .text_size(px(theme::STATUS_PILL_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(colors.text))
        .whitespace_nowrap()
}

pub fn badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    frame(tone).child(label.into())
}

pub fn icon_badge(name: IconName, label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    frame(tone)
        .gap_1()
        .child(icon_sized(name, IconSize::Chip, tone.color()))
        .child(div().min_w_0().truncate().child(label.into()))
}

pub fn health_dot(tone: BadgeTone, label: &'static str, selector: String) -> Stateful<Div> {
    status_dot(tone.color())
        .flex_none()
        .id(selector.clone())
        .debug_selector(move || selector.clone())
        .tooltip(text_tooltip(label))
}
