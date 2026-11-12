use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, SystemTime};

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    INSIGHTS_CALENDAR_CELL_SELECTOR, INSIGHTS_CALENDAR_GRID_SELECTOR, INSIGHTS_CHURN_BARS_SELECTOR,
    INSIGHTS_LARGEST_SELECTOR, INSIGHTS_PANEL_SELECTOR, INSIGHTS_PROGRESS_SELECTOR,
    INSIGHTS_VOLUME_BARS_SELECTOR, REPOSITORY_SUBVIEW_ID, insights_bar_selector,
    insights_calendar_column_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    CALENDAR_CELLS, InsightsPreset, POLL_INTERVAL as INSIGHTS_POLL_INTERVAL, RepositorySubview,
    epoch_day, weekday_row,
};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Bounds, Pixels, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod support;

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 200;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const FILL_TOLERANCE_PX: f32 = 2.0;
const FIXTURE_COMMITS: usize = 3;
const WEEK_DAYS: i64 = 7;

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
) -> &'a mut VisualTestContext {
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
    let mut calendar_ready = false;
    for _ in 0..POLLS {
        executor.advance_clock(INSIGHTS_POLL_INTERVAL);
        support::redraw(window_cx);
        calendar_ready = support::bounds(window_cx, INSIGHTS_CALENDAR_GRID_SELECTOR.to_owned())
            .is_some()
            && support::bounds(window_cx, INSIGHTS_PROGRESS_SELECTOR.to_owned()).is_none();
        if calendar_ready {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    assert!(calendar_ready, "insights never became ready");
    window_cx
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

fn weekly_periods_in_year() -> usize {
    let today = epoch_day(SystemTime::now());
    let from = today - InsightsPreset::Year.days();
    let week_start = |day: i64| day - weekday_row(day) as i64;
    usize::try_from((week_start(today) - week_start(from)) / WEEK_DAYS + 1).expect("period count")
}

#[test]
fn cells_and_bars_fill_the_panel_and_the_panel_fills_the_body() {
    let root = tempfile::tempdir().expect("directory");
    git(root.path(), &["init", "--quiet", "repository"]);
    for index in 0..FIXTURE_COMMITS {
        let message = format!("commit {index}");
        git(
            &root.path().join("repository"),
            &["commit", "--quiet", "--allow-empty", "-m", &message],
        );
    }
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let window = mount_insights(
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
    assert!(
        f32::from(panel.bottom()) - f32::from(largest.bottom())
            <= theme::INSIGHTS_PANEL_PADDING_Y_PX + FILL_TOLERANCE_PX
    );

    let volume =
        present(window, |index| insights_bar_selector(INSIGHTS_VOLUME_BARS_SELECTOR, index));
    let churn = present(window, |index| insights_bar_selector(INSIGHTS_CHURN_BARS_SELECTOR, index));
    let periods = weekly_periods_in_year();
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
