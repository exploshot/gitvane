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
fn merges_reruns_and_keeps_repository_branches_isolated() {
    let database = store::open_in_memory().expect("cache");
    let first = vec![attempt("failed", "failure", 20)];
    let second = vec![attempt("passed", "success", 40)];
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "main",
        FIRST_PR,
        &[HEAD.to_owned()],
        &first,
    )
    .expect("first");
    store::merge_ci_check_attempts(
        &database,
        "repository-a",
        "main",
        FIRST_PR,
        &[HEAD.to_owned()],
        &second,
    )
    .expect("second");
    let main =
        store::get_ci_check_attempts(&database, "repository-a", "main", FIRST_PR).expect("main");
    assert_eq!(main.len(), 2);
    assert_eq!(main[0].id, "failed");
    assert_eq!(main[1].id, "passed");
    let other = store::get_ci_check_attempts(&database, "repository-a", "feature", FIRST_PR)
        .expect("other");
    assert_eq!(other.len(), 0);
    let other =
        store::get_ci_check_attempts(&database, "repository-b", "main", FIRST_PR).expect("other");
    assert_eq!(other.len(), 0);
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
    let previous_history =
        store::get_ci_check_attempts(&database, "repository-a", "feature", FIRST_PR)
            .expect("previous history");
    assert_eq!(previous_history, previous);
}
