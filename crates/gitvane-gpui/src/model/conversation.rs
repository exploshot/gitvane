use chrono::{DateTime, Utc};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderCommentKind, ProviderCommentPage};

use super::times::local_label;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationComment {
    pub author: String,
    pub created_at: String,
    pub body: String,
}

pub fn conversation_comments(page: ProviderCommentPage) -> Result<Vec<ConversationComment>> {
    page.items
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
                body: comment.body,
            })
        })
        .collect()
}
