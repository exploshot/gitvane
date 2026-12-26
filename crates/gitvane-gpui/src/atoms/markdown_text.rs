use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    ElementId, HighlightStyle, Hsla, ImageCacheError, ImageSource, SharedString, StyleRefinement,
    div, px, rgb,
};
use gpui_base::{
    MarkdownExtensions, MarkdownNode, TextView, TextViewState, TextViewStyle, markdown_ast,
};

use super::{IconName, IconSize, icon_sized};
use crate::{copy, theme};

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(no_json)]
pub struct OpenMarkdownLink(pub String);

#[derive(Clone, Copy)]
enum Pictures {
    Loaded,
    Blocked,
}

impl Pictures {
    fn apply(self, view: TextView) -> TextView {
        match self {
            Self::Loaded => view,
            Self::Blocked => view.image_source(|_| {
                ImageSource::Custom(Arc::new(|_, _| {
                    Some(Err(ImageCacheError::Asset(copy::MARKDOWN_REMOTE_IMAGE_BLOCKED.into())))
                }))
            }),
        }
    }
}

pub fn markdown_extensions(preserve_hard_wraps: bool) -> MarkdownExtensions {
    extensions_with(preserve_hard_wraps, Pictures::Loaded)
}

fn extensions_with(preserve_hard_wraps: bool, pictures: Pictures) -> MarkdownExtensions {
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
                    || !cx
                        .node_source(first)?
                        .lines()
                        .next()?
                        .trim_end()
                        .eq_ignore_ascii_case(marker)
                {
                    return None;
                }
                let source = cx.node_source(node)?;
                let offset = node.position()?.start.offset;
                let preceding = cx.source().get(..offset)?;
                let prefix = match preceding.rsplit_once('\n') {
                    Some((_, prefix)) => prefix,
                    None => preceding,
                };
                let continuation = prefix
                    .chars()
                    .map(|part| if part == '>' || part.is_whitespace() { part } else { ' ' })
                    .collect::<String>();
                let mut body = String::new();
                if let Some((_, content)) = source.split_once('\n') {
                    for line in content.split_inclusive('\n') {
                        let Some(unprefixed) = line.strip_prefix(&continuation) else {
                            body.push_str(line);
                            continue;
                        };
                        let Some(quoted) = unprefixed.strip_prefix('>') else {
                            body.push_str(unprefixed);
                            continue;
                        };
                        let Some(unspaced) = quoted.strip_prefix(' ') else {
                            body.push_str(quoted);
                            continue;
                        };
                        body.push_str(unspaced);
                    }
                }
                let body = Arc::new(SharedString::from(body));
                Some(
                    MarkdownNode::new(marker, Arc::clone(&body))
                        .text(body.as_ref().clone())
                        .markdown(source.to_owned()),
                )
            })
            .block_renderer(marker, move |node, window, cx| {
                let (Some(body), Some(range)) =
                    (node.data::<Arc<SharedString>>(), node.source_range())
                else {
                    return div().child(copy::MARKDOWN_CALLOUT_INVALID);
                };
                let id = SharedString::from(format!(
                    "callout-body/{:p}/{}",
                    Arc::as_ptr(body),
                    range.start
                ));
                let state = window
                    .use_keyed_state(id, cx, |_, cx| TextViewState::markdown(body.as_str(), cx));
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
                        pictures
                            .apply(markdown_view(TextView::new(&state)))
                            .markdown_extensions(extensions_with(preserve_hard_wraps, pictures)),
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
        1 => theme::sized(theme::MARKDOWN_HEADING_PX),
        2 => theme::sized(theme::TYPE_TITLE_PX),
        _ => theme::sized(theme::TYPE_ROW_PRIMARY_PX),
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
    markdown_view(TextView::markdown(id, source)).markdown_extensions(markdown_extensions(false))
}

fn markdown_view(view: TextView) -> TextView {
    view.style(markdown_style()).on_link_click(|url, _event, window, cx| {
        window.dispatch_action(Box::new(OpenMarkdownLink(url.to_string())), cx);
    })
}

pub fn offline_markdown(id: impl Into<ElementId>, source: impl Into<SharedString>) -> TextView {
    Pictures::Blocked
        .apply(markdown_view(TextView::markdown(id, source)))
        .markdown_extensions(extensions_with(false, Pictures::Blocked))
}

pub fn written_markdown(id: impl Into<ElementId>, source: impl Into<SharedString>) -> TextView {
    markdown_text(id, source).markdown_extensions(markdown_extensions(true))
}
