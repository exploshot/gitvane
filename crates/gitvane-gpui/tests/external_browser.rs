use std::sync::Arc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::{MessageCentre, MessageSeverity};
use gitvane_gpui::model::ReviewPanes;
use gitvane_gpui::organisms::ReviewAction;
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::views::{PullRequestPanel, ReviewView};
use gpui::{AppContext, TestAppContext};
use providers::transport::SpendCaller;
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const UNSAFE_URL: &str = "file:///tmp/provider-entity";

fn assert_refused(review: bool) {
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
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let panes = cx.new(|_| ReviewPanes::default());
    let summary = if review {
        let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
        let target = crate::review_verdict_before_status::target();
        let view =
            cx.new(|cx| ReviewView::new(runtime, target, messages.clone(), jobs, None, panes, cx));
        view.update(&mut cx, |view, cx| {
            view.handle(ReviewAction::OpenCheckUrl(UNSAFE_URL.to_owned()), cx)
        });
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
    assert_refused(false);
}

#[test]
fn review_refuses_a_non_browsable_url_through_the_message_centre() {
    assert_refused(true);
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
