use shared_types::{CiCheckAttempt, CiInsights, CiInsightsUnavailableReason};
use workspace_runtime::ci_insights::{analyze, observe};

const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PR_4350_HEAD: &str = "059daf86343d0f1c00f14ea7776cd476959299b8";
const SBOM_SCAN_STARTED_AT: i64 = 1_791_908_272;
const SBOM_SCAN_COMPLETED_AT: i64 = 1_791_908_264;

fn skipped_sbom_scan() -> CiCheckAttempt {
    CiCheckAttempt {
        id: "115407063631".to_owned(),
        name: "sbom-scan".to_owned(),
        head_oid: PR_4350_HEAD.to_owned(),
        conclusion: Some("skipped".to_owned()),
        started_at_seconds: Some(SBOM_SCAN_STARTED_AT),
        completed_at_seconds: Some(SBOM_SCAN_COMPLETED_AT),
        attempt: None,
        workflow: None,
    }
}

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
fn success_before_failure_does_not_count_as_flaky() {
    let attempts = vec![run("a1", HEAD_A, "success", 10, 20), run("a2", HEAD_A, "failure", 30, 40)];
    assert_eq!(attempts.len(), 2);
    let report = analyze("remote-1", "main", &attempts).expect("analyze fixture");
    let CiInsights::Ready(report) = report else { panic!("expected ready report") };
    assert_eq!(report.checks.len(), 1);
    assert_eq!(report.checks[0].flaky_heads, 0);
}

#[test]
fn non_terminal_heads_have_unknown_flake_rate() {
    let attempts = vec![run("a1", HEAD_A, "skipped", 10, 20)];
    assert_eq!(attempts.len(), 1);
    let report = analyze("remote-1", "main", &attempts).expect("analyze fixture");
    let CiInsights::Ready(report) = report else { panic!("expected ready report") };
    assert_eq!(report.checks.len(), 1);
    assert_eq!(report.checks[0].observed_heads, 0);
    assert_eq!(report.checks[0].flake_rate_percent, None);
}

#[test]
fn github_skipped_check_with_reversed_timestamps_has_no_duration() {
    let attempts = vec![skipped_sbom_scan()];
    assert_eq!(attempts.len(), 1);
    let report = analyze("remote-1", "main", &attempts).expect("analyze skipped check");
    let CiInsights::Ready(report) = report else { panic!("expected ready report") };
    assert_eq!(report.observed_attempts, 1);
    assert_eq!(report.checks.len(), 1);
    assert_eq!(report.checks[0].observed_heads, 0);
    assert!(report.checks[0].duration_trend.is_empty());
    assert!(report.slowest_jobs.is_empty());
}

#[test]
fn executed_check_with_reversed_timestamps_has_no_duration() {
    let mut invalid = skipped_sbom_scan();
    invalid.conclusion = Some("success".to_owned());
    let attempts = vec![invalid];
    assert_eq!(attempts.len(), 1);
    let CiInsights::Ready(report) = analyze("remote-1", "main", &attempts).expect("analyze") else {
        panic!("expected ready report")
    };
    assert!(report.checks[0].duration_trend.is_empty());
}

#[test]
fn empty_history_is_typed_unavailable() {
    let attempts = Vec::new();
    assert_eq!(attempts.len(), 0);
    assert_eq!(
        analyze("remote-1", "main", &attempts).expect("analyze empty"),
        CiInsights::Unavailable { reason: CiInsightsUnavailableReason::NoCheckHistory }
    );
}

#[test]
fn terminal_attempt_without_completion_time_is_unavailable() {
    let mut attempts = vec![run("a1", HEAD_A, "failure", 10, 20)];
    assert_eq!(attempts.len(), 1);
    attempts[0].completed_at_seconds = None;
    assert_eq!(
        analyze("remote-1", "main", &attempts).expect("analyze incomplete"),
        CiInsights::Unavailable { reason: CiInsightsUnavailableReason::HistoryIncomplete }
    );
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
        store::get_ci_check_attempts(&database, REPOSITORY, BRANCH, NUMBER).expect("pruned cache");
    assert_eq!(cached.len(), 1);
    assert_eq!(cached[0].head_oid, HEAD_B);
}

#[test]
fn unavailable_current_history_still_prunes_removed_heads() {
    const REPOSITORY: &str = "remote-1";
    const BRANCH: &str = "topic";
    const NUMBER: u64 = 17;
    let database = store::open_in_memory().expect("cache");
    let old = vec![run("old", HEAD_A, "success", 10, 20)];
    assert_eq!(old.len(), 1);
    let old_heads = vec![HEAD_A.to_owned()];
    assert_eq!(old_heads.len(), 1);
    observe(&database, REPOSITORY, BRANCH, NUMBER, &old_heads, &old).expect("initial observation");
    let before = store::get_ci_check_attempts(&database, REPOSITORY, BRANCH, NUMBER)
        .expect("previous cache");
    assert_eq!(before.len(), 1);

    let current_heads = vec![HEAD_B.to_owned()];
    assert_eq!(current_heads.len(), 1);
    let current = Vec::new();
    let report = observe(&database, REPOSITORY, BRANCH, NUMBER, &current_heads, &current)
        .expect("no current checks");
    assert_eq!(
        report,
        CiInsights::Unavailable { reason: CiInsightsUnavailableReason::NoCheckHistory }
    );
    let cached =
        store::get_ci_check_attempts(&database, REPOSITORY, BRANCH, NUMBER).expect("pruned cache");
    assert_eq!(cached.len(), 0);
}
