use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, div, px, rgb};

use crate::atoms::{BadgeTone, IconName, badge, diff_line, icon, meta_text, pressable};
use crate::copy;
use crate::element_ids::{diff_thread_body_id, diff_thread_id};
use crate::model::{Emphasis, ReviewThreadState, ThreadBlock, ThreadSlot, diff_text, hunk_tail};
use crate::molecules::comment_body;
use crate::theme;
use gpui_base::{h_flex, v_flex};

pub type ThreadAction = Rc<dyn Fn(usize, &mut App)>;

fn row() -> Div {
    h_flex().h(px(theme::DIFF_ROW_HEIGHT_PX)).items_center().gap_2().px_2()
}

fn header(block: &ThreadBlock, on_toggle: Option<&ThreadAction>) -> Div {
    let palette = theme::palette();
    let thread = &block.thread;
    let range = match thread.anchor.as_ref().map(|anchor| &anchor.slot) {
        Some(ThreadSlot::Line { start: Some(start), .. }) => thread
            .line
            .and_then(|line| u32::try_from(line).ok())
            .map(|end| SharedString::from(copy::diff_thread_range(*start, end))),
        _ => None,
    };
    let author = thread.comments.first().map(|comment| comment.author.clone());
    let content = row()
        .bg(rgb(palette.surface_raised))
        .border_y_1()
        .border_color(rgb(palette.border))
        .child(icon(IconName::MessageSquare, palette.text_muted))
        .child(meta_text(thread.location.clone()))
        .children(range.map(meta_text))
        .children(author.map(meta_text))
        .children(
            (thread.state == ReviewThreadState::Resolved)
                .then(|| badge(copy::REVIEW_THREADS_RESOLVED, BadgeTone::Success)),
        )
        .children(
            thread.outdated.then(|| badge(copy::REVIEW_THREADS_OUTDATED, BadgeTone::Warning)),
        );
    match on_toggle {
        Some(action) => {
            let action = Rc::clone(action);
            let id = block.id;
            div()
                .child(pressable(content, diff_thread_id(id), true, move |_, _, cx| action(id, cx)))
        }
        None => content,
    }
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
                SharedString::from(diff_text(&line.text).into_owned()),
                &emphasis,
            ))
        })
        .collect()
}

pub fn inline_thread(block: &ThreadBlock, on_toggle: Option<&ThreadAction>) -> Div {
    let palette = theme::palette();
    let mut body = v_flex().w_full().child(header(block, on_toggle));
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
