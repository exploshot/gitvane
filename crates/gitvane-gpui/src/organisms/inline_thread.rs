use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::{ActionHandler, LineFlow, LineLayers, decorated_diff_line, meta_text};
use crate::copy;
use crate::element_ids::{diff_thread_full_id, diff_thread_id, diff_ticket_id};
use crate::model::{CommentPromptKind, CommentRef, ThreadBlock, hunk_tail};
use crate::molecules::TicketLinks;
use crate::organisms::thread_comment::{ThreadFace, intent_button, row, thread_header};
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
    ApplySuggestion(CommentRef),
    Ask(CommentRef, CommentPromptKind),
    Dismiss,
    DismissReview(CommentRef),
    Delete(CommentRef),
    Minimize(CommentRef, ProviderMinimizeClassifier),
    SendToAgent(CommentRef),
    OpenAgentThread(CommentRef),
}

pub type ThreadAction = ActionHandler<ThreadIntent>;

fn header(block: &ThreadBlock, on_intent: Option<&ThreadAction>) -> Div {
    let palette = theme::palette();
    let full = (block.open && block.truncated)
        .then(|| row().child(meta_text(copy::DIFF_THREAD_SHOW_FULL)));
    h_flex()
        .bg(rgb(palette.surface_raised))
        .border_y_1()
        .border_color(rgb(palette.border))
        .child(intent_button(
            thread_header(&block.thread),
            diff_thread_id(block.id),
            ThreadIntent::Toggle(block.id),
            on_intent,
        ))
        .children(full.map(|full| {
            intent_button(
                full,
                diff_thread_full_id(block.id),
                ThreadIntent::ShowFull(block.id),
                on_intent,
            )
        }))
}

fn hunk_rows(block: &ThreadBlock, tickets: Option<TicketLinks>) -> Vec<Div> {
    let thread = &block.thread;
    thread
        .hunk
        .as_deref()
        .filter(|_| block.grouped)
        .into_iter()
        .flat_map(|lines| hunk_tail(lines).iter().zip(hunk_tail(&thread.hunk_emphases)))
        .map(|(line, emphasis)| {
            let wrap = tickets.and_then(|tickets| {
                let id = || diff_ticket_id(block.id, line.old_lineno, line.new_lineno);
                tickets.comment_wrap(id, &line.text, emphasis)
            });
            div().h(px(theme::sized(theme::ROW_H_DENSE_PX))).flex().child(decorated_diff_line(
                &[line.old_lineno, line.new_lineno],
                Some(line.origin),
                false,
                line.text.clone(),
                emphasis,
                LineLayers { tokens: None, wrap },
                LineFlow::default(),
            ))
        })
        .collect()
}

pub fn inline_thread(
    block: &ThreadBlock,
    on_intent: Option<&ThreadAction>,
    tickets: Option<TicketLinks>,
) -> Div {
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
        body = body.children(hunk_rows(block, tickets)).children(face.comments());
    }
    body.bg(rgb(palette.surface))
}
