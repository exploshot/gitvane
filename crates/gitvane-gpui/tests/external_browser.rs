use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::messages::{MessageCentre, MessageSeverity};
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::runtime::DashboardRuntime;
use gitvane_gpui::views::PullRequestPanel;
use gpui::{AppContext, TestAppContext};
use providers::transport::SpendCaller;
use store::SqlStore;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::DashboardSession;

use crate::shell_support::{self, ShellParts};
use crate::support;

const UNSAFE_URL: &str = "file:///tmp/provider-entity";

fn services() -> (Runtime, TempDir, Arc<SqlStore>, Arc<DashboardSession>) {
    let tokio = Runtime::new().expect("runtime");
    let data = tempfile::tempdir().expect("data");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let session = support::open_session(&tokio, Arc::clone(&store));
    (tokio, data, store, session)
}

#[test]
fn markdown_browser_fallback_uses_the_shared_guard_and_reports_refusals() {
    let (tokio, _data, _, session) = services();
    let runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let ShellParts { shell, messages, cx, .. } =
        shell_support::mount_shell(&mut cx, runtime, Rc::new(|_| {}), None);
    shell.update(cx, |shell, cx| shell.open_markdown_link(UNSAFE_URL, cx));
    assert_eq!(cx.opened_url(), None);
    messages.read_with(cx, |messages, _| {
        let refusals: Vec<_> = messages
            .entries()
            .iter()
            .filter(|message| message.summary.as_ref() == copy::MARKDOWN_LINK_OPEN_FAILED.as_str())
            .collect();
        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].severity, MessageSeverity::Error);
    });
    let url = "https://unconnected.example/documentation";
    shell.update(cx, |shell, cx| shell.open_markdown_link(url, cx));
    assert_eq!(cx.opened_url().as_deref(), Some(url));
}

#[test]
fn pr_list_refuses_a_non_browsable_url_through_the_message_centre() {
    let (tokio, _data, store, _) = services();
    let environment = Arc::new(
        ProviderEnvironment::from_store(store, SpendCaller::ManualRefresh).expect("environment"),
    );
    let runtime = Arc::new(PullRequestRuntime::new(tokio.handle().clone(), environment));
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let messages = cx.new(|_| MessageCentre::new());
    let panel = cx.new(|cx| PullRequestPanel::new(runtime, messages.clone(), cx));
    panel.update(&mut cx, |panel, cx| panel.open_in_browser(Some(UNSAFE_URL.to_owned()), cx));
    messages.read_with(&cx, |messages, _| {
        let refusals: Vec<_> = messages
            .entries()
            .iter()
            .filter(|message| message.summary.as_ref() == copy::REVIEW_OPEN_FAILED.as_str())
            .collect();
        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].severity, MessageSeverity::Error);
        assert_eq!(refusals[0].detail, None);
    });
    assert_eq!(cx.opened_url(), None);
}
