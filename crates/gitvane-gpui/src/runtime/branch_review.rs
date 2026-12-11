use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::stack_journal::block_on;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::branch_review::{BranchReview, BranchReviewSnapshot};

use super::{RepositoryRuntime, RuntimeFuture, run_on};
use crate::model::BranchReviewWrite;

const BRANCH_REVIEW_OPERATION: &str = "branch_review";

impl RepositoryRuntime {
    pub fn branch_review(
        &self,
        path: PathBuf,
        branch: String,
        write: Option<BranchReviewWrite>,
    ) -> RuntimeFuture<BranchReviewSnapshot> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            run_blocking(BRANCH_REVIEW_OPERATION, move || {
                block_on(async {
                    let admission = Arc::new(session.repository_scope().admit(&path)?);
                    let vault = Arc::new(providers::device_key_vault::KeychainKeyVault::new(
                        workspace_runtime::team_identity::LOCAL_DEVICE_ACCOUNT,
                    ));
                    let review = BranchReview::open(session.store(), vault, &admission, &branch)?;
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
                        Some(BranchReviewWrite::Verdict(verdict)) => {
                            review.set_verdict(verdict.into()).await?;
                        }
                    }
                    review.snapshot().await
                })
            })
            .await
        })
    }
}
