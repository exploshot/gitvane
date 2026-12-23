use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon_sized};
use crate::copy;
use crate::model::RefRowKind;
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
struct ChipColors {
    text: u32,
    fill: Tint,
    edge: Tint,
}

fn ref_colors(index: Option<usize>) -> ChipColors {
    match index {
        Some(index) => {
            let color = theme::graph_color(Some(index));
            ChipColors {
                text: theme::GRAPH_LABEL_TEXT,
                fill: theme::tint(color, theme::GRAPH_LABEL_FILL_PERCENT),
                edge: theme::tint(color, theme::GRAPH_LABEL_FILL_PERCENT),
            }
        }
        None => {
            let color = theme::palette().text_secondary;
            ChipColors {
                text: color,
                fill: theme::tint(color, theme::REF_NEUTRAL_FILL_PERCENT),
                edge: theme::tint(color, theme::REF_NEUTRAL_EDGE_PERCENT),
            }
        }
    }
}

pub fn ref_chip(label: impl Into<SharedString>, color: Option<usize>, kind: RefRowKind) -> Div {
    let label: SharedString = label.into();
    let colors = ref_colors(color);
    div()
        .flex()
        .flex_none()
        .items_center()
        .max_w_full()
        .min_w_0()
        .h(px(theme::REF_CHIP_HEIGHT_PX))
        .gap(px(theme::CHIP_GAP_PX))
        .px(px(theme::CHIP_PADDING_X_PX))
        .rounded(px(theme::RADIUS_SM_PX))
        .border_1()
        .border_color(colors.edge.rgba())
        .bg(colors.fill.rgba())
        .text_size(px(theme::TYPE_CAPTION_PX))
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
