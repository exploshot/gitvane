use crate::symbols;
use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::{CountStyle, IconName, IconSize, count_pill, icon_sized};
use crate::model::RefRowKind;
use crate::theme;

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

pub fn ref_chip(label: impl Into<SharedString>, color: Option<usize>, kind: RefRowKind) -> Div {
    let label: SharedString = label.into();
    let (text, fill, edge) = match color {
        Some(index) => {
            let fill = rgb(theme::GRAPH_LANE_COLORS[index]);
            (theme::GRAPH_LABEL_TEXT, fill, fill)
        }
        None => {
            let text = theme::palette().text_secondary;
            (
                text,
                theme::tint(text, theme::REF_NEUTRAL_FILL_PERCENT).rgba(),
                theme::tint(text, theme::REF_NEUTRAL_EDGE_PERCENT).rgba(),
            )
        }
    };
    div()
        .flex()
        .items_center()
        .max_w_full()
        .min_w_0()
        .h(px(theme::sized(theme::REF_CHIP_HEIGHT_PX)))
        .gap(px(theme::CHIP_GAP_PX))
        .px(px(theme::CHIP_PADDING_X_PX))
        .rounded(px(theme::RADIUS_SM_PX))
        .border_1()
        .border_color(edge)
        .bg(fill)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(text))
        .child(icon_sized(ref_glyph(kind), IconSize::Chip, text))
        .child(label_parts(&label))
}

pub fn chip_overflow(label: impl Into<SharedString>) -> Div {
    count_pill(label, CountStyle::Pill)
        .flex()
        .items_center()
        .h(px(theme::sized(theme::REF_CHIP_HEIGHT_PX)))
        .rounded(px(theme::RADIUS_SM_PX))
}

fn label_parts(label: &str) -> Div {
    let parts = div().flex().min_w_0().overflow_hidden();
    match label.split_once(symbols::REF_LABEL_ELLIPSIS) {
        Some((prefix, suffix)) => parts
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(format!("{prefix}{}", symbols::REF_LABEL_ELLIPSIS))),
            )
            .child(div().flex_none().child(SharedString::from(suffix.to_owned()))),
        None => parts.child(div().min_w_0().truncate().child(SharedString::from(label.to_owned()))),
    }
}
