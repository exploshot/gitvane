use shared_types::{CiCheckAttempt, CiInsights};
use workspace_runtime::ci_insights::{analyze, observe};

const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn run(id: &str, head: &str, result: &str, start: i64, finish: i64) -> CiCheckAttempt {
    CiCheckAttempt {
        id: id.to_owned(),
        name: "build".to_owned(),
        head_oid: head.to_owned(),
        conclusion: Some(result.to_owned()),
        started_at_seconds: Some(start),
        completed_at_seconds: Some(finish),
        attempt: None,
        workflow: None,
    }
}

#[test]
fn rerun_failure_then_success_on_same_head_counts_as_flaky() {
    let attempts = vec![
        run("a1", HEAD_A, "failure", 10, 20),
        run("a2", HEAD_A, "success", 30, 50),
        run("b1", HEAD_B, "success", 60, 90),
    ];
    assert_eq!(attempts.len(), 3);
    let report = analyze("remote-1", "main", &attempts).expect("analyze fixture");
    let CiInsights::Ready(report) = report else { panic!("expected ready report") };
    assert_eq!(report.checks.len(), 1);
    assert_eq!(report.checks[0].observed_heads, 2);
    assert_eq!(report.checks[0].flaky_heads, 1);
    assert_eq!(report.checks[0].flake_rate_percent, Some(50));
    assert_eq!(report.checks[0].duration_trend.len(), 3);
    assert_eq!(report.slowest_jobs.len(), 3);
    assert_eq!(report.slowest_jobs[0].duration_seconds, 30);
}

#[test]
fn force_push_prunes_removed_heads_from_cache_and_trends() {
    const REPOSITORY: &str = "remote-1";
    const BRANCH: &str = "topic";
    const NUMBER: u64 = 17;
    let database = store::open_in_memory().expect("cache");
    let before = vec![
        run("old-failure", HEAD_A, "failure", 10, 20),
        run("old-success", HEAD_A, "success", 30, 50),
        run("current", HEAD_B, "success", 60, 70),
    ];
    assert_eq!(before.len(), 3);
    let first_heads = vec![HEAD_A.to_owned(), HEAD_B.to_owned()];
    assert_eq!(first_heads.len(), 2);
    let first = observe(&database, REPOSITORY, BRANCH, NUMBER, &first_heads, &before)
        .expect("initial observation");
    assert!(matches!(first, CiInsights::Ready(_)));

    let current_heads = vec![HEAD_B.to_owned()];
    assert_eq!(current_heads.len(), 1);
    let current = vec![before[2].clone()];
    assert_eq!(current.len(), 1);
    let report = observe(&database, REPOSITORY, BRANCH, NUMBER, &current_heads, &current)
        .expect("force-push observation");
    let CiInsights::Ready(report) = report else { panic!("expected ready report") };
    assert_eq!(report.observed_attempts, 1);
    assert_eq!(report.checks.len(), 1);
    assert_eq!(report.checks[0].observed_heads, 1);
    assert_eq!(report.checks[0].flaky_heads, 0);
    assert_eq!(report.checks[0].flake_rate_percent, Some(0));
    assert_eq!(report.checks[0].duration_trend.len(), 1);
    assert_eq!(report.checks[0].duration_trend[0].head_oid, HEAD_B);
    assert_eq!(report.slowest_jobs.len(), 1);
    assert_eq!(report.slowest_jobs[0].head_oid, HEAD_B);
    let cached =
        store::merge_ci_check_attempts(&database, REPOSITORY, BRANCH, NUMBER, &first_heads, &[])
            .expect("pruned cache");
    assert_eq!(cached.len(), 1);
    assert_eq!(cached[0].head_oid, HEAD_B);
}
