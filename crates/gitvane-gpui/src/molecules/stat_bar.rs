use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::muted_text;
use crate::copy;
use crate::model::LineCounts;
use crate::theme;

fn cells(count: usize, color: u32) -> impl Iterator<Item = Div> {
    (0..count).map(move |_| {
        div().w(px(theme::STAT_CELL_WIDTH_PX)).h(px(theme::STAT_CELL_HEIGHT_PX)).bg(rgb(color))
    })
}

pub fn stat_bar(counts: LineCounts) -> Div {
    let segments = counts.cells();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .text_xs()
        .child(
            muted_text(copy::stat_additions(counts.additions))
                .text_color(rgb(theme::palette().success)),
        )
        .child(
            muted_text(copy::stat_deletions(counts.deletions))
                .text_color(rgb(theme::palette().danger)),
        )
        .child(
            div()
                .flex()
                .gap(px(theme::STAT_CELL_GAP_PX))
                .children(cells(segments.additions, theme::palette().success))
                .children(cells(segments.deletions, theme::palette().danger)),
        )
}
