use std::path::PathBuf;
use std::sync::Arc;

use workspace_runtime::branch_review::{BranchReview, BranchReviewSnapshot};

use super::{RepositoryRuntime, RuntimeFuture, run_on};
use crate::model::BranchReviewWrite;

impl RepositoryRuntime {
    pub fn branch_review(
        &self,
        path: PathBuf,
        branch: String,
        write: Option<BranchReviewWrite>,
    ) -> RuntimeFuture<BranchReviewSnapshot> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let admission = Arc::new(session.repository_scope().admit(&path)?);
            let review = BranchReview::open(session.store(), &admission, &branch)?;
            match write {
                None => {}
                Some(BranchReviewWrite::OpenThread { path, line, body }) => {
                    review.open_thread(&path, line, &body).await?;
                }
                Some(BranchReviewWrite::Reply { thread, body }) => {
                    review.reply(&thread, &body).await?;
                }
                Some(BranchReviewWrite::Resolve { thread, resolved }) => {
                    review.set_resolved(&thread, resolved).await?;
                }
                Some(BranchReviewWrite::Verdict(verdict)) => review.set_verdict(verdict).await?,
            }
            review.snapshot().await
        })
    }
}
