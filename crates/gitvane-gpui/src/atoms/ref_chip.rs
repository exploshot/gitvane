use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{IconName, icon};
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
        RefRowKind::HostNote => IconName::File,
    }
}

pub fn ref_chip(label: impl Into<SharedString>, kind: RefRowKind, current: bool) -> Div {
    let color = if current { theme::palette().teal } else { theme::palette().text_muted };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_1()
        .rounded_sm()
        .border_1()
        .border_color(rgb(color))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_xs()
        .text_color(rgb(color))
        .child(icon(ref_glyph(kind), color))
        .child(label.into())
}
