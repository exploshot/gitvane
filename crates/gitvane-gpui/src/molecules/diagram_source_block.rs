use gpui::{Div, ElementId};

use super::suggestion_block::captioned_block;
use crate::atoms::markdown_text;
use crate::copy;

pub fn diagram_source_block(id: impl Into<ElementId>, source: &str) -> Div {
    captioned_block(copy::DIAGRAM_SOURCE_LABEL, markdown_text(id, format!("```\n{source}\n```")))
}
