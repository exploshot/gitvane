use std::sync::Arc;

use gitvane_gpui::atoms::{markdown_extensions, markdown_text, written_markdown};
use gpui::prelude::*;
use gpui::{Context, Entity, Render, SharedString, TestAppContext, Window, div, px};
use gpui_base::text::editor_host::{BlockNode, FlowPosition, RenderContext, parse_markdown};
use gpui_base::{MarkdownExtensions, MarkdownNode, TextViewState};

use crate::support::redraw;

const FILE: &str = "file-text";
const WRITTEN: &str = "written-text";
const SOURCE: &str = "first\nsecond\r\nthird";
const WIDTH_PX: f32 = 600.0;

fn callouts(blocks: &[BlockNode]) -> Vec<&MarkdownNode> {
    let mut nodes = Vec::new();
    for block in blocks {
        match block {
            BlockNode::Custom { node, .. } => nodes.push(node),
            BlockNode::Root { children, .. }
            | BlockNode::Blockquote { children, .. }
            | BlockNode::List { children, .. }
            | BlockNode::ListItem { children, .. } => nodes.extend(callouts(children)),
            _ => {}
        }
    }
    nodes
}

struct CalloutBlocks {
    blocks: Vec<BlockNode>,
    extensions: Arc<MarkdownExtensions>,
    states: Vec<Entity<TextViewState>>,
}

impl Render for CalloutBlocks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context =
            RenderContext::from_app(cx).with_markdown_extensions(Arc::clone(&self.extensions));
        let blocks = self.blocks.iter().collect::<Vec<_>>();
        let elements = blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                block.render(
                    index,
                    FlowPosition::at(&blocks, index, index + 1 == blocks.len()),
                    &context,
                    window,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        self.states = callouts(&self.blocks)
            .into_iter()
            .map(|node| {
                let body = node.data::<Arc<SharedString>>().expect("retained body");
                let range = node.source_range().expect("source range");
                let id = SharedString::from(format!(
                    "callout-body/{:p}/{}",
                    Arc::as_ptr(body),
                    range.start
                ));
                window.use_keyed_state(id, cx, |_, _| panic!("callout renderer must create state"))
            })
            .collect();
        div().w(px(WIDTH_PX)).children(elements)
    }
}

#[test]
fn callouts_keep_distinct_shared_bodies_and_respect_markdown_structure() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "> [!NOTE]\n> Note\n\n> [!TIP]\n> Tip\n\n> [!IMPORTANT]\n> Important\n\n> [!WARNING]\n> Warning\n\n> [!CAUTION]\n> Caution",
            &[
                ("[!NOTE]", "Note"),
                ("[!TIP]", "Tip"),
                ("[!IMPORTANT]", "Important"),
                ("[!WARNING]", "Warning"),
                ("[!CAUTION]", "Caution"),
            ],
        ),
        (
            "> [!NOTE]\n> First **body**\n\n> [!NOTE]\n> Second body",
            &[("[!NOTE]", "First **body**"), ("[!NOTE]", "Second body")],
        ),
        ("> > [!NOTE]\n> > Nested body", &[("[!NOTE]", "Nested body")]),
        ("> [!note]\n> Lower case", &[("[!NOTE]", "Lower case")]),
        ("> [!tIp]\n> Mixed case", &[("[!TIP]", "Mixed case")]),
        ("> [!NOTE]\r\n> Windows body", &[("[!NOTE]", "Windows body")]),
        ("```md\n> [!NOTE]\n> Still code\n```", &[]),
        ("> [!NOTE]\nLazy continuation", &[("[!NOTE]", "Lazy continuation")]),
        ("> [!NOTE] with text", &[]),
        ("A paragraph with [!TIP] inside it", &[]),
        ("> [!NOTE]", &[("[!NOTE]", "")]),
        ("- > [!NOTE]\n  > List body", &[("[!NOTE]", "List body")]),
        ("1. > [!TIP]\n   > First\n   > second", &[("[!TIP]", "First\nsecond")]),
        ("> - > [!NOTE]\n>   > Quoted list", &[("[!NOTE]", "Quoted list")]),
        ("> [!NOTE]\n> - one\n>   - two", &[("[!NOTE]", "- one\n  - two")]),
        ("> [!NOTE]\n> ```\n> > code\n> ```", &[("[!NOTE]", "```\n> code\n```")]),
    ];
    for preserve_hard_wraps in [false, true] {
        let extensions = Arc::new(markdown_extensions(preserve_hard_wraps));
        for &(source, expected) in cases {
            let blocks = parse_markdown(source, Arc::clone(&extensions)).expect("parsed blocks");
            assert!(!blocks.is_empty(), "{source}");
            let nodes = callouts(&blocks);
            assert_eq!(nodes.len(), expected.len(), "{source}");
            let other_document =
                parse_markdown(source, Arc::clone(&extensions)).expect("second document");
            let other_nodes = callouts(&other_document);
            assert_eq!(other_nodes.len(), nodes.len());
            let mut identities = std::collections::HashSet::new();
            for ((node, other), &(marker, expected_body)) in
                nodes.iter().zip(other_nodes).zip(expected)
            {
                assert_eq!(node.name(), marker);
                assert_eq!(node.as_text(), expected_body);
                let range = node.source_range().expect("callout source range");
                assert_eq!(node.as_markdown(), &source[range.clone()]);
                let body = node.data::<Arc<SharedString>>().expect("retained body");
                assert_eq!(body.as_str(), expected_body);
                let cloned = (*node).clone();
                let retained = cloned.data::<Arc<SharedString>>().expect("cloned body");
                assert!(Arc::ptr_eq(body, retained));
                assert_eq!(body.as_ptr(), retained.as_ptr());
                assert!(identities.insert((Arc::as_ptr(body), range.start)));
                let other_body = other.data::<Arc<SharedString>>().expect("other document body");
                assert!(!Arc::ptr_eq(body, other_body));
                let rendered = parse_markdown(body, Arc::clone(&extensions)).expect("body blocks");
                if expected_body.is_empty() {
                    assert!(rendered.is_empty());
                } else if !expected_body.contains('\n') {
                    let [BlockNode::Paragraph(paragraph)] = rendered.as_slice() else {
                        panic!("expected a body paragraph: {rendered:?}");
                    };
                    assert_eq!(
                        paragraph.children().iter().map(|run| run.text()).collect::<String>(),
                        expected_body.replace("**", "")
                    );
                }
            }
            if source.starts_with("```") {
                let [BlockNode::CodeBlock(code)] = blocks.as_slice() else {
                    panic!("expected fenced code: {blocks:?}");
                };
                assert_eq!(code.code().as_str(), "> [!NOTE]\n> Still code");
            }
            let (view, window) = cx.add_window_view(|_, _| CalloutBlocks {
                blocks: blocks.into_iter().chain(other_document).collect(),
                extensions: Arc::clone(&extensions),
                states: Vec::new(),
            });
            redraw(window);
            window.run_until_parked();
            redraw(window);
            let states = window.update(|_, cx| view.read(cx).states.clone());
            assert_eq!(states.len(), expected.len() * 2);
            let identities = states.iter().map(Entity::entity_id).collect::<Vec<_>>();
            assert_eq!(
                identities.iter().collect::<std::collections::HashSet<_>>().len(),
                states.len()
            );
            window.update(|_, cx| {
                for (state, &(_, body)) in states
                    .iter()
                    .zip(expected.iter().cycle())
                    .filter(|(_, (_, body))| !body.contains('\n'))
                {
                    assert_eq!(
                        state.read(cx).rendered_text().as_str().trim_end(),
                        body.replace("**", "")
                    );
                }
            });
            redraw(window);
            let retained = window.update(|_, cx| {
                view.read(cx).states.iter().map(Entity::entity_id).collect::<Vec<_>>()
            });
            assert_eq!(identities, retained);
        }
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
