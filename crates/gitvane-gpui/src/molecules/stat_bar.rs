use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::copy;
use crate::model::LineCounts;
use crate::theme;

fn cells(count: usize, color: u32) -> impl Iterator<Item = Div> {
    (0..count).map(move |_| {
        div()
            .w(px(theme::STAT_CELL_WIDTH_PX))
            .h(px(theme::STAT_CELL_HEIGHT_PX))
            .rounded(px(theme::RADIUS_SM_PX))
            .bg(rgb(color))
    })
}

pub fn segment_bar(segments: &[(usize, u32)]) -> Div {
    layout::row(px(theme::SPACE_HAIRLINE_PX))
        .flex_none()
        .children(segments.iter().flat_map(|(count, color)| cells(*count, *color)))
}

pub fn share_bar(segments: &[(usize, u32)]) -> Div {
    layout::row(px(theme::SPACE_HAIRLINE_PX)).w_full().h(px(theme::CI_BAR_HEIGHT_PX)).children(
        segments.iter().map(|&(count, color)| {
            div()
                .flex_basis(px(0.0))
                .flex_grow(count as f32)
                .min_w(px(theme::STAT_CELL_WIDTH_PX))
                .rounded(px(theme::RADIUS_SM_PX))
                .bg(rgb(color))
        }),
    )
}

pub fn change_bar(counts: LineCounts) -> Div {
    let segments = counts.cells();
    let palette = theme::palette();
    segment_bar(&[(segments.additions, palette.success), (segments.deletions, palette.danger)])
}

fn summary_text(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(text.into())
}

pub fn stat_summary(file_count: usize, counts: Option<LineCounts>) -> Div {
    let palette = theme::palette();
    let Some(counts) = counts else {
        return div().px(px(theme::SPACE_16_PX)).py(px(theme::SPACE_8_PX)).child(summary_text(
            copy::common_count_one_file_changed_other_files(file_count),
            palette.text_muted,
        ));
    };
    layout::inline(px(theme::INLINE_GROUP_GAP_PX))
        .px(px(theme::SPACE_16_PX))
        .py(px(theme::SPACE_12_PX))
        .border_y_1()
        .border_color(rgb(palette.border))
        .child(summary_text(
            copy::common_count_one_file_changed_other_files(file_count),
            palette.text_secondary,
        ))
        .child(summary_text(copy::stat_additions(counts.additions), palette.success))
        .child(summary_text(copy::stat_deletions(counts.deletions), palette.danger))
        .child(change_bar(counts))
}
