use gpui::prelude::*;
use gpui::{Div, ElementId, div, px, rgb};

use crate::atoms::markdown_text;
use crate::copy;
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub fn diagram_source_block(id: impl Into<ElementId>, source: &str) -> Div {
    let palette = theme::palette();
    v_flex()
        .border_1()
        .border_color(rgb(palette.border))
        .rounded(px(theme::RADIUS_MD_PX))
        .overflow_hidden()
        .child(
            div()
                .px_2()
                .py_1()
                .type_secondary()
                .text_color(rgb(palette.text_muted))
                .child(copy::DIAGRAM_SOURCE_LABEL),
        )
        .child(markdown_text(id, format!("```\n{source}\n```")))
}
