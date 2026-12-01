use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::copy;
use crate::model::{CiCounts, LineCounts};
use crate::theme;

fn cells(count: usize, color: u32) -> impl Iterator<Item = Div> {
    (0..count).map(move |_| {
        div()
            .w(px(theme::STAT_CELL_WIDTH_PX))
            .h(px(theme::STAT_CELL_HEIGHT_PX))
            .rounded(px(theme::STAT_CELL_RADIUS_PX))
            .bg(rgb(color))
    })
}

pub fn segment_bar(segments: &[(usize, u32)]) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(theme::STAT_CELL_GAP_PX))
        .children(segments.iter().flat_map(|(count, color)| cells(*count, *color)))
}

pub fn ci_bar(counts: CiCounts) -> Div {
    let palette = theme::palette();
    let [passed, failed, pending] = counts.cells();
    segment_bar(&[(passed, palette.success), (failed, palette.danger), (pending, palette.warning)])
}

pub fn change_bar(counts: LineCounts) -> Div {
    let segments = counts.cells();
    let palette = theme::palette();
    segment_bar(&[(segments.additions, palette.success), (segments.deletions, palette.danger)])
}

fn summary_text(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(theme::STAT_SUMMARY_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(text.into())
}

pub fn stat_summary(file_count: usize, counts: Option<LineCounts>) -> Div {
    let palette = theme::palette();
    let Some(counts) = counts else {
        return div()
            .px(px(theme::STAT_SUMMARY_PADDING_X_PX))
            .py(px(theme::STAT_SUMMARY_PLAIN_PADDING_Y_PX))
            .child(summary_text(copy::detail_files(file_count), palette.text_muted));
    };
    div()
        .flex()
        .items_center()
        .gap(px(theme::STAT_SUMMARY_GAP_PX))
        .px(px(theme::STAT_SUMMARY_PADDING_X_PX))
        .py(px(theme::STAT_SUMMARY_PADDING_Y_PX))
        .border_y_1()
        .border_color(rgb(palette.border))
        .child(summary_text(copy::detail_files(file_count), palette.text_secondary))
        .child(summary_text(copy::stat_additions(counts.additions), palette.success))
        .child(summary_text(copy::stat_deletions(counts.deletions), palette.danger))
        .child(change_bar(counts))
}
