use gitvane_gpui::copy;
use gitvane_gpui::model::{CiCard, CiInsightsBody, ci_percent, ci_seconds};
use shared_types::{CiCheckTrend, CiDurationPoint, CiInsights, CiInsightsReport, CiSlowJob};

const BRANCH: &str = "feature";
const OBSERVED_ATTEMPTS: u32 = 9;
const SLOW_SECONDS: u64 = 40;
const FAST_SECONDS: u64 = 10;
const FLAKE_PERCENT: u32 = 25;

fn point(seconds: u64) -> CiDurationPoint {
    CiDurationPoint {
        head_oid: "abc".to_owned(),
        completed_at_seconds: 1,
        duration_seconds: seconds,
        conclusion: None,
        attempt: None,
    }
}

fn report() -> CiInsightsReport {
    CiInsightsReport {
        repository_id: "remote".to_owned(),
        branch: BRANCH.to_owned(),
        observed_attempts: OBSERVED_ATTEMPTS,
        checks: vec![
            CiCheckTrend {
                name: "build".to_owned(),
                observed_heads: 4,
                flaky_heads: 1,
                flake_rate_percent: Some(FLAKE_PERCENT),
                duration_trend: vec![point(FAST_SECONDS), point(SLOW_SECONDS)],
                head_durations: Vec::new(),
                check_id: None,
                workflow: None,
            },
            CiCheckTrend {
                name: "lint".to_owned(),
                observed_heads: 0,
                flaky_heads: 0,
                flake_rate_percent: None,
                duration_trend: Vec::new(),
                head_durations: Vec::new(),
                check_id: None,
                workflow: None,
            },
        ],
        diagnostics: Vec::new(),
        slowest_jobs: vec![CiSlowJob {
            name: "build".to_owned(),
            head_oid: "abc".to_owned(),
            duration_seconds: SLOW_SECONDS,
        }],
    }
}

fn ready(source: &CiInsightsReport) -> CiCard {
    match CiInsightsBody::from_insights(&CiInsights::Ready(source.clone())).expect("ci body") {
        CiInsightsBody::Ready(view) => view,
        other => panic!("expected a ready body, got {other:?}"),
    }
}

#[test]
fn ready_report_renders_one_row_per_check_and_slow_job() {
    let source = report();
    let view = ready(&source);
    assert!(!source.checks.is_empty() && !source.slowest_jobs.is_empty());
    assert_eq!(view.checks.len(), source.checks.len());
    assert!(view.runs.ends_with(BRANCH));
    assert_eq!(
        view.checks[0].flaky,
        Some(format!("{}{}", ci_percent(FLAKE_PERCENT), copy::CI_FLAKY_SUFFIX))
    );
}

#[test]
fn latest_duration_is_the_last_run() {
    let source = report();
    let view = ready(&source);
    assert!(!source.checks[0].duration_trend.is_empty());
    let runs = view.checks[0].runs.last();
    assert_eq!(runs.map(|run| run.duration.clone()), Some(ci_seconds(SLOW_SECONDS)));
}

#[test]
fn a_check_without_samples_has_no_trend_and_no_flaky_label() {
    let view = ready(&report());
    assert_eq!(view.checks[1].flaky, None);
    assert!(view.checks[1].runs.is_empty());
}

#[test]
fn ci_body_borrows_a_report_that_remains_available_to_the_job() {
    let insights = CiInsights::Ready(report());
    let build: fn(&CiInsights) -> shared_errors::Result<CiInsightsBody> =
        CiInsightsBody::from_insights;
    assert!(matches!(build(&insights).expect("ci body"), CiInsightsBody::Ready(_)));
    let CiInsights::Ready(source) = &insights else { panic!("ready report") };
    assert!(!source.checks.is_empty());
    assert_eq!(ready(source).checks.len(), source.checks.len());
}
