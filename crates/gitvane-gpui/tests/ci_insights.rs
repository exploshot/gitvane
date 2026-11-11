use gitvane_gpui::copy;
use gitvane_gpui::model::{CiBody, CiInsightsModel, CiTarget};
use shared_types::repository_insights::{
    CiCheckTrend, CiDurationPoint, CiInsights, CiInsightsReport, CiInsightsUnavailableReason,
    CiSlowJob,
};

const REASONS: [CiInsightsUnavailableReason; 5] = [
    CiInsightsUnavailableReason::RepositoryUnavailable,
    CiInsightsUnavailableReason::RemoteSession,
    CiInsightsUnavailableReason::ProviderUnavailable,
    CiInsightsUnavailableReason::NoCheckHistory,
    CiInsightsUnavailableReason::HistoryIncomplete,
];

fn target() -> CiTarget {
    CiTarget {
        connection_id: "connection".to_owned(),
        remote_id: "remote".to_owned(),
        full_path: "group/project".to_owned(),
        number: 7,
    }
}

fn point(seconds: u64) -> CiDurationPoint {
    CiDurationPoint {
        head_oid: "abc".to_owned(),
        completed_at_seconds: 1,
        duration_seconds: seconds,
    }
}

fn report() -> CiInsights {
    CiInsights::Ready(CiInsightsReport {
        repository_id: "remote".to_owned(),
        branch: "feature".to_owned(),
        observed_attempts: 9,
        checks: vec![
            CiCheckTrend {
                name: "build".to_owned(),
                observed_heads: 4,
                flaky_heads: 1,
                flake_rate_percent: Some(25),
                duration_trend: vec![point(10), point(40)],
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
            duration_seconds: 40,
        }],
    })
}

fn ready_of(model: &CiInsightsModel) -> gitvane_gpui::model::CiReadyView {
    match model.view().map(|view| view.body) {
        Some(CiBody::Ready(ready)) => ready,
        other => panic!("expected a ready body, got {other:?}"),
    }
}

#[test]
fn ready_report_renders_rates_trends_and_slowest_jobs() {
    let mut model = CiInsightsModel::default();
    let generation = model.open(target());
    assert!(model.apply(generation, report()));
    let ready = ready_of(&model);
    assert_eq!(ready.checks.len(), 2);
    assert_eq!(ready.attempts, "9 observed attempts");
    assert_eq!(ready.checks[0].flake_rate, "25%");
    assert_eq!(ready.checks[0].observed_heads, "4");
    let fractions: Vec<f32> = ready.checks[0].trend.iter().map(|bar| bar.fraction).collect();
    assert_eq!(fractions, vec![0.25, 1.0]);
    assert_eq!(ready.checks[1].flake_rate, copy::CI_NOT_ENOUGH_DATA);
    assert!(ready.checks[1].trend.is_empty());
    assert_eq!(ready.slowest.len(), 1);
    assert_eq!(ready.slowest[0].duration, "40s");
}

#[test]
fn every_unavailable_reason_has_its_own_notice() {
    let mut notices = Vec::new();
    for reason in REASONS {
        let mut model = CiInsightsModel::default();
        let generation = model.open(target());
        assert!(model.apply(generation, CiInsights::Unavailable { reason }));
        match model.view().map(|view| view.body) {
            Some(CiBody::Notice(line)) => notices.push(line),
            other => panic!("expected a notice, got {other:?}"),
        }
    }
    assert_eq!(notices.len(), REASONS.len());
    notices.sort_unstable();
    notices.dedup();
    assert_eq!(notices.len(), REASONS.len());
}

#[test]
fn loading_has_no_body_and_a_stale_generation_is_ignored() {
    let mut model = CiInsightsModel::default();
    assert!(model.view().is_none());
    assert!(model.refresh().is_none());
    let first = model.open(target());
    let view = model.view().expect("open panel");
    assert!(view.loading);
    assert_eq!(view.body, CiBody::Waiting);
    assert_eq!(view.subtitle, "group/project #7");
    let (second, refreshed) = model.refresh().expect("refresh");
    assert_eq!(refreshed, target());
    assert!(second > first);
    assert!(!model.apply(first, report()));
    assert!(model.is_loading());
    assert!(model.apply(second, report()));
    assert!(!model.is_loading());
}

#[test]
fn failure_and_close_drop_the_panel() {
    let mut model = CiInsightsModel::default();
    let first = model.open(target());
    assert!(model.fail(first));
    assert!(!model.is_open());
    let second = model.open(target());
    model.close();
    assert!(!model.fail(second));
    assert!(model.view().is_none());
}
