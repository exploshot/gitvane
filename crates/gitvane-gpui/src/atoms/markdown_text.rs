use gpui::prelude::*;
use gpui::{ElementId, HighlightStyle, Hsla, SharedString, StyleRefinement, px, rgb};
use gpui_base::{MarkdownExtensions, TextView, TextViewStyle};

use crate::theme;

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(no_json)]
pub struct OpenMarkdownLink(pub String);

fn colour(value: u32) -> Hsla {
    rgb(value).into()
}

fn markdown_heading_style(level: u8) -> StyleRefinement {
    let size_px = match level {
        1 => theme::MARKDOWN_HEADING_PX,
        2 => theme::TYPE_TITLE_PX,
        _ => theme::TYPE_ROW_PRIMARY_PX,
    };
    StyleRefinement::default().text_size(px(size_px))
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
        .with_heading(markdown_heading_style)
}

pub fn markdown_text(id: impl Into<ElementId>, source: impl Into<SharedString>) -> TextView {
    TextView::markdown(id, source).style(markdown_style()).on_link_click(
        |url, _event, window, cx| {
            window.dispatch_action(Box::new(OpenMarkdownLink(url.to_string())), cx);
        },
    )
}

pub fn written_markdown(id: impl Into<ElementId>, source: impl Into<SharedString>) -> TextView {
    markdown_text(id, source)
        .markdown_extensions(MarkdownExtensions::default().preserve_hard_wraps())
}
