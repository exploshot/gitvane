use std::sync::Arc;

use gitvane_gpui::atoms::{markdown_extensions, markdown_text, written_markdown};
use gpui::prelude::*;
use gpui::{Context, Render, TestAppContext, Window, div, px};
use gpui_base::text::editor_host::{BlockNode, parse_markdown};

use crate::support::redraw;

const FILE: &str = "file-text";
const WRITTEN: &str = "written-text";
const SOURCE: &str = "first\nsecond\r\nthird";
const WIDTH_PX: f32 = 600.0;

#[test]
fn github_callouts_require_a_standalone_marker_on_the_first_quote_line() {
    let markers = ["[!NOTE]", "[!TIP]", "[!IMPORTANT]", "[!WARNING]", "[!CAUTION]"];
    let source = markers
        .iter()
        .map(|marker| format!("> {marker}\n> Callout **body**"))
        .chain(["> [!NOTE] with text".to_owned(), "A paragraph with [!TIP] inside it".to_owned()])
        .collect::<Vec<_>>()
        .join("\n\n");
    for preserve_hard_wraps in [false, true] {
        let extensions = Arc::new(markdown_extensions(preserve_hard_wraps));
        let blocks = parse_markdown(&source, Arc::clone(&extensions)).expect("parsed blocks");
        assert_eq!(blocks.len(), 7);
        for (marker, block) in markers.iter().zip(&blocks) {
            let BlockNode::Custom { node, .. } = block else {
                panic!("expected a callout for {marker}, got {block:?}");
            };
            assert_eq!(node.name(), *marker);
            assert_eq!(node.as_markdown(), format!("> {marker}\n> Callout **body**"));
            assert_eq!(node.as_text(), "Callout **body**");
            let body = parse_markdown(node.as_text(), Arc::clone(&extensions))
                .expect("parsed callout body");
            let [BlockNode::Paragraph(paragraph)] = body.as_slice() else {
                panic!("expected the body paragraph: {body:?}");
            };
            assert_eq!(
                paragraph.children().iter().map(|run| run.text()).collect::<String>(),
                "Callout body"
            );
        }
        let BlockNode::Blockquote { children, .. } = &blocks[markers.len()] else {
            panic!("a marker followed by text must stay a plain quote");
        };
        let [BlockNode::Paragraph(paragraph)] = children.as_slice() else {
            panic!("expected the plain quote paragraph");
        };
        assert_eq!(
            paragraph.children().iter().map(|run| run.text()).collect::<String>(),
            "[!NOTE] with text"
        );
        let BlockNode::Paragraph(paragraph) = &blocks[markers.len() + 1] else {
            panic!("a marker inside a paragraph must stay plain");
        };
        assert_eq!(
            paragraph.children().iter().map(|run| run.text()).collect::<String>(),
            "A paragraph with [!TIP] inside it"
        );
    }
}

struct Texts;

impl Render for Texts {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(WIDTH_PX))
            .child(div().debug_selector(|| FILE.to_owned()).child(markdown_text("file", SOURCE)))
            .child(
                div()
                    .debug_selector(|| WRITTEN.to_owned())
                    .child(written_markdown("written", SOURCE)),
            )
    }
}

#[test]
fn a_written_text_keeps_its_line_breaks_and_a_markdown_file_reflows() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| Texts);
    redraw(window);
    window.run_until_parked();
    redraw(window);

    let file = window.debug_bounds(FILE).expect("file text laid out").size.height;
    let written = window.debug_bounds(WRITTEN).expect("written text laid out").size.height;
    assert!(file > px(0.0));
    assert!(written > file * 2.5, "{written:?} against {file:?}");
}
