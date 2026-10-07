use super::{complete_bound_review, prepare_bound_review};
use shared_types::local_agent_review::{
    LocalAgentReviewAvailability, LocalAgentReviewOutcome, StartLocalAgentReviewRequest,
};
use workspace_runtime::repository_scope::RepositoryAdmission;

const REVIEW_ID: &str = "missing-review";
const REVISION_OID: &str = "0000000000000000000000000000000000000000";
const CHECKOUT_NAME: &str = "checkout";
const PARKED_NAME: &str = "parked-checkout";
const OPERATION_FAILURE: &str = "invalid review result";

fn admitted_repository() -> (tempfile::TempDir, RepositoryAdmission) {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join(CHECKOUT_NAME);
    git2::Repository::init(&checkout).expect("repository");
    let local = crate::target::Local::open(
        checkout.clone(),
        checkout.clone(),
        checkout.clone(),
        false,
        false,
        None,
    )
    .expect("local target");
    let scope = local.scope();
    let admission = scope.admit(local.path()).expect("admission");
    scope.validate_repository_admission(&admission).expect("valid admission");
    (root, admission)
}

fn admission_after_repository_loss() -> (tempfile::TempDir, RepositoryAdmission) {
    let (root, admission) = admitted_repository();
    std::fs::rename(admission.canonical(), root.path().join(PARKED_NAME))
        .expect("remove admitted checkout");
    (root, admission)
}

#[tokio::test]
async fn preparation_binding_reports_repository_loss_after_admission() {
    let (_root, admission) = admission_after_repository_loss();
    let request = StartLocalAgentReviewRequest {
        repository_path: admission.canonical().to_str().expect("repository path").to_owned(),
        local_pull_request_id: shared_types::LocalPullRequestId::new(REVIEW_ID),
        expected_revision_oid: shared_types::LocalPullRequestRevisionOid::new(REVISION_OID),
    };
    let outcome = prepare_bound_review(&admission, request).expect("typed preparation result");
    assert!(matches!(outcome, Err(LocalAgentReviewAvailability::RepositoryUnavailable)));
}

#[tokio::test]
async fn completion_binding_reports_repository_loss_after_admission() {
    let (_root, admission) = admission_after_repository_loss();
    let outcome = complete_bound_review(&admission, || {
        panic!("completion must not run after repository loss")
    })
    .expect("typed completion result");
    assert!(matches!(
        outcome,
        LocalAgentReviewOutcome::Unavailable(LocalAgentReviewAvailability::RepositoryUnavailable)
    ));
}

#[tokio::test]
async fn completion_binding_preserves_operation_failure() {
    let (_root, admission) = admitted_repository();
    let result = complete_bound_review(&admission, || {
        Err(shared_errors::Error::Validation { reason: OPERATION_FAILURE.to_owned() })
    });
    assert!(matches!(
        result,
        Err(crate::reply::Failure::Local(shared_errors::Error::Validation { reason }))
            if reason == OPERATION_FAILURE
    ));
}
