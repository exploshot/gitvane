use crate::molecules::content_layout as layout;
use crate::symbols;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::TooltipExt;
use crate::copy;
use crate::element_ids::FOOTER_SYNC_SELECTOR;
use crate::model::FooterBranch;
use crate::theme;

fn counter(prefix: &str, count: u32, color: u32) -> Div {
    div().text_color(rgb(color)).child(SharedString::from(format!("{prefix}{count}")))
}

fn working_tree(changes: usize) -> Div {
    match changes {
        0 => div().text_color(rgb(theme::palette().success)).child(copy::COMMON_CLEAN_2),
        count => div().text_color(rgb(theme::palette().warning)).child(copy::change_count(count)),
    }
}

pub fn ahead_behind(branch: &FooterBranch) -> Div {
    let base = layout::inline(px(theme::SPACE_6_PX))
        .min_w_0()
        .truncate()
        .debug_selector(|| FOOTER_SYNC_SELECTOR.to_owned())
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)));
    let counts = if !branch.diverged() {
        base.child(working_tree(branch.changes).truncate())
    } else {
        base.children(
            branch
                .ahead
                .map(|count| counter(symbols::AHEAD_PREFIX, count, theme::palette().success)),
        )
        .children(
            branch
                .behind
                .map(|count| counter(symbols::BEHIND_PREFIX, count, theme::palette().blue)),
        )
    };
    counts.child(
        div()
            .id(crate::element_ids::FOOTER_FETCH_AGE_ID)
            .w(px(theme::FETCH_AGE_WIDTH_PX))
            .min_w_0()
            .truncate()
            .text_color(rgb(if branch.fetch_failed {
                theme::palette().warning
            } else {
                theme::palette().text_muted
            }))
            .child(branch.fetch_age.clone())
            .hint(branch.fetch_hint.clone()),
    )
}
