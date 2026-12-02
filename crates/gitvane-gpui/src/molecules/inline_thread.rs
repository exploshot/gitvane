use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{ActionHandler, action_click, diff_line, meta_text, pressable};
use crate::copy;
use crate::element_ids::{diff_thread_full_id, diff_thread_id};
use crate::model::{CommentPromptKind, CommentRef, Emphasis, ThreadBlock, hunk_tail};
use crate::molecules::thread_comment::{ThreadFace, row, thread_header};
use crate::theme;
use gpui_base::{h_flex, v_flex};
use shared_types::provider::{ProviderMinimizeClassifier, ProviderReaction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadIntent {
    Toggle(usize),
    ShowFull(usize),
    Reply(usize),
    Resolve(usize),
    Expand(CommentRef),
    React(CommentRef, ProviderReaction),
    Edit(CommentRef),
    Ask(CommentRef, CommentPromptKind),
    Dismiss,
    Delete(CommentRef),
    Minimize(CommentRef, ProviderMinimizeClassifier),
}

pub type ThreadAction = ActionHandler<ThreadIntent>;

fn clickable(
    content: Div,
    id: SharedString,
    intent: ThreadIntent,
    on_intent: Option<&ThreadAction>,
) -> Div {
    match on_intent {
        Some(action) => div().child(pressable(content, id, true, action_click(action, intent))),
        None => content,
    }
}

fn header(block: &ThreadBlock, on_intent: Option<&ThreadAction>) -> Div {
    let palette = theme::palette();
    let full = (block.open && block.truncated)
        .then(|| row().child(meta_text(copy::DIFF_THREAD_SHOW_FULL)));
    h_flex()
        .bg(rgb(palette.surface_raised))
        .border_y_1()
        .border_color(rgb(palette.border))
        .child(clickable(
            thread_header(&block.thread),
            diff_thread_id(block.id),
            ThreadIntent::Toggle(block.id),
            on_intent,
        ))
        .children(full.map(|full| {
            clickable(
                full,
                diff_thread_full_id(block.id),
                ThreadIntent::ShowFull(block.id),
                on_intent,
            )
        }))
}

fn hunk_rows(block: &ThreadBlock) -> Vec<Div> {
    let emphasis = Emphasis::default();
    block
        .thread
        .hunk
        .as_deref()
        .filter(|_| block.grouped)
        .into_iter()
        .flat_map(hunk_tail)
        .map(|line| {
            div().h(px(theme::DIFF_ROW_HEIGHT_PX)).flex().child(diff_line(
                &[line.old_lineno, line.new_lineno],
                Some(line.origin),
                false,
                line.text.clone(),
                &emphasis,
            ))
        })
        .collect()
}

pub fn inline_thread(block: &ThreadBlock, on_intent: Option<&ThreadAction>) -> Div {
    let palette = theme::palette();
    let mut body = v_flex().w_full().child(header(block, on_intent));
    if block.open {
        let face = ThreadFace {
            side_pane: false,
            id: block.id,
            thread: &block.thread,
            display: &block.view,
            on_intent,
        };
        body = body.children(hunk_rows(block)).children(face.comments());
    }
    body.bg(rgb(palette.surface))
}
