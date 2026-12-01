use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::markdown_text;
use crate::model::{BodySegment, body_segments};
use crate::molecules::suggestion_block;
use gpui_base::v_flex;

const SEGMENT_SEPARATOR: &str = "-segment-";

pub fn comment_body(id_prefix: &str, body: &str, anchor: &[String]) -> Div {
    v_flex().gap_2().children(body_segments(body).into_iter().enumerate().map(
        |(index, segment)| {
            let id = SharedString::from(format!("{id_prefix}{SEGMENT_SEPARATOR}{index}"));
            match segment {
                BodySegment::Markdown(text) => {
                    div().text_sm().child(markdown_text(id, text)).into_any_element()
                }
                BodySegment::Suggestion(lines) => {
                    suggestion_block(anchor, &lines).into_any_element()
                }
            }
        },
    ))
}
