use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, div};

use crate::atoms::markdown_text;
use crate::model::{BodySegment, body_segments};
use crate::molecules::{diagram_source_block, suggestion_block};
use crate::theme::ThemeStyle;
use gpui_base::v_flex;

pub fn comment_body(id: SharedString, segments: &[BodySegment]) -> Div {
    v_flex().gap_2().children(segments.iter().enumerate().map(|(index, segment)| {
        match segment {
            BodySegment::Markdown(text) => div()
                .type_primary()
                .child(markdown_text(ElementId::from((id.clone(), index)), text.clone()))
                .into_any_element(),
            BodySegment::Suggestion {
                original,
                suggested,
                original_emphases,
                suggested_emphases,
            } => suggestion_block(original, original_emphases, suggested, suggested_emphases)
                .into_any_element(),
            BodySegment::Diagram { source } => {
                diagram_source_block(ElementId::from((id.clone(), index)), source)
                    .into_any_element()
            }
        }
    }))
}

pub fn plain_comment_body(id: SharedString, body: &str) -> Div {
    comment_body(id, &body_segments(body))
}
