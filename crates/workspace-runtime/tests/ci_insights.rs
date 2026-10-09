use shared_types::{CiCheckAttempt, CiInsights, CiInsightsUnavailableReason};
use workspace_runtime::ci_insights::analyze;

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
