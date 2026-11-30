use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon_sized};
use crate::copy;
use crate::model::{RefRowKind, RefTone};
use crate::theme::{self, Tint};

pub fn ref_glyph(kind: RefRowKind) -> IconName {
    match kind {
        RefRowKind::LocalBranch => IconName::GitBranch,
        RefRowKind::RemoteBranch => IconName::Server,
        RefRowKind::Tag => IconName::Tag,
        RefRowKind::Stash => IconName::Archive,
        RefRowKind::Worktree => IconName::FolderTree,
        RefRowKind::Submodule | RefRowKind::Subtree => IconName::Folder,
        RefRowKind::SavedPullRequestView => IconName::GitPullRequest,
        RefRowKind::HostNote => IconName::File,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipColors {
    pub text: u32,
    pub fill: Tint,
    pub edge: Tint,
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
            text: palette.text_secondary,
            fill: theme::tint(palette.text_secondary, theme::REF_NEUTRAL_FILL_PERCENT),
            edge: theme::tint(palette.text_secondary, theme::REF_NEUTRAL_EDGE_PERCENT),
        },
    }
}

pub fn ref_chip(label: impl Into<SharedString>, tone: RefTone, kind: RefRowKind) -> Div {
    let label: SharedString = label.into();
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
        .border_color(colors.edge.rgba())
        .bg(colors.fill.rgba())
        .text_size(px(theme::REF_CHIP_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(colors.text))
        .child(icon_sized(ref_glyph(kind), IconSize::Chip, colors.text))
        .child(label_parts(&label))
}

fn label_parts(label: &str) -> Div {
    let parts = div().flex().min_w_0().overflow_hidden();
    match label.split_once(copy::REF_LABEL_ELLIPSIS) {
        Some((prefix, suffix)) => parts
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(format!("{prefix}{}", copy::REF_LABEL_ELLIPSIS))),
            )
            .child(div().flex_none().child(SharedString::from(suffix.to_owned()))),
        None => parts.child(div().min_w_0().truncate().child(SharedString::from(label.to_owned()))),
    }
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
