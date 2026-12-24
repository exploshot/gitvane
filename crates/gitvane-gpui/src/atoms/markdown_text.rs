use gpui::prelude::*;
use gpui::{ElementId, HighlightStyle, Hsla, SharedString, StyleRefinement, div, px, rgb};
use gpui_base::{MarkdownExtensions, MarkdownNode, TextView, TextViewStyle, markdown_ast};

use super::{IconName, IconSize, icon_sized};
use crate::{copy, theme};

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(no_json)]
pub struct OpenMarkdownLink(pub String);

pub fn markdown_extensions(preserve_hard_wraps: bool) -> MarkdownExtensions {
    let palette = theme::palette();
    let mut extensions = MarkdownExtensions::default();
    if preserve_hard_wraps {
        extensions = extensions.preserve_hard_wraps();
    }
    for (marker, title, icon, colour) in [
        ("[!NOTE]", copy::MARKDOWN_NOTE, IconName::Info, palette.blue),
        ("[!TIP]", copy::MARKDOWN_TIP, IconName::Zap, palette.success),
        ("[!IMPORTANT]", copy::MARKDOWN_IMPORTANT, IconName::MessageSquare, palette.accent),
        ("[!WARNING]", copy::MARKDOWN_WARNING, IconName::TriangleAlert, palette.warning),
        ("[!CAUTION]", copy::MARKDOWN_CAUTION, IconName::TriangleAlert, palette.danger),
    ] {
        extensions = extensions
            .block_parser(move |node, cx| {
                let markdown_ast::Node::Blockquote(quote) = node else {
                    return None;
                };
                let first = quote.children.first()?;
                if !matches!(first, markdown_ast::Node::Paragraph(_))
                    || node.position()?.start.line != first.position()?.start.line
                    || cx.node_source(first)?.lines().next()?.trim_end() != marker
                {
                    return None;
                }
                let source = cx.node_source(node)?;
                let offset = node.position()?.start.offset;
                let line_start =
                    cx.source().get(..offset)?.rfind('\n').map_or(0, |offset| offset + 1);
                let prefix = cx.source().get(line_start..offset)?;
                let body = source.split_once('\n').map_or(String::new(), |(_, body)| {
                    body.split_inclusive('\n')
                        .map(|line| {
                            let line = line.strip_prefix(prefix).map_or(line, |line| line);
                            match line.strip_prefix('>') {
                                Some(line) => line.strip_prefix(' ').map_or(line, |line| line),
                                None => line,
                            }
                        })
                        .collect::<String>()
                });
                Some(MarkdownNode::new(marker, ()).text(body).markdown(source.to_owned()))
            })
            .block_renderer(marker, move |node, _, _| {
                div()
                    .flex()
                    .flex_col()
                    .border_l_2()
                    .border_color(rgb(colour))
                    .pl(px(theme::SPACE_12_PX))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::SPACE_8_PX))
                            .text_color(rgb(colour))
                            .child(icon_sized(icon, IconSize::Chip, colour))
                            .child(title),
                    )
                    .child(
                        markdown_text("callout-body", node.as_text().to_owned())
                            .markdown_extensions(markdown_extensions(preserve_hard_wraps)),
                    )
            });
    }
    extensions
}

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
    TextView::markdown(id, source)
        .markdown_extensions(markdown_extensions(false))
        .style(markdown_style())
        .on_link_click(|url, _event, window, cx| {
            window.dispatch_action(Box::new(OpenMarkdownLink(url.to_string())), cx);
        })
}

pub fn written_markdown(id: impl Into<ElementId>, source: impl Into<SharedString>) -> TextView {
    markdown_text(id, source).markdown_extensions(markdown_extensions(true))
}
