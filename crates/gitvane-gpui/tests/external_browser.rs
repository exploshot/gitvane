use std::sync::Arc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::REVIEW_CHECK_LOG_MODAL_SELECTOR;
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::{MessageCentre, MessageSeverity};
use gitvane_gpui::model::{CheckDuration, ReviewCheck, ReviewCheckState, ReviewPanes};
use gitvane_gpui::organisms::ReviewAction;
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry};
use gitvane_gpui::views::{PullRequestPanel, ReviewView};
use gpui::{AppContext, TestAppContext};
use providers::transport::SpendCaller;
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

use crate::support;

const UNSAFE_URL: &str = "file:///tmp/provider-entity";
const CHECK_NAME: &str = "External status";
const CHECK_SUMMARY: &str = "Provider summary";
const DETAIL_RENDERS: usize = 2;

fn assert_refused(review: bool, detail: Option<ReviewCheck>) {
    let tokio = tokio::runtime::Runtime::new().expect("runtime");
    let data = tempfile::tempdir().expect("data");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let environment = Arc::new(
        ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("environment"),
    );
    let session = Arc::new(
        tokio
            .block_on(async {
                DashboardSession::open(
                    store,
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .expect("session"),
    );
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    cx.update(|cx| {
        let registry = ShortcutRegistry::defaults(Platform::current());
        registry.bind(cx).expect("bind defaults");
        cx.set_global(registry);
    });
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let panes = cx.new(|_| ReviewPanes::default());
    let summary = if review {
        let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
        let target = crate::review_verdict_before_status::target();
        let (view, window) = cx.add_window_view(|_, cx| {
            ReviewView::new(runtime, target, messages.clone(), jobs, None, panes, cx)
        });
        if let Some(check) = detail {
            let browser = ReviewAction::OpenCheckUrl(check.url.clone());
            view.update(window, |view, cx| {
                view.handle(ReviewAction::OpenCheck(Box::new(check)), cx)
            });
            for _ in 0..DETAIL_RENDERS {
                support::redraw(window);
                for selector in [
                    REVIEW_CHECK_LOG_MODAL_SELECTOR,
                    CHECK_NAME,
                    CHECK_SUMMARY,
                    copy::REVIEW_CHECK_NO_LOG,
                ] {
                    assert!(support::bounds(window, selector.to_owned()).is_some(), "{selector}");
                }
            }
            let refused = messages.read_with(window, |messages, _| {
                messages
                    .entries()
                    .iter()
                    .any(|message| message.summary.as_ref() == copy::REVIEW_CHECK_OPEN_FAILED)
            });
            assert!(!refused);
            view.update(window, |view, cx| {
                view.handle(browser, cx);
                view.handle(ReviewAction::CloseCheckLog, cx);
            });
            support::redraw(window);
            assert!(support::bounds(window, REVIEW_CHECK_LOG_MODAL_SELECTOR.to_owned()).is_none());
        } else {
            view.update(window, |view, cx| {
                view.handle(ReviewAction::OpenCheckUrl(Some(UNSAFE_URL.to_owned())), cx)
            });
        }
        copy::REVIEW_CHECK_OPEN_FAILED
    } else {
        let runtime = Arc::new(PullRequestRuntime::new(tokio.handle().clone(), environment));
        let panel = cx.new(|cx| PullRequestPanel::new(runtime, messages.clone(), cx));
        panel.update(&mut cx, |panel, cx| panel.open_in_browser(Some(UNSAFE_URL.to_owned()), cx));
        copy::REVIEW_OPEN_FAILED
    };
    messages.read_with(&cx, |messages, _| {
        let refusals: Vec<_> = messages
            .entries()
            .iter()
            .filter(|message| message.summary.as_ref() == summary)
            .collect();
        assert_eq!(refusals.len(), 1);
        let message = refusals[0];
        assert_eq!(message.severity, MessageSeverity::Error);
        assert_eq!(message.detail, None);
    });
    assert_eq!(cx.opened_url(), None);
}

#[test]
fn pr_list_refuses_a_non_browsable_url_through_the_message_centre() {
    assert_refused(false, None);
}

#[test]
fn review_refuses_a_non_browsable_url_through_the_message_centre() {
    assert_refused(true, None);
}

fn check(state: ReviewCheckState, job_id: Option<String>) -> ReviewCheck {
    ReviewCheck {
        job_id,
        name: CHECK_NAME.into(),
        state,
        workflow: None,
        url: Some(UNSAFE_URL.to_owned()),
        outdated: false,
        duration: CheckDuration::Unavailable,
        bar: None,
        run_id: None,
        run_number: None,
        attempt: None,
        failure_excerpt: Some(CHECK_SUMMARY.into()),
    }
}

#[test]
fn checks_without_jobs_show_the_summary_and_no_log_notice() {
    for state in [
        ReviewCheckState::Failed,
        ReviewCheckState::Running,
        ReviewCheckState::Passed,
        ReviewCheckState::Skipped,
    ] {
        assert_refused(true, Some(check(state, None)));
    }
}

#[test]
fn skipped_checks_with_jobs_show_the_summary_and_no_log_notice() {
    assert_refused(true, Some(check(ReviewCheckState::Skipped, Some("skipped-job".into()))));
}

#[test]
fn markdown_browser_fallback_uses_the_shared_guard_and_reports_refusals() {
    let tokio = tokio::runtime::Runtime::new().expect("runtime");
    let data = tempfile::tempdir().expect("data");
    let database = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let session = Arc::new(tokio.block_on(async {
        DashboardSession::open(
            database,
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
        )
        .expect("session")
    }));
    let runtime =
        gitvane_gpui::runtime::DashboardRuntime::from_session(tokio.handle().clone(), session);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = gitvane_gpui::instrumentation::FirstFrameProbe::new(
        gitvane_gpui::instrumentation::StartupClock::start(),
        std::rc::Rc::new(|_| {}),
    );
    let dashboard =
        cx.new(|cx| gitvane_gpui::views::DashboardView::new(runtime, messages.clone(), probe, cx));
    let shell = cx.new(|cx| gitvane_gpui::views::AppShell::new(dashboard, messages.clone(), cx));
    shell.update(&mut cx, |shell, cx| shell.open_markdown_link(UNSAFE_URL, cx));
    assert_eq!(cx.opened_url(), None);
    messages.read_with(&cx, |messages, _| {
        let refusals: Vec<_> = messages
            .entries()
            .iter()
            .filter(|message| message.summary.as_ref() == copy::MARKDOWN_LINK_OPEN_FAILED)
            .collect();
        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].severity, MessageSeverity::Error);
    });
    let url = "https://unconnected.example/documentation";
    shell.update(&mut cx, |shell, cx| shell.open_markdown_link(url, cx));
    assert_eq!(cx.opened_url().as_deref(), Some(url));
}
