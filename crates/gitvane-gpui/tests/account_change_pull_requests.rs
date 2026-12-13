use providers::transport::SpendCaller;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{RepositoryPullRequestsBody, RepositorySubview};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView, RepositoryView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, StoredDeployment,
    StoredProviderKind,
};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 200;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const REMOTE_URLS: [&str; 6] = [
    "git@github.com:Octo/Widgets.git",
    "ssh://git@github.com/Octo/Widgets.git",
    "https://github.com/Octo/Widgets.git",
    "https://github.com/Octo/Widgets",
    "git@GitHub.com:octo/widgets",
    "https://GITHUB.COM/OCTO/WIDGETS.git",
];
const ACCOUNT_HOST: &str = "github.com";
const ACCOUNT_ORIGIN: &str = "https://github.com:443";
const ACCOUNT_REMOTE_ID: &str = "added-account";
const ACCOUNT_CREDENTIAL: &str = "keychain:github.com/added-account";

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

fn notice_reason(view: &Entity<RepositoryView>, cx: &VisualTestContext) -> Option<String> {
    view.read_with(cx, |view, _| match view.pull_requests_body() {
        Some(RepositoryPullRequestsBody::Notice { detail, .. }) => detail.clone(),
        _ => None,
    })
}

fn wait_for_notice(
    window: &mut VisualTestContext,
    view: &Entity<RepositoryView>,
    expected: &'static str,
) {
    let mut seen = None;
    for _ in 0..POLLS {
        redraw(window);
        seen = notice_reason(view, window);
        if seen.as_deref() == Some(expected) {
            return;
        }
        sleep(POLL_INTERVAL);
    }
    panic!("expected {expected:?}, last notice {seen:?}");
}

fn mount<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    data: &Path,
    repository: &Path,
) -> (&'a mut VisualTestContext, Entity<RepositoryView>, Arc<store::SqlStore>) {
    cx.executor().allow_parking();
    let database = Arc::new(store::open_app_sql_store(data).expect("store"));
    let environment = Arc::new(
        ProviderEnvironment::from_store(Arc::clone(&database), SpendCaller::ManualRefresh)
            .expect("environment"),
    );
    let cache = Arc::new(store::open_gui_cache_store(data).expect("cache"));
    let session = Arc::new(
        tokio
            .block_on(async {
                DashboardSession::open(
                    Arc::clone(&database),
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .expect("session"),
    );
    let canonical =
        tokio.block_on(session.open_repository(repository.to_path_buf())).expect("canonical");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session))
        .with_providers(environment, cache, data.to_path_buf());
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    cx.update(gpui_component::init);
    let (shell, window) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window, |dashboard, cx| dashboard.open_path(canonical, cx));
    let mut ready = false;
    for _ in 0..POLLS {
        redraw(window);
        ready = shell.read_with(&*window, |shell, cx| {
            shell.repository_view().is_some_and(|view| !view.read(cx).palette_refs().is_empty())
        });
        if ready {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    assert!(ready, "repository never became ready");
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    (window, view, database)
}

#[test]
fn adding_an_account_relinks_each_github_remote_form_without_reopening() {
    let mut relinked = 0;
    for url in REMOTE_URLS {
        let tokio = Runtime::new().expect("tokio");
        let data = tempfile::tempdir().expect("data");
        let repository = tempfile::tempdir().expect("repository");
        git(repository.path(), &["init", "--quiet"]);
        git(repository.path(), &["commit", "--allow-empty", "--quiet", "-m", "first"]);
        git(repository.path(), &["remote", "add", "gitlab", "https://gitlab.example.test/o/r.git"]);
        git(repository.path(), &["remote", "add", "origin", url]);
        let mut cx = TestAppContext::single();
        let (window, view, database) = mount(&mut cx, &tokio, data.path(), repository.path());
        view.update(window, |view, cx| view.show_subview(RepositorySubview::PullRequests, cx));
        wait_for_notice(window, &view, copy::REPO_PR_NOT_LINKED_HOST);

        tokio
            .block_on(database.upsert_provider_account(ProviderAccountRecord {
                id: RecordId::generate().expect("account id"),
                provider_kind: StoredProviderKind::GitHub,
                deployment: StoredDeployment::Cloud,
                host: ProviderHost::parse(ACCOUNT_HOST).expect("host"),
                origin: ACCOUNT_ORIGIN.to_owned(),
                remote_account_id: ACCOUNT_REMOTE_ID.to_owned(),
                credential_reference:
                    CredentialReference::parse(ACCOUNT_CREDENTIAL).expect("credential reference"),
                login: None,
            }))
            .expect("account stored");
        view.update(window, |view, cx| view.provider_accounts_changed(cx));
        wait_for_notice(window, &view, copy::REPO_PR_NOT_LINKED_SIGN_IN);
        relinked += 1;
    }
    assert!(!REMOTE_URLS.is_empty());
    assert!(relinked > 0);
    assert_eq!(relinked, REMOTE_URLS.len());
}
