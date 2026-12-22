use gitvane_gpui::copy;
use gitvane_gpui::model::{
    CALENDAR_CELLS, InsightsBody, InsightsModel, InsightsPick, InsightsPreset, day_label,
    epoch_day, heat_level, parse_day, period_start, weekday_row,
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
const WEEK_DAYS: usize = 7;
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
fn applying_without_a_pending_load_is_rejected() {
    let mut model = InsightsModel::default();
    model.open();
    assert!(!model.apply(0, ready(true, true)));
    assert_eq!(model.updated_label(), None);
    assert_eq!(model.body(TODAY), InsightsBody::Loading);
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
fn stats_hide_line_totals_until_lines_complete() {
    let complete = expect_ready(&open_with(ready(true, true)));
    let partial = expect_ready(&open_with(ready(true, false)));
    assert_eq!(complete.stats.len(), 4);
    assert_eq!(partial.stats.len(), 2);
    assert_eq!(complete.stats[0].value, "9");
    assert_eq!(complete.stats[1].value, "85");
}

#[test]
fn largest_commits_start_at_ten_and_grow_by_ten() {
    let mut model = open_with(ready(true, true));
    let first = expect_ready(&model);
    assert_eq!(first.largest.len(), 10);
    assert!(first.largest_more);
    model.show_more_largest();
    let second = expect_ready(&model);
    assert_eq!(second.largest.len(), LARGEST_COMMITS);
    assert!(!second.largest_more);
}

#[test]
fn all_preset_switches_to_month_and_spans_history() {
    let mut model = InsightsModel::default();
    model.set_grouping(ActivityGrouping::Day);
    model.set_preset(InsightsPreset::All);
    let query = model.query(TODAY);
    assert_eq!(query.grouping, ActivityGrouping::Month);
    assert_eq!(query.through_day, TODAY);
    assert_eq!(query.through_day - query.from_day, MAX_RANGE_DAYS - 1);
    assert!(query.selection.is_none());
    model.open();
    let first = period_start(PRIOR_WEEK_DAY, ActivityGrouping::Month);
    let mut activity = ready(true, true);
    if let RepositoryActivity::Ready { volume, .. } = &mut activity {
        *volume =
            vec![ActivityVolume { start_day: first, commits: 9, additions: 85, deletions: 17 }];
    }
    let generation = model.begin_load(TODAY);
    assert!(model.apply(generation, activity));
    let body = expect_ready(&model);
    assert!(!body.volume.is_empty());
    assert_eq!(body.volume[0].start_day, first);
    assert_eq!(body.volume[0].commits, 9);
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
fn punch_pick_carries_weekday_and_hour_over_the_range() {
    let mut model = InsightsModel::default();
    model.pick(InsightsPick::Punch { weekday: 0, hour: 5 });
    let query = model.query(TODAY);
    let selection = query.selection.expect("selection");
    assert_eq!((selection.weekday, selection.hour), (Some(0), Some(5)));
    assert_eq!((selection.from_day, selection.through_day), (query.from_day, query.through_day));
    let body = expect_ready(&{
        let mut model = open_with(ready(true, true));
        model.pick(InsightsPick::Punch { weekday: 0, hour: 5 });
        model
    });
    let selected = body.punch.iter().filter(|cell| cell.selected).count();
    assert_eq!(selected, 1);
    assert_eq!(body.punch.len(), PUNCH_CELLS);
}

#[tokio::test(start_paused = true)]
async fn partial_activity_reaches_the_view_and_survives_remote_timeout() {
    use gitvane_gpui::runtime::index_ready::{INDEX_WAIT_LIMIT, forward_updates, read_indexed};
    use std::{
        future::Future,
        path::Path,
        task::{Context, Waker},
    };

    let mut model = InsightsModel::default();
    model.open();
    let generation = model.begin_load(TODAY);
    let (updates, receiver) = tokio::sync::mpsc::unbounded_channel();
    let (_progress, progress_receiver) =
        tokio::sync::watch::channel(std::collections::HashMap::new());
    let reading = read_indexed(
        Some(progress_receiver),
        Path::new("remote://host/repository"),
        || std::future::ready(Ok(ready(false, true))),
        |activity| matches!(activity, RepositoryActivity::Ready { is_complete: false, .. }),
        |activity| {
            updates.send(activity.clone()).map_err(|_| shared_errors::Error::HistoryIndexCancelled)
        },
    );
    let mut applied = 0;
    let mut work = Box::pin(forward_updates(reading, receiver, |activity| {
        applied += 1;
        assert!(model.apply(generation, activity));
        Ok(())
    }));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    tokio::time::advance(INDEX_WAIT_LIMIT).await;
    let outcome = match work.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(outcome) => outcome,
        _ => panic!("remote deadline must settle"),
    };
    drop(work);
    assert!(applied > 0);
    assert!(matches!(model.body(TODAY), InsightsBody::Ready(_)));
    assert!(model.apply(generation, outcome.expect("retain partial data")));
    assert!(matches!(model.body(TODAY), InsightsBody::Ready(_)));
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
fn unavailable_and_loading_states_are_notices() {
    let unavailable = open_with(RepositoryActivity::Unavailable {
        reason: shared_types::repository_insights::ActivityUnavailableReason::RemoteSession,
    });
    assert_eq!(unavailable.body(TODAY), InsightsBody::Unavailable);
    assert_eq!(open_with(RepositoryActivity::Building).body(TODAY), InsightsBody::Loading);
}

#[test]
fn dates_round_trip_and_reject_invalid_days() {
    let leap = parse_day("2024-02-29").expect("leap day");
    assert_eq!(day_label(leap).as_deref(), Some("2024-02-29"));
    assert_eq!(parse_day("2025-02-29"), None);
    assert_eq!(parse_day("nonsense"), None);
    assert_eq!(parse_day("1970-01-01"), Some(0));
    assert_eq!(weekday_row(0), 3);
    assert_eq!(epoch_day(std::time::UNIX_EPOCH), 0);
}

#[test]
fn heat_levels_are_monotonic_and_bounded() {
    let levels: Vec<usize> = (0..=100).map(|commits| heat_level(commits, 100)).collect();
    assert_eq!(levels.len(), 101);
    assert_eq!(levels[0], 0);
    assert_eq!(levels[100], 4);
    assert!(levels.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(levels[1..].iter().all(|level| (1..=4).contains(level)));
}

#[test]
fn a_commit_without_a_date_keeps_its_row_with_the_author_only() {
    let dateless = ActivityCommit { timestamp: i64::MAX, ..commit(0) };
    let dated = commit(1);
    let mut activity = ready(true, true);
    if let RepositoryActivity::Ready { largest, .. } = &mut activity {
        *largest = vec![dateless, dated];
    }
    let body = expect_ready(&open_with(activity));
    assert_eq!(body.largest.len(), 2);
    let mut bylines: Vec<&str> = body.largest.iter().map(|line| line.byline.as_str()).collect();
    bylines.sort_unstable();
    let dated_byline = copy::insights_byline("author", day_label(BUSY_DAY).as_deref());
    let mut expected = vec!["author", dated_byline.as_str()];
    expected.sort_unstable();
    assert_eq!(bylines, expected);
}

#[test]
fn stacked_churn_never_exceeds_the_bar_height() {
    let model = open_with(ready(true, true));
    let body = expect_ready(&model);
    let query = model.query(TODAY);
    assert_eq!(query.grouping, ActivityGrouping::Week);
    let expected_starts: Vec<i64> = (period_start(query.from_day, query.grouping)
        ..=query.through_day)
        .step_by(WEEK_DAYS)
        .collect();
    let starts: Vec<i64> = body.volume.iter().map(|bar| bar.start_day).collect();
    assert_eq!(period_start(WEEK_START, query.grouping), WEEK_START);
    assert!(expected_starts.len() > 2);
    assert_eq!(starts, expected_starts);
    let quiet: Vec<_> = body
        .volume
        .iter()
        .filter(|bar| bar.start_day != WEEK_START && bar.start_day != WEEK_START - 7)
        .collect();
    assert_eq!(quiet.len(), expected_starts.len() - 2);
    assert!(quiet.iter().all(|bar| {
        bar.commits_fraction == 0.0
            && bar.additions_fraction == 0.0
            && bar.deletions_fraction == 0.0
    }));
    let stacks: Vec<f32> =
        body.volume.iter().map(|bar| bar.additions_fraction + bar.deletions_fraction).collect();
    assert!(stacks.iter().all(|stack| *stack <= 1.0 + f32::EPSILON));
    assert!(stacks.iter().any(|stack| *stack > 0.0));
}

fn bar_starts(model: &InsightsModel) -> Vec<i64> {
    expect_ready(model).volume.iter().map(|bar| bar.start_day).collect()
}

#[test]
fn bars_follow_the_loaded_window_while_a_regrouped_load_is_pending() {
    let mut model = open_with(ready(true, true));
    let loaded = bar_starts(&model);
    assert!(loaded.iter().all(|start| weekday_row(*start) == 0));
    model.set_grouping(ActivityGrouping::Month);
    let pending = model.begin_load(TODAY);
    assert_eq!(bar_starts(&model), loaded);
    assert!(model.apply(pending, ready(true, true)));
    let monthly = bar_starts(&model);
    assert!(monthly.len() < loaded.len());
    assert!(monthly.iter().all(|start| day_label(*start).is_some_and(|d| d.ends_with("-01"))));
}

#[test]
fn bars_follow_the_loaded_window_while_a_new_range_is_pending() {
    let mut model = open_with(ready(true, true));
    let loaded = bar_starts(&model);
    model.set_preset(InsightsPreset::Month);
    model.begin_load(TODAY);
    assert_eq!(bar_starts(&model), loaded);
}

#[test]
fn a_rejected_range_is_a_typed_failure_without_bars() {
    let mut model = open_with(ready(true, true));
    let loaded = bar_starts(&model);
    model.set_through_draft(day_label(TODAY).expect("today label"));
    model.set_from_draft("0001-01-01".to_owned());
    assert!(model.preset().is_none());
    let rejected = model.begin_load(TODAY);
    assert_eq!(bar_starts(&model), loaded);
    assert!(model.fail(rejected));
    assert_eq!(model.body(TODAY), InsightsBody::Unavailable);
}

#[test]
fn a_first_load_that_fails_is_a_typed_failure_not_loading() {
    let mut model = InsightsModel::default();
    model.open();
    assert_eq!(model.body(TODAY), InsightsBody::Loading);
    let generation = model.begin_load(TODAY);
    assert!(model.fail(generation));
    assert_eq!(model.body(TODAY), InsightsBody::Unavailable);
    assert_eq!(model.changed_unavailable_line(), Some(copy::INSIGHTS_UNAVAILABLE_INDEX));
    let retry = model.begin_load(TODAY);
    assert!(model.apply(retry, ready(true, true)));
    assert!(matches!(model.body(TODAY), InsightsBody::Ready(_)));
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
fn nice_axis_ends_on_a_round_tick_at_or_above_the_peak() {
    for peak in [0u64, 1, 3, 7, 23, 101, 4_321] {
        let axis = gitvane_gpui::model::nice_axis(peak);
        assert!(axis.max >= peak.max(1));
        assert!(axis.ticks.len() >= 2);
        assert!((axis.ticks[axis.ticks.len() - 1].fraction - 1.0).abs() <= f32::EPSILON);
    }
}
