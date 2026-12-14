use shared_types::provider::ProviderCommentPage;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationComment {
    pub author: String,
    pub created_at: String,
    pub body: String,
}

pub fn conversation_comments(page: ProviderCommentPage) -> Vec<ConversationComment> {
    page.items
        .into_iter()
        .filter(|comment| comment.path.is_none() && !comment.body.trim().is_empty())
        .map(|comment| ConversationComment {
            author: comment.author.login,
            created_at: comment.created_at,
            body: comment.body,
        })
        .collect()
}
