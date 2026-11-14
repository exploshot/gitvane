use gitvane_gpui::copy;
use gitvane_gpui::model::{CiInsightsBody, CiReadyView, ci_attempts, ci_percent, ci_seconds};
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
            },
            CiCheckTrend {
                name: "lint".to_owned(),
                observed_heads: 0,
                flaky_heads: 0,
                flake_rate_percent: None,
                duration_trend: Vec::new(),
            },
        ],
        slowest_jobs: vec![CiSlowJob {
            name: "build".to_owned(),
            head_oid: "abc".to_owned(),
            duration_seconds: SLOW_SECONDS,
        }],
    }
}

fn ready(source: &CiInsightsReport) -> CiReadyView {
    match CiInsightsBody::from_insights(&CiInsights::Ready(source.clone())) {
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
    assert_eq!(view.slowest.len(), source.slowest_jobs.len());
    assert_eq!(view.sample, ci_attempts(OBSERVED_ATTEMPTS, BRANCH));
    assert_eq!(view.checks[0].flake_rate, ci_percent(FLAKE_PERCENT));
    assert_eq!(view.checks[0].observed_heads, "4");
    assert_eq!(view.slowest[0].duration, ci_seconds(SLOW_SECONDS));
}

#[test]
fn trend_lists_every_run_with_time_and_seconds() {
    let view = ready(&report());
    let durations: Vec<&str> =
        view.checks[0].trend.iter().map(|point| point.duration.as_str()).collect();
    assert_eq!(durations, vec![ci_seconds(FAST_SECONDS), ci_seconds(SLOW_SECONDS)]);
    assert!(view.checks[0].trend.iter().all(|point| !point.completed_at.is_empty()));
}

#[test]
fn a_check_without_samples_has_no_trend_and_an_unknown_rate() {
    let view = ready(&report());
    assert_eq!(view.checks[1].flake_rate, copy::CI_FLAKE_RATE_UNKNOWN);
    assert!(view.checks[1].trend.is_empty());
}
