use gpui::prelude::*;
use gpui::{Div, SharedString, px, rgb};

use super::content_layout as layout;
use super::row_columns::fixed_column;
use crate::atoms::meta_text;
use crate::theme::{self, ThemeStyle};

pub fn grid_row(height_px: f32) -> Div {
    layout::inline(px(theme::SPACE_12_PX))
        .h(px(theme::sized(height_px)))
        .px(px(theme::SPACE_12_PX))
        .type_secondary()
}

pub fn column_heading<T: Into<SharedString>>(
    height_px: f32,
    columns: impl IntoIterator<Item = (Option<f32>, Option<T>)>,
) -> Div {
    grid_row(height_px).border_b_1().border_color(rgb(theme::palette().border)).children(
        columns.into_iter().map(|(width, title)| {
            let cell = match width {
                Some(width) => fixed_column(width),
                None => layout::flexible(),
            };
            cell.children(title.map(|title| meta_text(title).truncate()))
        }),
    )
}
