use gpui::prelude::*;
use gpui::{Div, div, rgb};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Search,
    Folder,
    Conflict,
    Changes,
    Branch,
    Unavailable,
    More,
}

fn glyph(icon: Icon) -> &'static str {
    match icon {
        Icon::Search => "⌕",
        Icon::Folder => "▤",
        Icon::Conflict => "⚠",
        Icon::Changes => "✎",
        Icon::Branch => "⑂",
        Icon::Unavailable => "⊘",
        Icon::More => "⋯",
    }
}

pub fn icon(icon: Icon, color: u32) -> Div {
    div().flex_none().text_sm().text_color(rgb(color)).child(glyph(icon))
}
