use shared_types::CiCheckAttempt;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FIRST_PR: u64 = 7;
const REUSED_BRANCH_PR: u64 = 8;

fn attempt(id: &str, conclusion: &str, completed: i64) -> CiCheckAttempt {
    CiCheckAttempt {
        id: id.to_owned(),
        name: "build".to_owned(),
        head_oid: HEAD.to_owned(),
        conclusion: Some(conclusion.to_owned()),
        started_at_seconds: Some(completed - 10),
        completed_at_seconds: Some(completed),
        attempt: None,
        workflow: None,
    }
}

#[test]
fn reused_branch_does_not_merge_prior_pull_request_checks() {
    let database = store::open_in_memory().expect("cache");
    let previous = vec![attempt("old-failure", "failure", 20)];
    let current = vec![attempt("new-success", "success", 40)];
    assert_eq!(previous.len(), 1);
    assert_eq!(current.len(), 1);
    store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "feature",
        FIRST_PR,
        &[HEAD.to_owned()],
        &previous,
    )
    .expect("previous PR");
    let current_history = store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "feature",
        REUSED_BRANCH_PR,
        &[HEAD.to_owned()],
        &current,
    )
    .expect("current PR");
    assert_eq!(current_history, current);
    let previous_history = store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "feature",
        FIRST_PR,
        &[HEAD.to_owned()],
        &[],
    )
    .expect("previous history");
    assert_eq!(previous_history, previous);
}
