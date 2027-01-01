use gitvane_gpui::model::{
    CALENDAR_CELLS, InsightsBody, InsightsModel, InsightsPick, InsightsPreset, PeriodDependencies,
    day_label, parse_day, weekday_row,
};
use shared_types::repository_insights::{
    ActivityCommit, ActivityDay, ActivityGrouping, ActivityMatches, ActivityPunch, ActivityVolume,
    RepositoryActivity,
};
use workspace_runtime::repository_insights::{MAX_RANGE_DAYS, validate_query};

const TODAY: i64 = 20_400;
const BUSY_DAY: i64 = TODAY - 3;
const WEEK_START: i64 = TODAY - 5;
const PRIOR_WEEK_DAY: i64 = WEEK_START - 5;
const PUNCH_CELLS: usize = 7 * 24;
const LARGEST_COMMITS: usize = 14;
const MATCHED_COMMITS: usize = 3;
const DAYS_AFTER_PICK: i64 = 100;

fn commit(index: usize) -> ActivityCommit {
    ActivityCommit {
        sha: format!("{index:040x}"),
        summary: format!("commit {index}"),
        author: "author".to_owned(),
        timestamp: BUSY_DAY * 86_400,
        additions: 10,
        deletions: 2,
    }
}

fn ready(is_complete: bool, lines_complete: bool) -> RepositoryActivity {
    RepositoryActivity::Ready {
        snapshot: "snap".to_owned(),
        indexed_count: 9,
        is_complete,
        counts_complete: true,
        line_indexed_count: 9,
        lines_complete,
        calendar: vec![
            ActivityDay { day: BUSY_DAY, commits: 8, additions: 80, deletions: 16 },
            ActivityDay { day: PRIOR_WEEK_DAY, commits: 1, additions: 5, deletions: 1 },
        ],
        punch_card: (0..PUNCH_CELLS)
            .map(|index| ActivityPunch {
                weekday: (index / 24) as u8,
                hour: (index % 24) as u8,
                commits: u64::from(index == 5),
            })
            .collect(),
        volume: vec![
            ActivityVolume { start_day: WEEK_START, commits: 8, additions: 80, deletions: 16 },
            ActivityVolume { start_day: WEEK_START - 7, commits: 1, additions: 5, deletions: 1 },
        ],
        largest: (0..LARGEST_COMMITS).map(commit).collect(),
        matches: Some(ActivityMatches {
            commits: (0..MATCHED_COMMITS).map(commit).collect(),
            has_more: true,
        }),
    }
}

fn open_with(activity: RepositoryActivity) -> InsightsModel {
    let mut model = InsightsModel::default();
    model.open();
    let generation = model.begin_load(TODAY);
    assert!(model.apply(generation, activity));
    model
}

#[test]
fn unchanged_bodies_share_dense_bars_and_picking_preserves_prior_bodies() {
    let mut model = open_with(ready(true, true));
    let first = expect_ready(&model);
    let second = expect_ready(&model);
    assert!(first.volume.len() > 1);
    assert_eq!(first.volume.as_ptr(), second.volume.as_ptr());
    let start = first.volume[0].start_day;
    model.pick(InsightsPick::Period(start));
    let selected = expect_ready(&model);
    assert!(selected.volume[0].selected);
    assert!(!first.volume[0].selected);
    model.clear_pick();
    assert!(!expect_ready(&model).volume[0].selected);
}

fn expect_ready(model: &InsightsModel) -> Box<gitvane_gpui::model::InsightsReady> {
    match model.body(TODAY) {
        InsightsBody::Ready(ready) => ready,
        other => panic!("expected ready body, got {other:?}"),
    }
}

#[test]
fn calendar_window_is_366_days_ending_today_with_monday_rows() {
    let model = open_with(ready(true, true));
    let body = expect_ready(&model);
    let cells: Vec<_> = body.calendar.iter().flatten().flatten().collect();
    assert_eq!(cells.len(), CALENDAR_CELLS);
    assert_eq!(cells.first().map(|cell| cell.day), Some(TODAY - 365));
    assert_eq!(cells.last().map(|cell| cell.day), Some(TODAY));
    let first_column = &body.calendar[0];
    let first_row = first_column.iter().position(Option::is_some);
    assert_eq!(first_row, Some(weekday_row(TODAY - 365)));
    let busy = cells.iter().filter(|cell| cell.commits > 0).count();
    assert_eq!(busy, 2);
}

#[test]
fn picking_a_month_bar_selects_through_the_month_end() {
    let mut model = InsightsModel::default();
    model.set_grouping(ActivityGrouping::Month);
    let january_first = parse_day("2026-01-01");
    assert!(january_first.is_some());
    let start = january_first.unwrap_or_default();
    model.pick(InsightsPick::Period(start));
    let selection = model.query(start + DAYS_AFTER_PICK).selection;
    let selection = selection.expect("selection");
    assert_eq!(selection.from_day, start);
    assert_eq!(day_label(selection.through_day).as_deref(), Some("2026-01-31"));
    assert_eq!(selection.limit, 200);
    model.load_more_matches();
    assert_eq!(
        model.query(start + DAYS_AFTER_PICK).selection.map(|picked| picked.limit),
        Some(400)
    );
}

#[test]
fn stale_generation_is_ignored_and_closed_panel_drops_results() {
    let mut model = InsightsModel::default();
    model.open();
    let first = model.begin_load(TODAY);
    let second = model.begin_load(TODAY);
    assert!(!model.apply(first, ready(true, true)));
    assert!(model.apply(second, ready(true, true)));
    model.close();
    let third = model.begin_load(TODAY);
    assert!(!model.apply(third, ready(true, true)));
    assert!(!model.fail(third));
}

#[test]
fn every_preset_builds_a_query_the_runtime_accepts() {
    assert!(InsightsPreset::ALL.contains(&InsightsPreset::All));
    for preset in InsightsPreset::ALL {
        let mut model = InsightsModel::default();
        model.set_preset(preset);
        let query = model.query(TODAY);
        assert!(validate_query(&query).is_ok(), "{preset:?} was rejected");
        assert!(query.through_day - query.from_day < MAX_RANGE_DAYS);
    }
}

#[test]
fn unchanged_days_do_not_read_the_dependencies_again() {
    let mut model = open_with(ready(true, true));
    let period = model.begin_dependencies(TODAY, false).expect("first read");
    assert!(model.begin_dependencies(TODAY, true).is_none());
    assert!(model.settle_dependencies(&period, Some(Vec::new())));
    assert!(model.begin_dependencies(TODAY, false).is_none());
    model.forget_dependencies();
    assert!(model.begin_dependencies(TODAY, false).is_some());
}

#[test]
fn leaving_and_refreshing_keep_the_dependency_rows_while_they_are_read_again() {
    let mut model = InsightsModel::default();
    model.open();
    let period = model.begin_dependencies(TODAY, false).expect("first read");
    assert!(model.settle_dependencies(&period, Some(Vec::new())));
    model.close();
    model.open();
    assert!(model.begin_dependencies(TODAY, false).is_some());
    assert!(matches!(model.dependencies(), PeriodDependencies::Ready(_)));
    model.forget_dependencies();
    assert!(model.begin_dependencies(TODAY, false).is_some());
    assert!(model.settle_dependencies(&period, None));
    assert!(matches!(model.dependencies(), PeriodDependencies::Ready(_)));
    assert!(model.begin_dependencies(TODAY, false).is_some());
}
