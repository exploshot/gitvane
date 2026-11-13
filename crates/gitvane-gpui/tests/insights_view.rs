use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread::sleep;
use std::time::{Duration, SystemTime};

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    INSIGHTS_CALENDAR_CELL_SELECTOR, INSIGHTS_CALENDAR_GRID_SELECTOR, INSIGHTS_CHURN_BARS_SELECTOR,
    INSIGHTS_FROM_ID, INSIGHTS_GROUP_DAY_SLUG, INSIGHTS_GROUP_MONTH_SLUG,
    INSIGHTS_LARGEST_SELECTOR, INSIGHTS_NOTICE_SELECTOR, INSIGHTS_PANEL_SELECTOR,
    INSIGHTS_PROGRESS_SELECTOR, INSIGHTS_THROUGH_ID, INSIGHTS_VOLUME_BARS_SELECTOR,
    REPOSITORY_SUBVIEW_ID, insights_bar_selector, insights_calendar_column_selector,
    insights_group_selector, insights_range_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    CALENDAR_CELLS, InsightsModel, InsightsPreset, POLL_INTERVAL as INSIGHTS_POLL_INTERVAL,
    RepositorySubview, day_label, epoch_day, period_start,
};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, BackgroundExecutor, Bounds, Pixels, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::repository_insights::ActivityGrouping;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod click_support;
mod support;

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 200;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const FILL_TOLERANCE_PX: f32 = 2.0;
const FIXTURE_COMMITS: usize = 3;
const FEW_PERIODS_TOLERANCE_PX: f32 = 1.0;
const REJECTED_FROM_DAY: &str = "0001-01-01";

fn git(directory: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(directory)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn width(bounds: Bounds<Pixels>) -> f32 {
    f32::from(bounds.size.width)
}

fn height(bounds: Bounds<Pixels>) -> f32 {
    f32::from(bounds.size.height)
}

fn bounds_of(cx: &mut VisualTestContext, selector: &str) -> Bounds<Pixels> {
    support::bounds(cx, selector.to_owned()).unwrap_or_else(|| panic!("{selector} not laid out"))
}

fn mount_insights<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    data: &Path,
    repository: &Path,
) -> (&'a mut VisualTestContext, BackgroundExecutor) {
    let executor = cx.executor();
    let database = Arc::new(store::open_app_sql_store(data).expect("store"));
    let session = Arc::new(
        tokio
            .block_on(async {
                DashboardSession::open(
                    database,
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .expect("session"),
    );
    let canonical =
        tokio.block_on(session.open_repository(repository.to_path_buf())).expect("canonical");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session));
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let mut repository_ready = false;
    for _ in 0..POLLS {
        support::redraw(window_cx);
        repository_ready = shell.read_with(&*window_cx, |shell, cx| {
            shell.repository_view().is_some_and(|view| !view.read(cx).palette_refs().is_empty())
        });
        if repository_ready {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    assert!(repository_ready, "repository never became ready");
    let view = shell
        .read_with(&*window_cx, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    view.update(window_cx, |view, cx| view.show_subview(RepositorySubview::Insights, cx));
    wait_until(window_cx, &executor, "insights never became ready", |window| {
        support::bounds(window, INSIGHTS_CALENDAR_GRID_SELECTOR.to_owned()).is_some()
            && support::bounds(window, INSIGHTS_PROGRESS_SELECTOR.to_owned()).is_none()
    });
    (window_cx, executor)
}

fn wait_until(
    window: &mut VisualTestContext,
    executor: &BackgroundExecutor,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let mut reached = false;
    for _ in 0..POLLS {
        executor.advance_clock(INSIGHTS_POLL_INTERVAL);
        support::redraw(window);
        reached = done(window);
        if reached {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    assert!(reached, "{what}");
}

fn single_worker_runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn hold_runtime(tokio: &Runtime) -> Sender<()> {
    let (release, held) = channel::<()>();
    let (started, running) = channel::<()>();
    tokio.spawn(async move {
        started.send(()).expect("started");
        let _ = held.recv();
    });
    running.recv().expect("runtime held");
    release
}

fn present(cx: &mut VisualTestContext, selector: impl Fn(usize) -> String) -> Vec<Bounds<Pixels>> {
    (0..).map_while(|index| support::bounds(cx, selector(index))).collect()
}

fn assert_spans(
    items: &[Bounds<Pixels>],
    left: f32,
    content_width: f32,
    tolerance: f32,
    what: &str,
) {
    let first = items.first().expect(what);
    let last = items.last().expect(what);
    assert!(
        (f32::from(first.left()) - left).abs() <= tolerance,
        "{what}: first starts at {}, expected {left}",
        first.left()
    );
    assert!(
        (f32::from(last.right()) - left - content_width).abs() <= tolerance,
        "{what}: last ends at {}, expected {}",
        last.right(),
        left + content_width
    );
}

fn period_count(from: i64, through: i64, grouping: ActivityGrouping) -> usize {
    (from..=through).map(|day| period_start(day, grouping)).collect::<BTreeSet<_>>().len()
}

fn default_query_periods(today: i64) -> usize {
    let query = InsightsModel::default().query(today);
    period_count(query.from_day, query.through_day, query.grouping)
}

fn preset_periods(today: i64, preset: InsightsPreset, grouping: ActivityGrouping) -> usize {
    period_count(today - preset.days() + 1, today, grouping)
}

fn volume_bars(window: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
    present(window, |index| insights_bar_selector(INSIGHTS_VOLUME_BARS_SELECTOR, index))
}

fn churn_bars(window: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
    present(window, |index| insights_bar_selector(INSIGHTS_CHURN_BARS_SELECTOR, index))
}

fn commit_fixture(root: &Path) {
    git(root, &["init", "--quiet", "repository"]);
    for index in 0..FIXTURE_COMMITS {
        let message = format!("commit {index}");
        git(&root.join("repository"), &["commit", "--quiet", "--allow-empty", "-m", &message]);
    }
}

fn pick_pill(window: &mut VisualTestContext, selector: String) {
    click_support::click(window, selector);
}

fn wait_for_bars(
    window: &mut VisualTestContext,
    executor: &BackgroundExecutor,
    expected: usize,
    what: &str,
) {
    wait_until(window, executor, what, |window| {
        volume_bars(window).len() == expected
            && churn_bars(window).len() == expected
            && support::bounds(window, INSIGHTS_PROGRESS_SELECTOR.to_owned()).is_none()
    });
}

#[test]
fn cells_and_bars_fill_the_panel_and_the_panel_fills_the_body() {
    let root = tempfile::tempdir().expect("directory");
    commit_fixture(root.path());
    let today = epoch_day(SystemTime::now());
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (window, _) = mount_insights(
        &mut cx,
        &tokio,
        &root.path().join("state"),
        &root.path().join("repository"),
    );
    let body = bounds_of(window, REPOSITORY_SUBVIEW_ID);
    let panel = bounds_of(window, INSIGHTS_PANEL_SELECTOR);
    let content_left = f32::from(body.left()) + theme::PANEL_PADDING_X_PX;
    let content_width = width(body) - 2.0 * theme::PANEL_PADDING_X_PX;
    assert!((width(panel) - width(body)).abs() <= FILL_TOLERANCE_PX);
    assert!(height(panel) + FILL_TOLERANCE_PX >= height(body));

    let columns = present(window, insights_calendar_column_selector);
    let fewest_columns = CALENDAR_CELLS.div_ceil(copy::INSIGHTS_WEEKDAYS.len());
    assert!(
        (fewest_columns..=fewest_columns + 1).contains(&columns.len()),
        "{} calendar columns",
        columns.len()
    );
    assert_spans(&columns, content_left, content_width, FILL_TOLERANCE_PX, "calendar columns");

    let cell = bounds_of(window, INSIGHTS_CALENDAR_CELL_SELECTOR);
    assert!((width(cell) - height(cell)).abs() <= FILL_TOLERANCE_PX, "cell is not square");
    assert!(width(cell) > theme::INSIGHTS_PUNCH_CELL_PX / 2.0);

    let grid = bounds_of(window, INSIGHTS_CALENDAR_GRID_SELECTOR);
    let rows = copy::INSIGHTS_WEEKDAYS.len() as f32;
    let rows_height = rows * height(cell) + (rows - 1.0) * theme::INSIGHTS_CELL_GAP_PX;
    assert!((height(grid) - rows_height).abs() <= FILL_TOLERANCE_PX);

    let largest = bounds_of(window, INSIGHTS_LARGEST_SELECTOR);
    let overflow = f32::from(largest.bottom()) - f32::from(panel.bottom());
    assert!(overflow <= FILL_TOLERANCE_PX, "largest overflows the panel by {overflow}");
    assert!(
        f32::from(panel.bottom()) - f32::from(largest.bottom())
            <= theme::INSIGHTS_PANEL_PADDING_Y_PX + FILL_TOLERANCE_PX
    );

    let volume = volume_bars(window);
    let churn = churn_bars(window);
    let periods = default_query_periods(today);
    assert_eq!(volume.len(), periods);
    assert_eq!(churn.len(), periods);
    let slot_width = content_width / periods as f32;
    assert_spans(&volume, content_left, content_width, slot_width, "volume bars");
    assert_spans(&churn, content_left, content_width, slot_width, "churn bars");
    for bar in volume.iter().chain(&churn) {
        assert!(height(*bar) >= theme::INSIGHTS_BAR_MIN_HEIGHT_PX - FILL_TOLERANCE_PX);
        assert!(width(*bar) > 0.0);
        assert!(width(*bar) <= theme::INSIGHTS_BAR_MAX_WIDTH_PX + FILL_TOLERANCE_PX);
    }
}

#[test]
fn bars_hit_the_width_cap_for_few_periods_and_fit_a_dense_series() {
    let root = tempfile::tempdir().expect("directory");
    commit_fixture(root.path());
    let today = epoch_day(SystemTime::now());
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (window, executor) = mount_insights(
        &mut cx,
        &tokio,
        &root.path().join("state"),
        &root.path().join("repository"),
    );
    let body = bounds_of(window, REPOSITORY_SUBVIEW_ID);
    let content_left = f32::from(body.left()) + theme::PANEL_PADDING_X_PX;
    let content_width = width(body) - 2.0 * theme::PANEL_PADDING_X_PX;

    pick_pill(window, insights_range_selector(&InsightsPreset::Month.slug()));
    let weekly = preset_periods(today, InsightsPreset::Month, ActivityGrouping::Week);
    wait_for_bars(window, &executor, weekly, "weekly month bars");
    assert!(content_width / (weekly as f32) > theme::INSIGHTS_BAR_MAX_WIDTH_PX);
    for bar in volume_bars(window).iter().chain(&churn_bars(window)) {
        assert!((width(*bar) - theme::INSIGHTS_BAR_MAX_WIDTH_PX).abs() <= FEW_PERIODS_TOLERANCE_PX);
    }

    pick_pill(window, insights_group_selector(INSIGHTS_GROUP_DAY_SLUG));
    let daily = preset_periods(today, InsightsPreset::Month, ActivityGrouping::Day);
    wait_for_bars(window, &executor, daily, "daily month bars");
    assert!(content_width / (daily as f32) > theme::INSIGHTS_BAR_MAX_WIDTH_PX);
    for bar in volume_bars(window).iter().chain(&churn_bars(window)) {
        assert!((width(*bar) - theme::INSIGHTS_BAR_MAX_WIDTH_PX).abs() <= FEW_PERIODS_TOLERANCE_PX);
    }

    pick_pill(window, insights_range_selector(&InsightsPreset::Year.slug()));
    let dense = preset_periods(today, InsightsPreset::Year, ActivityGrouping::Day);
    wait_for_bars(window, &executor, dense, "daily year bars");
    let slot_width = content_width / dense as f32;
    assert!(slot_width < theme::INSIGHTS_BAR_MAX_WIDTH_PX);
    for bars in [volume_bars(window), churn_bars(window)] {
        assert_spans(&bars, content_left, content_width, slot_width, "dense bars");
        assert!(
            bars.iter()
                .all(|bar| width(*bar) > 0.0 && width(*bar) <= slot_width + FILL_TOLERANCE_PX)
        );
    }
}

#[test]
fn bars_stay_on_the_loaded_grouping_while_a_regrouped_load_is_pending() {
    let root = tempfile::tempdir().expect("directory");
    commit_fixture(root.path());
    let today = epoch_day(SystemTime::now());
    let tokio = single_worker_runtime();
    let mut cx = TestAppContext::single();
    let (window, executor) = mount_insights(
        &mut cx,
        &tokio,
        &root.path().join("state"),
        &root.path().join("repository"),
    );
    let weekly = default_query_periods(today);
    let monthly = preset_periods(today, InsightsPreset::Year, ActivityGrouping::Month);
    assert_ne!(weekly, monthly);

    let release = hold_runtime(&tokio);
    pick_pill(window, insights_group_selector(INSIGHTS_GROUP_MONTH_SLUG));
    for _ in 0..POLLS / 10 {
        executor.advance_clock(INSIGHTS_POLL_INTERVAL);
        support::redraw(window);
        assert_eq!(volume_bars(window).len(), weekly, "volume bars left the loaded grouping");
        assert_eq!(churn_bars(window).len(), weekly, "churn bars left the loaded grouping");
        sleep(POLL_INTERVAL);
    }
    drop(release);
    wait_for_bars(window, &executor, monthly, "monthly bars after the load");
}

#[test]
fn a_rejected_range_shows_a_notice_and_builds_no_bars() {
    let root = tempfile::tempdir().expect("directory");
    commit_fixture(root.path());
    let today = epoch_day(SystemTime::now());
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (window, executor) = mount_insights(
        &mut cx,
        &tokio,
        &root.path().join("state"),
        &root.path().join("repository"),
    );
    assert!(!volume_bars(window).is_empty());
    assert!(support::bounds(window, INSIGHTS_NOTICE_SELECTOR.to_owned()).is_none());

    click_support::click(window, INSIGHTS_THROUGH_ID.to_owned());
    window.simulate_input(&day_label(today).expect("today label"));
    click_support::click(window, INSIGHTS_FROM_ID.to_owned());
    window.simulate_input(REJECTED_FROM_DAY);
    wait_until(window, &executor, "no failure notice appeared", |window| {
        support::bounds(window, INSIGHTS_NOTICE_SELECTOR.to_owned()).is_some()
    });
    assert!(volume_bars(window).is_empty());
    assert!(churn_bars(window).is_empty());
    assert!(support::bounds(window, INSIGHTS_CALENDAR_GRID_SELECTOR.to_owned()).is_none());
}

#[test]
fn the_all_preset_renders_bars_and_no_failure_notice() {
    let root = tempfile::tempdir().expect("directory");
    commit_fixture(root.path());
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (window, executor) = mount_insights(
        &mut cx,
        &tokio,
        &root.path().join("state"),
        &root.path().join("repository"),
    );
    pick_pill(window, insights_range_selector(&InsightsPreset::All.slug()));
    wait_until(window, &executor, "all preset bars", |window| {
        !volume_bars(window).is_empty()
            && support::bounds(window, INSIGHTS_PROGRESS_SELECTOR.to_owned()).is_none()
    });
    assert!(support::bounds(window, INSIGHTS_NOTICE_SELECTOR.to_owned()).is_none());
    assert_eq!(volume_bars(window).len(), churn_bars(window).len());
}
