use gpui::prelude::*;
use gpui::{Div, ElementId, div, px, rgb};

use crate::atoms::markdown_text;
use crate::copy;
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub fn diagram_source_block(id: impl Into<ElementId>, source: &str) -> Div {
    let notice = if source.len() > theme::DIAGRAM_MAX_SOURCE_BYTES {
        copy::diagram_too_large_notice(source.len(), theme::DIAGRAM_MAX_SOURCE_BYTES)
    } else {
        copy::DIAGRAM_UNSUPPORTED_NOTICE.to_owned()
    };
    let palette = theme::palette();
    v_flex()
        .border_1()
        .border_color(rgb(palette.border))
        .rounded(px(theme::RADIUS_MD_PX))
        .overflow_hidden()
        .child(div().px_2().py_1().type_secondary().text_color(rgb(palette.text_muted)).child(
            format!("{}{}{notice}", copy::DIAGRAM_SOURCE_LABEL, copy::DIAGRAM_NOTICE_SEPARATOR),
        ))
        .child(markdown_text(id, format!("```\n{source}\n```")))
}
