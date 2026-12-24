use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::atoms::{IconName, IconSize, TooltipExt, icon_sized};
use crate::element_ids::{worktree_overlap_mark_id, worktree_overlap_mark_selector};
use crate::theme;

pub fn worktree_overlap_mark(path: &str, hint: Option<&str>) -> Div {
    let palette = theme::palette();
    let selector = worktree_overlap_mark_selector(path);
    div()
        .flex_none()
        .w(px(theme::WORKTREE_OVERLAP_MARK_WIDTH_PX))
        .flex()
        .items_center()
        .justify_center()
        .children(hint.map(|hint| {
            div()
                .id(worktree_overlap_mark_id(path))
                .debug_selector(move || selector)
                .child(icon_sized(IconName::GitCompareArrows, IconSize::Tiny, palette.warning))
                .hint(hint.to_owned())
        }))
}
