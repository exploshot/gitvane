use gpui::Div;
use gpui::prelude::*;

use crate::element_ids::repo_pr_conversation_comment_id;
use crate::model::ConversationComment;
use crate::molecules::{CommentCard, CommentTime, comment_card};
use crate::organisms::comment_body;

pub fn conversation_comment_row(index: usize, comment: &ConversationComment) -> Div {
    comment_card(CommentCard {
        id: repo_pr_conversation_comment_id(index).into(),
        author: Some(comment.author.clone().into()),
        time: Some(CommentTime::Label(comment.created_at.clone().into())),
        body: comment_body(repo_pr_conversation_comment_id(index), &comment.segments)
            .into_any_element(),
        fold: None,
    })
}
