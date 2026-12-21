use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::Duration;

use gitvane_core::provider_accounts;
use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_service::ProviderService;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    COMMIT_CARD_ISSUE_SELECTOR, commit_card_copy_selector, commit_row_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    AccountAction, AccountField, ManagedCommand, ManagedPage, RepositoryPullRequestsBody,
    RepositorySubview, SettingsDestination,
};
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{
    AppShell, DashboardView, PullRequestPanel, RepositoryView, SettingsView,
};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::{OAuthCredentialEnvelope, OAuthCredentialStore};
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::Request;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderProfile;
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const REMOTE_URL: &str = "https://github.com/octo/widgets.git";
const WEB_ORIGIN: &str = "https://github.com";
const REPOSITORY_PATH: &str = "/repos/octo/widgets";
const GRAPHQL_PATH: &str = "/graphql";
const USER_PATH: &str = "/user";
const REPOSITORY_ID: u64 = 42;
const PULL_REQUEST_TITLE: &str = "Add the widget";
const PULL_REQUEST_NUMBER: u32 = 7;
const HEAD_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TEST_TOKEN: &str = "test-token-value";
const LOGIN: &str = "octo";
const INBOX_OPERATION: &str = "PullRequestInboxPage";
const AUTHORED_SEARCH_MARKER: &str = "author:@me";
const VIEWER_ID: u64 = 1;

#[derive(Default)]
struct GithubDouble {
    graphql_calls: AtomicUsize,
}

fn json_response(status: StatusCode, body: &Value) -> HttpResponse {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    HttpResponse { status, headers, body: body.to_string().into_bytes() }
}

fn pull_request_node() -> Value {
    json!({
        "fullDatabaseId": "1",
        "number": PULL_REQUEST_NUMBER,
        "title": PULL_REQUEST_TITLE,
        "state": "OPEN",
        "headRefOid": HEAD_OID,
        "baseRefOid": BASE_OID,
        "isDraft": false,
        "body": "",
        "changedFiles": 0,
        "headRefName": "feature",
        "isCrossRepository": false,
        "baseRefName": "main",
        "createdAt": "2026-09-12T11:00:00Z",
        "author": { "__typename": "User", "login": LOGIN },
        "reviewDecision": null,
        "updatedAt": "2026-09-12T12:00:00Z",
        "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "assignees": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "statusCheckRollup": null,
        "mergeable": "UNKNOWN",
        "stackEntry": null,
        "additions": 0,
        "deletions": 0,
        "labels": { "nodes": [], "pageInfo": { "hasNextPage": false } }
    })
}

fn inbox_node() -> Value {
    let mut node = pull_request_node();
    node["__typename"] = json!("PullRequest");
    node["repository"] = json!({ "databaseId": REPOSITORY_ID, "nameWithOwner": "octo/widgets", "isArchived": false });
    node
}

fn graphql_data(request: &Request) -> Value {
    let bytes = request.body().and_then(|body| body.as_bytes()).expect("graphql body");
    let payload: Value = serde_json::from_slice(bytes).expect("graphql json");
    let query = payload["query"].as_str().expect("graphql query");
    if query.contains(INBOX_OPERATION) {
        let search = payload["variables"]["search"].as_str().expect("inbox search");
        let nodes =
            if search.contains(AUTHORED_SEARCH_MARKER) { vec![inbox_node()] } else { Vec::new() };
        return json!({ "data": {
            "viewer": { "databaseId": VIEWER_ID, "login": LOGIN },
            "search": { "nodes": nodes, "pageInfo": { "hasNextPage": false, "endCursor": null } }
        } });
    }
    json!({ "data": { "repository": {
        "databaseId": REPOSITORY_ID,
        "pullRequests": {
            "nodes": [pull_request_node()],
            "pageInfo": { "hasNextPage": false, "endCursor": null }
        }
    } } })
}

impl HttpTransport for GithubDouble {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let path = request.url().path().to_owned();
        let response = if path == USER_PATH {
            json_response(StatusCode::OK, &json!({ "id": VIEWER_ID, "login": LOGIN }))
        } else if path == REPOSITORY_PATH {
            json_response(
                StatusCode::OK,
                &json!({
                    "id": REPOSITORY_ID,
                    "full_name": "octo/widgets",
                    "default_branch": "main",
                    "fork": false,
                    "html_url": format!("{WEB_ORIGIN}/octo/widgets"),
                }),
            )
        } else if path == GRAPHQL_PATH {
            self.graphql_calls.fetch_add(1, Ordering::SeqCst);
            json_response(StatusCode::OK, &graphql_data(&request))
        } else {
            json_response(StatusCode::NOT_FOUND, &json!({ "message": "Not Found" }))
        };
        Box::pin(async move { Ok(response) })
    }
}

struct DoubleFactory(Arc<GithubDouble>);

impl ProviderTransportFactory for DoubleFactory {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::clone(&self.0) as Arc<dyn HttpTransport>)
    }
}

#[derive(Default)]
struct MemoryCredentials(Mutex<HashMap<String, String>>);

impl ApiCredentialStore for MemoryCredentials {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken> {
        let stored = self.0.lock().expect("credentials").get(&scope.id()).cloned();
        stored
            .map(|token| ApiToken::new(&token))
            .transpose()?
            .ok_or_else(|| Error::MissingCredential { host: scope.id(), username: None })
    }

    fn save(&self, scope: &AccountScope, token: &ApiToken) -> Result<()> {
        let _ = token;
        self.0.lock().expect("credentials").insert(scope.id(), TEST_TOKEN.to_owned());
        Ok(())
    }

    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        self.0.lock().expect("credentials").remove(&scope.id());
        Ok(())
    }
}

struct NoOAuthCredentials;

impl OAuthCredentialStore for NoOAuthCredentials {
    fn load(&self, scope: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        Err(Error::MissingCredential { host: scope.id(), username: None })
    }

    fn save(&self, _: &AccountScope, _: &OAuthCredentialEnvelope) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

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

struct Mounted<'a> {
    window: &'a mut VisualTestContext,
    shell: Entity<AppShell>,
    view: Entity<RepositoryView>,
    settings: Entity<SettingsView>,
    dashboard: Entity<DashboardView>,
    database: Arc<store::SqlStore>,
    double: Arc<GithubDouble>,
}

fn mount<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    data: &Path,
    repository: &Path,
) -> Mounted<'a> {
    cx.executor().allow_parking();
    let database = Arc::new(store::open_app_sql_store(data).expect("store"));
    let store_handle = Arc::clone(&database);
    let double = Arc::new(GithubDouble::default());
    let provider = Arc::new(
        ProviderService::with_dependencies(
            Arc::clone(&database),
            Arc::clone(&database),
            Arc::new(MemoryCredentials::default()),
            Arc::new(NoOAuthCredentials),
            Arc::new(DoubleFactory(Arc::clone(&double))),
            SpendCaller::ManualRefresh,
        )
        .expect("provider"),
    );
    let environment =
        Arc::new(ProviderEnvironment::with_provider(Arc::clone(&database), Arc::clone(&provider)));
    let pull_requests =
        Arc::new(PullRequestRuntime::new(tokio.handle().clone(), Arc::clone(&environment)));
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
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        Arc::clone(&database),
        Arc::clone(&provider),
        data.to_path_buf(),
    )
    .with_connect_transport({
        let double = Arc::clone(&double);
        Arc::new(move |_| Ok(Arc::clone(&double) as Arc<dyn HttpTransport>))
    });
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let panel = cx.new(|cx| PullRequestPanel::new(pull_requests, messages.clone(), cx));
    let dashboard = cx.new(|cx| {
        DashboardView::new(dashboard_runtime, messages.clone(), probe, cx)
            .with_pull_requests(panel, cx)
    });
    let shell_dashboard = dashboard.clone();
    cx.update(gpui_component::init);
    let (shell, window) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages, cx)
            .with_repository(runtime, cx)
            .with_settings(database, backend, cx)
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
    let settings = shell
        .read_with(&*window, |shell, _| shell.settings_view().cloned())
        .expect("settings view");
    Mounted { window, shell, view, settings, dashboard, database: store_handle, double }
}

fn body(
    view: &Entity<RepositoryView>,
    cx: &VisualTestContext,
) -> Option<RepositoryPullRequestsBody> {
    view.read_with(cx, |view, _| view.pull_requests_body().cloned())
}

fn wait_until(
    window: &mut VisualTestContext,
    view: &Entity<RepositoryView>,
    wanted: impl Fn(&RepositoryPullRequestsBody) -> bool,
) -> RepositoryPullRequestsBody {
    let mut last = None;
    for _ in 0..POLLS {
        redraw(window);
        last = body(view, window);
        if let Some(seen) = last.as_ref().filter(|seen| wanted(seen)) {
            return seen.clone();
        }
        sleep(POLL_INTERVAL);
    }
    panic!("state never reached, last body {last:?}");
}

fn wait_until_panel(
    window: &mut VisualTestContext,
    panel: &Entity<PullRequestPanel>,
    wanted: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let mut last = Vec::new();
    for _ in 0..POLLS {
        redraw(window);
        last = panel.read_with(&*window, |panel, _| {
            panel.rows().into_iter().map(|row| row.title).collect::<Vec<_>>()
        });
        if wanted(&last) {
            return last;
        }
        sleep(POLL_INTERVAL);
    }
    panic!("panel never reached the state, last rows {last:?}");
}

fn is_unconnected(body: &RepositoryPullRequestsBody) -> bool {
    matches!(
        body,
        RepositoryPullRequestsBody::Notice { detail: Some(detail), .. }
            if detail == copy::REPO_PR_NOT_LINKED_HOST
    )
}

fn repository_with_github_remote() -> (tempfile::TempDir, tempfile::TempDir) {
    let data = tempfile::tempdir().expect("data");
    let repository = tempfile::tempdir().expect("repository");
    git(repository.path(), &["init", "--quiet"]);
    git(repository.path(), &["commit", "--allow-empty", "--quiet", "-m", "first"]);
    git(repository.path(), &["remote", "add", "origin", REMOTE_URL]);
    (data, repository)
}

fn sign_in(mounted: &mut Mounted<'_>) {
    mounted.shell.update(mounted.window, |shell, cx| {
        shell.open_settings(SettingsDestination::Managed(ManagedPage::GitAccounts), cx)
    });
    redraw(mounted.window);
    mounted.settings.update(mounted.window, |settings, cx| {
        settings
            .account_action(AccountAction::Edit(AccountField::Token, TEST_TOKEN.to_owned()), cx);
        settings.account_action(AccountAction::Submit, cx);
    });
}

fn connection_id(mounted: &Mounted<'_>) -> String {
    let listing = provider_accounts::list(&mounted.database).expect("accounts");
    assert_eq!(listing.accounts.len(), 1);
    listing.accounts[0].account.connection_id.clone()
}

fn linked_titles(body: &RepositoryPullRequestsBody) -> Vec<String> {
    match body {
        RepositoryPullRequestsBody::Linked(linked) => {
            linked.rows.iter().map(|row| row.title.clone()).collect()
        }
        _ => Vec::new(),
    }
}

#[test]
fn signing_in_links_the_open_repository_and_syncs_its_pull_requests_without_reopening() {
    let tokio = Runtime::new().expect("tokio");
    let (data, repository) = repository_with_github_remote();
    let referencing = ["#7", "octo/widgets#7"].map(|reference| {
        git(repository.path(), &["commit", "--allow-empty", "--quiet", "-m", reference]);
        crate::git_fixture::git(repository.path(), &["rev-parse", "HEAD"])
    });
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, data.path(), repository.path());
    mounted
        .view
        .update(mounted.window, |view, cx| view.show_subview(RepositorySubview::PullRequests, cx));
    wait_until(mounted.window, &mounted.view, is_unconnected);
    assert_eq!(mounted.double.graphql_calls.load(Ordering::SeqCst), 0);

    sign_in(&mut mounted);

    let linked = wait_until(mounted.window, &mounted.view, |body| !linked_titles(body).is_empty());
    let titles = linked_titles(&linked);
    assert_eq!(titles, vec![PULL_REQUEST_TITLE.to_owned()]);
    assert!(mounted.double.graphql_calls.load(Ordering::SeqCst) >= 1);

    mounted.settings.update(mounted.window, |settings, cx| settings.close(cx));
    mounted
        .view
        .update(mounted.window, |view, cx| view.show_subview(RepositorySubview::History, cx));
    for sha in referencing {
        crate::repository_mount::wait_until(mounted.window, "history", |cx| {
            mounted.view.read_with(&*cx, |view, _| view.history_settled())
                && crate::support::bounds(cx, commit_row_selector(&sha)).is_some()
        });
        mounted.view.update(mounted.window, |view, cx| view.pin_commit_card(sha.clone(), cx));
        crate::repository_mount::wait_until(mounted.window, "bound reference", |cx| {
            crate::support::bounds(cx, commit_card_copy_selector(&sha)).is_some()
                && crate::support::bounds(cx, COMMIT_CARD_ISSUE_SELECTOR.into()).is_some()
        });
    }
}

#[test]
fn signing_out_clears_the_repository_list_and_the_dashboard_panel() {
    let tokio = Runtime::new().expect("tokio");
    let (data, repository) = repository_with_github_remote();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, data.path(), repository.path());
    mounted
        .view
        .update(mounted.window, |view, cx| view.show_subview(RepositorySubview::PullRequests, cx));
    wait_until(mounted.window, &mounted.view, is_unconnected);
    sign_in(&mut mounted);
    wait_until(mounted.window, &mounted.view, |body| !linked_titles(body).is_empty());
    let connection_id = connection_id(&mounted);
    let panel = mounted
        .dashboard
        .read_with(&*mounted.window, |dashboard, _| dashboard.pull_request_panel().cloned())
        .expect("panel");
    let populated = wait_until_panel(mounted.window, &panel, |rows| !rows.is_empty());
    assert_eq!(populated, vec![PULL_REQUEST_TITLE.to_owned()]);

    mounted.settings.update(mounted.window, |settings, cx| {
        settings.run_managed(ManagedCommand::Disconnect(connection_id), cx)
    });

    wait_until(mounted.window, &mounted.view, |body| linked_titles(body).is_empty());
    wait_until_panel(mounted.window, &panel, |rows| rows.is_empty());
}

fn assert_commit_link_opens_browser(prepare: impl FnOnce(&Path) -> String) {
    let tokio = Runtime::new().expect("tokio");
    let (data, repository) = repository_with_github_remote();
    let url = format!("{WEB_ORIGIN}/octo/widgets/commit/{}", prepare(repository.path()));
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, data.path(), repository.path());
    sign_in(&mut mounted);
    wait_until(mounted.window, &mounted.view, |body| !linked_titles(body).is_empty());
    crate::repository_mount::wait_until(mounted.window, "markdown provider", |cx| {
        mounted.view.read_with(&*cx, |view, _| view.markdown_link_target(&url).is_some())
    });
    mounted
        .view
        .update(mounted.window, |view, cx| view.show_subview(RepositorySubview::PullRequests, cx));
    mounted.shell.update(mounted.window, |shell, cx| shell.open_markdown_link(&url, cx));
    crate::repository_mount::wait_until(mounted.window, "browser fallback", |cx| {
        mounted.view.read_with(&*cx, |view, _| {
            assert_eq!(view.subview(), RepositorySubview::PullRequests);
        });
        cx.opened_url().is_some()
    });
    assert_eq!(mounted.window.opened_url().as_deref(), Some(url.as_str()));
    mounted.view.read_with(&*mounted.window, |view, _| {
        assert_eq!(view.subview(), RepositorySubview::PullRequests);
    });
}

#[test]
fn unknown_markdown_commit_opens_browser_without_changing_subview() {
    assert_commit_link_opens_browser(|_| HEAD_OID.to_owned());
}

#[test]
fn unreachable_markdown_commit_opens_browser_without_changing_subview() {
    assert_commit_link_opens_browser(|repository| {
        git(repository, &["checkout", "-b", "unreachable-markdown"]);
        git(repository, &["commit", "--allow-empty", "--quiet", "-m", "unreachable"]);
        let oid = crate::git_fixture::git(repository, &["rev-parse", "HEAD"]);
        git(repository, &["checkout", "-"]);
        git(repository, &["branch", "-D", "unreachable-markdown"]);
        git(repository, &["cat-file", "-e", &format!("{oid}^{{commit}}")]);
        oid
    });
}

#[test]
fn hex_named_branch_is_not_a_markdown_commit_link_target() {
    assert_commit_link_opens_browser(|repository| {
        git(repository, &["branch", "deadbeef"]);
        "deadbeef".to_owned()
    });
}

#[test]
fn clicking_markdown_commit_and_pull_request_links_keeps_the_clicked_worktree_tab() {
    use crate::{git_fixture, repository_mount, support};
    use gitvane_gpui::element_ids::{DETAIL_BODY_SELECTOR, REPO_PR_DETAIL_EMPTY_SELECTOR};
    use gitvane_gpui::model::CardTarget;
    use gitvane_gpui::molecules::IssueClick;

    for pull_request in [false, true] {
        let tokio = Runtime::new().expect("tokio");
        let (data, repository) = repository_with_github_remote();
        let target = git_fixture::git(repository.path(), &["rev-parse", "HEAD"]);
        let url = if pull_request {
            format!("{WEB_ORIGIN}/octo/widgets/pull/{PULL_REQUEST_NUMBER}")
        } else {
            format!("{WEB_ORIGIN}/octo/widgets/commit/{target}")
        };
        let message = format!("Source\n\n[Open linked entity]({url})");
        git(repository.path(), &["commit", "--allow-empty", "--quiet", "-m", &message]);
        let source = git_fixture::git(repository.path(), &["rev-parse", "HEAD"]);
        let linked = data.path().join("linked");
        git(repository.path(), &["worktree", "add", "--detach", linked.to_str().expect("path")]);
        let mut cx = TestAppContext::single();
        let mut mounted = mount(&mut cx, &tokio, data.path(), repository.path());
        sign_in(&mut mounted);
        wait_until(mounted.window, &mounted.view, |body| !linked_titles(body).is_empty());
        mounted.settings.update(mounted.window, |settings, cx| settings.close(cx));
        repository_mount::wait_until(mounted.window, "first tab provider", |cx| {
            mounted.view.read_with(&*cx, |view, _| view.markdown_link_target(&url).is_some())
        });
        mounted.dashboard.update(mounted.window, |dashboard, cx| dashboard.open_path(linked, cx));
        repository_mount::wait_until(mounted.window, "second tab provider", |cx| {
            mounted.shell.read_with(&*cx, |shell, cx| {
                shell.repository_view().is_some_and(|view| {
                    view != &mounted.view && view.read(cx).markdown_link_target(&url).is_some()
                })
            })
        });
        let clicked = mounted.shell.read_with(&*mounted.window, |shell, _| {
            shell.repository_view().cloned().expect("clicked tab")
        });
        repository_mount::wait_until(mounted.window, "source history", |cx| {
            clicked.read_with(&*cx, |view, _| view.history_settled())
                && support::bounds(cx, commit_row_selector(&source)).is_some()
        });
        clicked.update(mounted.window, |view, cx| {
            let open = CardTarget::Commit { oid: source.clone(), url: url.clone() };
            view.open_issue("", IssueClick::OpenCard(open), Default::default(), cx)
        });
        repository_mount::wait_until(mounted.window, "source body", |cx| {
            clicked.read_with(&*cx, |view, _| view.detail_sha() == Some(source.as_str()))
                && support::bounds(cx, DETAIL_BODY_SELECTOR.into()).is_some()
        });
        let body = support::bounds(mounted.window, DETAIL_BODY_SELECTOR.into()).expect("body");
        mounted.window.simulate_click(
            body.origin + gpui::point(gpui::px(10.0), gpui::px(10.0)),
            gpui::Modifiers::none(),
        );
        repository_mount::wait_until(mounted.window, "linked entity", |cx| {
            clicked.read_with(&*cx, |view, _| {
                if pull_request {
                    view.subview() == RepositorySubview::PullRequests
                } else {
                    view.detail_sha() == Some(target.as_str())
                }
            })
        });
        mounted.shell.read_with(&*mounted.window, |shell, _| {
            assert_eq!(shell.repository_view(), Some(&clicked));
        });
        mounted.view.read_with(&*mounted.window, |view, _| {
            assert_eq!(view.subview(), RepositorySubview::History);
            assert_ne!(view.detail_sha(), Some(target.as_str()));
        });
        if pull_request {
            repository_mount::wait_until(mounted.window, "selected PR detail", |cx| {
                matches!(clicked.read_with(&*cx, |view, _| view.pull_requests_body().cloned()),
                    Some(RepositoryPullRequestsBody::Linked(ref linked))
                        if linked.rows.len() == 1 && linked.rows[0].number == u64::from(PULL_REQUEST_NUMBER))
                    && support::bounds(cx, REPO_PR_DETAIL_EMPTY_SELECTOR.into()).is_none()
            });
        }
        assert_eq!(mounted.window.opened_url(), None);
    }
}
