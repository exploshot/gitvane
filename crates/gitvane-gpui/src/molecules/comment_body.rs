use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::markdown_text;

pub fn comment_body(id: &str, body: &str) -> Div {
    div().text_sm().child(markdown_text(SharedString::from(id.to_owned()), body.to_owned()))
}
