use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, IconName, action_click, badge, diff_line, icon, meta_text, pressable,
};
use crate::copy;
use crate::element_ids::{diff_thread_body_id, diff_thread_full_id, diff_thread_id};
use crate::model::{Emphasis, ReviewThreadState, ThreadBlock, ThreadSlot, hunk_tail};
use crate::molecules::comment_body;
use crate::theme;
use gpui_base::{h_flex, v_flex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadIntent {
    Toggle(usize),
    ShowFull(usize),
}

pub type ThreadAction = ActionHandler<ThreadIntent>;

fn row() -> Div {
    h_flex().h(px(theme::DIFF_ROW_HEIGHT_PX)).items_center().gap_2().px_2()
}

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

fn state_tone(state: ReviewThreadState) -> BadgeTone {
    match state {
        ReviewThreadState::Resolved => BadgeTone::Success,
        ReviewThreadState::Outdated => BadgeTone::Warning,
        ReviewThreadState::Unresolved | ReviewThreadState::Conversation => BadgeTone::Neutral,
    }
}

fn header(block: &ThreadBlock, on_intent: Option<&ThreadAction>) -> Div {
    let palette = theme::palette();
    let thread = &block.thread;
    let slot = thread.anchor.as_ref().map(|anchor| anchor.slot);
    let range = match slot {
        Some(ThreadSlot::Line { first, line, .. }) if first < line => {
            Some(copy::diff_thread_range(first, line))
        }
        _ => None,
    };
    let file_level = matches!(slot, Some(ThreadSlot::File)).then_some(copy::DIFF_THREAD_FILE_LEVEL);
    let replies = thread
        .comments
        .len()
        .checked_sub(1)
        .filter(|count| *count > 0)
        .map(copy::diff_thread_replies);
    let author = thread.comments.first().map(|comment| comment.author.clone());
    let summary = row()
        .child(icon(IconName::MessageSquare, palette.text_muted))
        .child(meta_text(thread.location.clone()))
        .children(file_level.map(meta_text))
        .children(range.map(meta_text))
        .children(author.map(meta_text))
        .child(badge(copy::thread_state_title(thread.state), state_tone(thread.state)))
        .children(replies.map(meta_text))
        .children(
            (thread.outdated && thread.state != ReviewThreadState::Outdated)
                .then(|| badge(copy::REVIEW_THREADS_OUTDATED, BadgeTone::Warning)),
        );
    let full = (block.open && block.truncated)
        .then(|| row().child(meta_text(copy::DIFF_THREAD_SHOW_FULL)));
    h_flex()
        .bg(rgb(palette.surface_raised))
        .border_y_1()
        .border_color(rgb(palette.border))
        .child(clickable(
            summary,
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
        body = body.children(hunk_rows(block));
        for (index, comment) in block.thread.comments.iter().enumerate() {
            body = body
                .child(
                    row()
                        .child(meta_text(comment.author.clone()))
                        .child(meta_text(comment.created_at.clone())),
                )
                .child(
                    div().px_2().pl(px(theme::INLINE_THREAD_INDENT_PX)).child(comment_body(
                        diff_thread_body_id(block.id, index),
                        &comment.segments,
                    )),
                );
        }
    }
    body.bg(rgb(palette.surface))
}
