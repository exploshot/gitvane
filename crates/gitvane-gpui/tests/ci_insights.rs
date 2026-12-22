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

#[test]
fn oversized_log_sgr_does_not_apply_a_valid_prefix() {
    use gitvane_gpui::model::ParsedCheckLog;
    use shared_types::provider::ProviderJobLogLine;
    let sequence = format!("\x1b[{}mplain", ["1"; 33].join(";"));
    let parsed = ParsedCheckLog::parse(&[ProviderJobLogLine { number: 1, text: sequence }]);
    assert_eq!(parsed.lines().len(), 1);
    let spans = &parsed.lines()[0].spans;
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].text.as_ref(), "plain");
    assert!(!spans[0].bold);
    assert_eq!(spans[0].tone, None);
}

#[test]
fn oversized_log_sgr_preserves_the_preceding_style() {
    use gitvane_gpui::model::{CheckLogTone, ParsedCheckLog};
    use shared_types::provider::ProviderJobLogLine;
    let sequence = format!("\x1b[1;31mbefore\x1b[{}mafter", ["0"; 33].join(";"));
    let parsed = ParsedCheckLog::parse(&[ProviderJobLogLine { number: 1, text: sequence }]);
    assert_eq!(parsed.lines().len(), 1);
    let spans = &parsed.lines()[0].spans;
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[1].text.as_ref(), "after");
    assert!(spans[1].bold);
    assert_eq!(spans[1].tone, Some(CheckLogTone::Red));
}

#[test]
fn check_log_find_counter_marks_truncated_results_and_clears_the_mark() {
    use gitvane_gpui::model::CheckLog;
    use shared_types::provider::{ProviderJobLog, ProviderJobLogLine, ProviderJobLogSearchHit};
    let mut log = CheckLog::new("job".into(), false);
    log.apply(
        Some("hit".into()),
        ProviderJobLog {
            check_id: "job".into(),
            lines: vec![ProviderJobLogLine { number: 1, text: "hit".into() }],
            truncated: false,
            byte_length: 3,
            ansi_stripped: false,
            search_hits: vec![ProviderJobLogSearchHit { line: 1, column: 1 }],
            search_hits_truncated: true,
        },
    );
    assert_eq!(log.hit_count(), 1);
    assert_eq!(log.find_counter(), "1+ results");
    log.step(true);
    assert_eq!(log.find_counter(), "1 of 1+");
    log.clear_find();
    assert_eq!(log.find_counter(), "0 results");
}
