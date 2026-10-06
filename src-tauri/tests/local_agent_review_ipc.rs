use ngg::error::{IpcError, IpcErrorCode};
use ngg::local_agent_review_commands::classify_local_agent_review_admission;
use shared_errors::Error;
use shared_types::local_agent_review::LocalAgentReviewAvailability;

#[test]
fn admission_preserves_distinct_unavailable_states_and_unrelated_errors() {
    let repository = IpcError::from(Error::RepositoryNotFound { path: "/missing".into() });
    let worktree = IpcError::from(Error::WorktreeNotAWorkingTree {
        worktree_path: "/missing-worktree".to_owned(),
    });
    let unrelated = IpcError::from(Error::Validation { reason: "invalid input".to_owned() });
    assert!(matches!(
        classify_local_agent_review_admission(repository),
        Ok(LocalAgentReviewAvailability::RepositoryUnavailable)
    ));
    assert!(matches!(
        classify_local_agent_review_admission(worktree),
        Ok(LocalAgentReviewAvailability::WorktreeUnavailable)
    ));
    let error = classify_local_agent_review_admission(unrelated).expect_err("unrelated failure");
    assert_eq!(error.code, IpcErrorCode::Validation);
}
