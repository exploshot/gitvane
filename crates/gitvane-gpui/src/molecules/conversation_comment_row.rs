use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use crate::atoms::{avatar, meta_text};
use crate::element_ids::repo_pr_conversation_comment_id;
use crate::model::{ConversationComment, initials};
use crate::molecules::plain_comment_body;
use crate::theme;
use gpui_base::{h_flex, v_flex};

pub fn conversation_comment_row(index: usize, comment: &ConversationComment) -> Div {
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .items_center()
                .gap(px(theme::INLINE_GROUP_GAP_PX))
                .child(avatar(initials(&comment.author), theme::AVATAR_GRAPH_PX))
                .child(div().truncate().child(SharedString::from(comment.author.clone())))
                .child(meta_text(comment.created_at.clone())),
        )
        .child(plain_comment_body(repo_pr_conversation_comment_id(index), &comment.body))
}
