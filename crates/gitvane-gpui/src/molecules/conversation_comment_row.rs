use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, SharedString, div, px};

use crate::atoms::{ClickHandler, TooltipExt, avatar, meta_text, text_action};
use crate::copy;
use crate::element_ids::repo_pr_conversation_comment_id;
use crate::model::times::{absolute_label, relative_short};
use crate::model::{ConversationComment, initials, times};
use crate::molecules::comment_body;
use crate::theme;
use gpui_base::{h_flex, v_flex};

pub enum CommentTime {
    Label(SharedString),
    Millis { created_at_millis: i64, now: i64 },
}

pub struct CommentFold {
    pub long: bool,
    pub folded: bool,
    pub on_toggle: ClickHandler,
}

pub struct CommentCard {
    pub id: ElementId,
    pub author: SharedString,
    pub time: Option<CommentTime>,
    pub body: AnyElement,
    pub fold: Option<CommentFold>,
}

pub fn comment_card(card: CommentCard) -> Div {
    let CommentCard { id, author, time, body, fold } = card;
    let time_label = time.map(|time| match time {
        CommentTime::Label(label) => meta_text(label).into_any_element(),
        CommentTime::Millis { created_at_millis, now } => {
            let seconds = created_at_millis / times::MILLIS_PER_SECOND;
            let label = meta_text(relative_short(seconds, now)).id((id.clone(), "time"));
            match absolute_label(created_at_millis) {
                Some(exact) => label.hint(exact),
                None => label,
            }
            .into_any_element()
        }
    });
    let (long, folded, on_toggle) = match fold {
        Some(fold) => (fold.long, fold.folded, Some(fold.on_toggle)),
        None => (false, false, None),
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .items_center()
                .gap(px(theme::INLINE_GROUP_GAP_PX))
                .child(avatar(initials(&author), theme::AVATAR_GRAPH_PX))
                .child(div().truncate().child(author))
                .children(time_label),
        )
        .child(
            div()
                .when(long && folded, |el| {
                    el.max_h(px(theme::COMMENT_CARD_FOLD_HEIGHT_PX)).overflow_hidden()
                })
                .child(body),
        )
        .children(long.then(|| {
            text_action(
                (id, "fold"),
                if folded { copy::ISSUE_COMMENT_SHOW_WHOLE } else { copy::ISSUE_COMMENT_SHOW_LESS },
                on_toggle,
            )
        }))
}

pub fn conversation_comment_row(index: usize, comment: &ConversationComment) -> Div {
    comment_card(CommentCard {
        id: repo_pr_conversation_comment_id(index).into(),
        author: comment.author.clone().into(),
        time: Some(CommentTime::Label(comment.created_at.clone().into())),
        body: comment_body(repo_pr_conversation_comment_id(index), &comment.segments)
            .into_any_element(),
        fold: None,
    })
}
