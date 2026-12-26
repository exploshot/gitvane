use gitvane_gpui::copy;
use gitvane_gpui::messages::MessageSeverity;
use gitvane_gpui::model::{CommandKind, CommandReport, CommandsModel, GraphHeat};
use shared_types::repository_insights::{GRAPH_HEAT_RANGE_LIMIT, GraphHeatMetric};
use shared_types::{RemoteEntry, RepositoryCommandOptions};

const SNAPSHOT: &str = "snapshot";
const BRANCH: &str = "main";
const TRACKING: &str = "refs/remotes/origin/main";

fn commands_with_success() -> CommandsModel {
    let mut commands = CommandsModel::default();
    commands.set_options(RepositoryCommandOptions::default());
    let report = CommandReport {
        tone: MessageSeverity::Info,
        summary: "Pulled".into(),
        details: vec![copy::pull_upstream(TRACKING)],
        fetched: true,
    };
    commands.record_pull_outcome(Some(BRANCH), &report);
    assert_eq!(commands.pull_outcome_for(Some(BRANCH)).len(), 1);
    commands
}

#[test]
fn starting_another_pull_clears_success_even_when_it_never_completes() {
    let mut commands = commands_with_success();
    let remotes = vec![RemoteEntry {
        name: "origin".into(),
        sanitized_url: "https://example.test/repo.git".into(),
        for_pull_request: false,
    }];
    commands.run(CommandKind::Pull, &remotes, Some(BRANCH)).unwrap();
    assert_eq!(commands.running(), Some(CommandKind::Pull));
    assert!(commands.pull_outcome_for(Some(BRANCH)).is_empty());
    commands.finish();
    assert!(commands.pull_outcome_for(Some(BRANCH)).is_empty());
}

#[test]
fn failed_heat_ranges_wait_for_a_changed_span_without_repeating_the_failure_notice() {
    let mut heat = GraphHeat::default();
    heat.select(Some(GraphHeatMetric::Churn));
    let request = heat.plan(SNAPSHOT, 0..10).unwrap();
    assert!(heat.is_wanted(&request));
    assert!(heat.first_failure(&request));
    for _ in 0..GRAPH_HEAT_RANGE_LIMIT {
        assert_eq!(heat.plan(SNAPSHOT, 0..10), None);
        assert!(!heat.first_failure(&request));
    }
    let newer = heat.plan(SNAPSHOT, 10..20).unwrap();
    assert!(!heat.first_failure(&request));
    assert!(heat.is_wanted(&newer));
    assert!(!heat.first_failure(&newer));
    assert_eq!(heat.plan(SNAPSHOT, 10..20), None);
    let returned = heat.plan(SNAPSHOT, 0..10).unwrap();
    assert_eq!(returned, request);
    assert!(!heat.first_failure(&returned));
    let capped_span = 0..u64::from(GRAPH_HEAT_RANGE_LIMIT);
    let capped = heat.plan(SNAPSHOT, capped_span.clone()).unwrap();
    assert!(!heat.first_failure(&capped));
    assert_eq!(heat.plan(SNAPSHOT, capped_span), None);
    assert_eq!(heat.plan(SNAPSHOT, 0..u64::from(GRAPH_HEAT_RANGE_LIMIT) + 1), Some(capped));
    let refreshed = heat.plan("new snapshot", 0..10).unwrap();
    assert!(heat.first_failure(&refreshed));
    assert_eq!(heat.plan("new snapshot", 0..10), None);
    heat.select(Some(GraphHeatMetric::FilesChanged));
    let changed_metric = heat.plan("new snapshot", 0..10).unwrap();
    assert!(heat.first_failure(&changed_metric));
    assert_eq!(heat.plan("new snapshot", 0..10), None);
    assert_eq!(heat.plan("empty snapshot", 0..0), None);
    assert!(!heat.is_wanted(&changed_metric));
}
