use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread::sleep;
use std::time::{Duration, SystemTime};

use gitvane_gpui::element_ids::{
    INSIGHTS_CALENDAR_GRID_SELECTOR, INSIGHTS_CHURN_BARS_SELECTOR, INSIGHTS_FROM_ID,
    INSIGHTS_GROUP_MONTH_SLUG, INSIGHTS_LARGEST_SELECTOR, INSIGHTS_NOTICE_SELECTOR,
    INSIGHTS_THROUGH_ID, INSIGHTS_VOLUME_BARS_SELECTOR, insights_bar_selector,
    insights_group_selector, insights_range_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    InsightsModel, InsightsPreset, POLL_INTERVAL as INSIGHTS_POLL_INTERVAL, RepositorySubview,
    day_label, epoch_day, period_start,
};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, BackgroundExecutor, Bounds, Pixels, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::repository_insights::ActivityGrouping;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

use crate::click_support;
use crate::git_fixture;
use crate::support;
use git_fixture::git;

const POLLS: usize = 200;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const FIXTURE_COMMITS: usize = 3;
const REJECTED_FROM_DAY: &str = "0001-01-01";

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
    cx.update(gpui_component::init);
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
            && support::bounds(window, INSIGHTS_LARGEST_SELECTOR.to_owned()).is_some()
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
        volume_bars(window).len() == expected && churn_bars(window).len() == expected
    });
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
        !volume_bars(window).is_empty() && !churn_bars(window).is_empty()
    });
    assert!(support::bounds(window, INSIGHTS_NOTICE_SELECTOR.to_owned()).is_none());
    assert_eq!(volume_bars(window).len(), churn_bars(window).len());
}
