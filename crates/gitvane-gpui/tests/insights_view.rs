use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    INSIGHTS_CALENDAR_GRID_SELECTOR, INSIGHTS_CALENDAR_SELECTOR, INSIGHTS_CHURN_BARS_SELECTOR,
    INSIGHTS_CHURN_SELECTOR, INSIGHTS_PANEL_SELECTOR, INSIGHTS_VOLUME_BARS_SELECTOR,
    INSIGHTS_VOLUME_SELECTOR, REPOSITORY_SUBVIEW_ID,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{POLL_INTERVAL as INSIGHTS_POLL_INTERVAL, RepositorySubview};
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
        calendar_ready =
            support::bounds(window_cx, INSIGHTS_CALENDAR_GRID_SELECTOR.to_owned()).is_some();
        if calendar_ready {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    assert!(calendar_ready, "insights never became ready");
    window_cx
}

#[test]
fn charts_and_calendar_fill_the_body_width_and_no_calendar_row_is_clipped() {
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
    let content_width = width(body) - 2.0 * theme::PANEL_PADDING_X_PX;
    assert!(content_width > 0.0);
    assert!((width(panel) - width(body)).abs() <= FILL_TOLERANCE_PX);
    let filled = [
        INSIGHTS_CALENDAR_GRID_SELECTOR,
        INSIGHTS_VOLUME_BARS_SELECTOR,
        INSIGHTS_CHURN_BARS_SELECTOR,
    ];
    for selector in filled {
        let chart = bounds_of(window, selector);
        assert!(
            (width(chart) - content_width).abs() <= FILL_TOLERANCE_PX,
            "{selector}: {} vs {content_width}",
            width(chart)
        );
    }
    let rows = copy::INSIGHTS_WEEKDAYS.len();
    let grid = bounds_of(window, INSIGHTS_CALENDAR_GRID_SELECTOR);
    let rows_height = rows as f32 * theme::INSIGHTS_CELL_HEIGHT_PX
        + (rows - 1) as f32 * theme::INSIGHTS_CELL_GAP_PX;
    assert!(height(grid) + FILL_TOLERANCE_PX >= rows_height);
    let sections = [INSIGHTS_CALENDAR_SELECTOR, INSIGHTS_VOLUME_SELECTOR, INSIGHTS_CHURN_SELECTOR];
    for selector in sections {
        let section = bounds_of(window, selector);
        assert!(section.bottom() <= panel.bottom() + gpui::px(FILL_TOLERANCE_PX), "{selector}");
    }
    assert!(grid.bottom() <= panel.bottom() + gpui::px(FILL_TOLERANCE_PX));
    assert_eq!(filled.len() + sections.len(), 6);
}
