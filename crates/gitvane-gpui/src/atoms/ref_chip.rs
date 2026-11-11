use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb, rgba};

use crate::atoms::{IconName, IconSize, icon_sized};
use crate::model::{RefRowKind, RefTone};
use crate::theme;

pub fn ref_glyph(kind: RefRowKind) -> IconName {
    match kind {
        RefRowKind::LocalBranch => IconName::GitBranch,
        RefRowKind::RemoteBranch => IconName::Server,
        RefRowKind::Tag => IconName::Tag,
        RefRowKind::Stash => IconName::Archive,
        RefRowKind::Worktree => IconName::FolderTree,
        RefRowKind::Submodule | RefRowKind::Subtree => IconName::Folder,
        RefRowKind::HostNote => IconName::File,
    }
}

pub fn tone_glyph(tone: RefTone) -> IconName {
    match tone {
        RefTone::Remote => IconName::Server,
        RefTone::Tag => IconName::Tag,
        RefTone::Head | RefTone::Tracked | RefTone::Untracked => IconName::GitBranch,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipColors {
    pub text: u32,
    pub fill: u32,
    pub edge: u32,
}

pub fn tone_colors(tone: RefTone) -> ChipColors {
    let palette = theme::palette();
    match tone {
        RefTone::Head => {
            ChipColors { text: palette.teal, fill: palette.ref_teal, edge: palette.ref_teal_edge }
        }
        RefTone::Tracked => {
            ChipColors { text: palette.blue, fill: palette.ref_blue, edge: palette.ref_blue_edge }
        }
        RefTone::Untracked => {
            ChipColors { text: palette.pink, fill: palette.ref_pink, edge: palette.ref_pink_edge }
        }
        RefTone::Remote => ChipColors {
            text: palette.accent,
            fill: palette.ref_accent,
            edge: palette.ref_accent_edge,
        },
        RefTone::Tag => ChipColors {
            text: palette.warning,
            fill: palette.ref_amber,
            edge: palette.ref_amber_edge,
        },
    }
}

pub fn ref_chip(label: impl Into<SharedString>, tone: RefTone) -> Div {
    let colors = tone_colors(tone);
    div()
        .flex()
        .flex_none()
        .items_center()
        .max_w_full()
        .min_w_0()
        .h(px(theme::REF_CHIP_HEIGHT_PX))
        .gap(px(theme::REF_CHIP_GAP_PX))
        .px(px(theme::REF_CHIP_PADDING_X_PX))
        .rounded(px(theme::REF_CHIP_RADIUS_PX))
        .border_1()
        .border_color(rgba(colors.edge))
        .bg(rgba(colors.fill))
        .text_size(px(theme::REF_CHIP_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(colors.text))
        .child(icon_sized(tone_glyph(tone), IconSize::Chip, colors.text))
        .child(div().min_w_0().truncate().child(label.into()))
}

pub fn ref_count_pill(label: impl Into<SharedString>) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::REF_CHIP_HEIGHT_PX))
        .px(px(theme::REF_CHIP_PADDING_X_PX))
        .rounded(px(theme::REF_CHIP_RADIUS_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_raised))
        .text_size(px(theme::REF_CHIP_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(palette.text_muted))
        .child(label.into())
}
