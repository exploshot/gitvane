use gpui::{ElementId, HighlightStyle, Hsla, SharedString, rgb};
use gpui_base::{TextView, TextViewStyle};

use crate::theme;

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(no_json)]
pub struct OpenMarkdownLink(pub String);

fn colour(value: u32) -> Hsla {
    rgb(value).into()
}

fn markdown_style() -> TextViewStyle {
    let palette = theme::palette();
    TextViewStyle::default()
        .with_foreground(colour(palette.text))
        .with_muted_foreground(colour(palette.text_muted))
        .with_link(colour(palette.accent))
        .with_code_background(colour(palette.surface_raised))
        .with_inline_code(HighlightStyle {
            color: Some(colour(palette.text)),
            background_color: Some(colour(palette.surface_raised)),
            ..HighlightStyle::default()
        })
        .with_border(colour(palette.border))
        .with_dark(palette.is_dark)
}

pub fn markdown_text(id: impl Into<ElementId>, source: impl Into<SharedString>) -> TextView {
    TextView::markdown(id, source).style(markdown_style()).on_link_click(
        |url, _event, window, cx| {
            window.dispatch_action(Box::new(OpenMarkdownLink(url.to_string())), cx);
        },
    )
}
