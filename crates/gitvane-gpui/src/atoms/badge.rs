use gpui::prelude::*;
use gpui::{Div, FontWeight, Rgba, SharedString, Stateful, div, px, rgb};

use crate::atoms::{IconName, IconSize, TooltipExt, icon_sized, status_dot};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
    Teal,
    Pink,
    Critical,
    Quiet,
}

struct PillColors {
    text: u32,
    border: Rgba,
    background: Rgba,
}

impl PillColors {
    fn tinted(color: u32, border_percent: u32, background_percent: u32) -> Self {
        Self {
            text: color,
            border: theme::tint(color, border_percent).rgba(),
            background: theme::tint(color, background_percent).rgba(),
        }
    }

    fn quiet() -> Self {
        let palette = theme::palette();
        Self {
            text: palette.text_faint,
            border: rgb(palette.border),
            background: theme::tint(palette.border, theme::QUIET_PILL_BACKGROUND_PERCENT).rgba(),
        }
    }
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
            Self::Teal => theme::palette().teal,
            Self::Pink => theme::palette().pink,
            Self::Critical => theme::palette().crit,
            Self::Quiet => theme::palette().text_faint,
        }
    }

    fn tinted_colors(self, border_percent: u32, background_percent: u32) -> PillColors {
        match self {
            Self::Quiet => PillColors::quiet(),
            _ => PillColors::tinted(self.color(), border_percent, background_percent),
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
            Self::Quiet => return PillColors::quiet(),
            Self::Teal | Self::Pink | Self::Critical => {
                return self.tinted_colors(
                    theme::DEPENDENCY_PILL_BORDER_PERCENT,
                    theme::DEPENDENCY_PILL_BACKGROUND_PERCENT,
                );
            }
        };
        PillColors { text: self.color(), border, background }
    }
}

fn frame(tone: BadgeTone) -> Div {
    frame_with(tone.colors())
}

fn frame_with(colors: PillColors) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::STATUS_PILL_HEIGHT_PX))
        .px(px(theme::CHIP_PADDING_X_PX))
        .rounded(px(theme::RADIUS_FULL_PX))
        .border_1()
        .border_color(colors.border)
        .bg(colors.background)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(colors.text))
        .whitespace_nowrap()
}

pub fn badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    frame(tone).child(label.into())
}

pub fn chord_badges(tokens: impl IntoIterator<Item = SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .font_family(theme::MONO_FONT_FAMILY)
        .children(tokens.into_iter().map(|token| badge(token, BadgeTone::Neutral)))
}

pub fn badge_scaled(label: impl Into<SharedString>, tone: BadgeTone, scale: f32) -> Div {
    badge(label, tone)
        .h(px(theme::STATUS_PILL_HEIGHT_PX * scale))
        .px(px(theme::CHIP_PADDING_X_PX * scale))
        .rounded(px(theme::RADIUS_FULL_PX * scale))
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX) * scale))
}

pub fn tinted_badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    outline_badge(label, tone, theme::DEPENDENCY_PILL_BACKGROUND_PERCENT)
}

pub fn outline_badge(
    label: impl Into<SharedString>,
    tone: BadgeTone,
    background_percent: u32,
) -> Div {
    frame_with(tone.tinted_colors(theme::DEPENDENCY_PILL_BORDER_PERCENT, background_percent))
        .h(px(theme::DEPENDENCY_PILL_HEIGHT_PX))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}

pub fn label_badge(name: impl Into<SharedString>, color: Option<u32>) -> Div {
    match color {
        Some(color) => frame_with(PillColors {
            text: theme::palette().text,
            ..PillColors::tinted(
                color,
                theme::DEPENDENCY_PILL_BORDER_PERCENT,
                theme::DEPENDENCY_PILL_BACKGROUND_PERCENT,
            )
        })
        .child(name.into()),
        None => badge(name, BadgeTone::Info),
    }
}

pub fn soft_badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    let color = tone.color();
    let background = theme::tint(color, theme::SOFT_BADGE_BACKGROUND_PERCENT).rgba();
    frame_with(PillColors { text: color, border: background, background })
        .border_0()
        .h(px(theme::sized(theme::SOFT_BADGE_HEIGHT_PX)))
        .text_size(px(theme::sized(theme::TEXT_META_PX)))
        .child(label.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipSize {
    Regular,
    Compact,
}

pub fn outline_chip(label: impl Into<SharedString>, tone: BadgeTone, size: ChipSize) -> Div {
    frame_with(tone.tinted_colors(
        theme::DEPENDENCY_CHIP_BORDER_PERCENT,
        theme::DEPENDENCY_CHIP_BACKGROUND_PERCENT,
    ))
    .when(size == ChipSize::Compact, |chip| {
        chip.h(px(theme::DEPENDENCY_PILL_HEIGHT_PX))
            .px(px(theme::SPACE_6_PX))
            .font_weight(FontWeight::NORMAL)
    })
    .rounded(px(theme::RADIUS_SM_PX))
    .text_size(px(theme::sized(theme::TEXT_META_PX)))
    .font_family(theme::MONO_FONT_FAMILY)
    .child(div().min_w_0().truncate().child(label.into()))
}

pub fn icon_badge(name: IconName, label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    frame(tone)
        .gap_1()
        .child(icon_sized(name, IconSize::Chip, tone.color()))
        .child(div().min_w_0().truncate().child(label.into()))
}

pub fn health_dot(
    tone: BadgeTone,
    label: impl Into<SharedString>,
    selector: String,
) -> Stateful<Div> {
    status_dot(tone.color())
        .flex_none()
        .id(selector.clone())
        .debug_selector(move || selector.clone())
        .hint(label)
}
