use std::sync::Arc;

use chrono::{DateTime, Utc};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderCommentKind, ProviderReviewComment};

use super::comment_body::{BodySegment, body_segments};
use super::times::local_label;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationComment {
    pub author: String,
    pub created_at: String,
    pub segments: Arc<[BodySegment]>,
}

pub fn conversation_comments(
    comments: Vec<ProviderReviewComment>,
) -> Result<Vec<ConversationComment>> {
    comments
        .into_iter()
        .filter(|comment| {
            comment.kind == Some(ProviderCommentKind::IssueComment)
                && !comment.body.trim().is_empty()
        })
        .map(|comment| {
            let created_at = DateTime::parse_from_rfc3339(&comment.created_at)
                .map_err(|error| Error::Validation {
                    reason: format!("{}: {error}", copy::REPO_PR_CONVERSATION_TIMESTAMP_INVALID),
                })?
                .with_timezone(&Utc);
            Ok(ConversationComment {
                author: comment.author.login,
                created_at: local_label(created_at),
                segments: body_segments(&comment.body).into(),
            })
        })
        .collect()
}
