use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::copy;
use crate::element_ids::FOOTER_SYNC_SELECTOR;
use crate::model::FooterBranch;
use crate::theme;

fn counter(prefix: &str, count: u32, color: u32) -> Div {
    div().text_color(rgb(color)).child(SharedString::from(format!("{prefix}{count}")))
}

fn working_tree(changes: usize) -> Div {
    match changes {
        0 => div().text_color(rgb(theme::palette().success)).child(copy::CLEAN_TREE),
        count => div().text_color(rgb(theme::palette().warning)).child(copy::change_count(count)),
    }
}

pub fn ahead_behind(branch: &FooterBranch) -> Div {
    let base = div()
        .debug_selector(|| FOOTER_SYNC_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap(px(theme::STATUS_BAR_SYNC_GAP_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::STATUS_BAR_SYNC_TEXT_PX));
    if !branch.diverged() {
        return base.child(working_tree(branch.changes));
    }
    base.children(
        branch.ahead.map(|count| counter(copy::AHEAD_PREFIX, count, theme::palette().success)),
    )
    .children(branch.behind.map(|count| counter(copy::BEHIND_PREFIX, count, theme::palette().blue)))
    .children((branch.changes > 0).then(|| working_tree(branch.changes)))
}
