use shared_errors::Result;
use shared_types::{FeedbackDraft, FeedbackKind, FeedbackReceipt};

pub async fn kinds() -> Result<Vec<FeedbackKind>> {
    providers::feedback::feedback_kinds().await
}

pub async fn submit(draft: FeedbackDraft) -> Result<FeedbackReceipt> {
    providers::feedback::submit_feedback(draft).await
}
