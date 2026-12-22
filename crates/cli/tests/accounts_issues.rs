use crate::common;

#[cfg(unix)]
use rustix::fs::{FlockOperation, flock};
use std::io::{Read, Write};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(unix)]
use gitvane_core::oauth::{SessionError, SessionRequest, SessionResponse};
#[cfg(unix)]
use providers::oauth::attempt::{BrowserOpener, ConnectFuture, SignInCompletion, SignInSink};
#[cfg(unix)]
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, TransportFault};
#[cfg(unix)]
use reqwest::{Method, Request, StatusCode, header::HeaderMap};
#[cfg(unix)]
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use clap::{CommandFactory, Parser};
use gitvane_cli::{Cli, commands::Command};
use gitvane_core::issue_trackers::TrackerPersistence;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::{
    RepositoryTrackerBinding, TrackerAsset, TrackerAssignee, TrackerConnection,
    TrackerIssueOutcome, TrackerIssuePreview, TrackerProject, TrackerStateCategory,
};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const EXPECTED_COMMAND_LEAVES: usize = 56;
const OVERSIZED_INLINE_ASSET_BYTES: usize = 32 * 1024 + 1;
#[cfg(unix)]
const SOCKET_LOCK_PERMISSIONS: u32 = 0o600;
#[cfg(unix)]
const SOCKET_STARTUP_WAIT: Duration = Duration::from_millis(200);
#[cfg(unix)]
const SOCKET_READY_DEADLINE: Duration = Duration::from_secs(10);
#[cfg(unix)]
const SOCKET_READY_POLL: Duration = Duration::from_millis(20);
#[cfg(unix)]
const BROWSER_SCRIPT_PERMISSIONS: u32 = 0o755;
#[cfg(unix)]
const BROWSER_COMMAND_DEADLINE: Duration = Duration::from_secs(20);
#[cfg(unix)]
const DELAYED_BROWSER_FAILURE_SCRIPT: &str =
    "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$GITVANE_BROWSER_LOG\"\nsleep 0.2\nexit 7\n";
#[cfg(unix)]
const BLOCKING_BROWSER_SCRIPT: &str = "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$GITVANE_BROWSER_LOG\"\nwhile [ ! -e \"$GITVANE_BROWSER_RELEASE\" ]; do sleep 0.05; done\nprintf 'ack' > \"$GITVANE_BROWSER_ACK\"\n";
#[cfg(unix)]
const OAUTH_CODE: &str = "fixture-authorized-code";
#[cfg(unix)]
const OAUTH_ACCESS: &str = "fixture-access-token";

#[cfg(unix)]
struct BrowserRelease(std::path::PathBuf, std::path::PathBuf);

#[cfg(unix)]
impl Drop for BrowserRelease {
    fn drop(&mut self) {
        std::fs::write(&self.0, "release").unwrap();
        let deadline = Instant::now() + BROWSER_COMMAND_DEADLINE;
        while !self.1.exists() {
            assert!(Instant::now() < deadline, "browser opener did not acknowledge release");
            std::thread::sleep(SOCKET_READY_POLL);
        }
    }
}

#[cfg(unix)]
struct CodeExchangeFixture {
    requests: Arc<Mutex<Vec<String>>>,
}

#[cfg(unix)]
impl HttpTransport for CodeExchangeFixture {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let valid = request.method() == Method::POST
            && request.url().as_str() == providers::oauth::config::GITLAB_TOKEN_URL
            && request
                .body()
                .and_then(reqwest::Body::as_bytes)
                .is_some_and(|body| String::from_utf8_lossy(body).contains(OAUTH_CODE));
        self.requests.lock().unwrap().push(request.url().to_string());
        Box::pin(async move {
            if !valid {
                return Err(TransportFault::with_error(
                    providers::transport::diagnostics::ConnectionFailure::Protocol,
                    shared_errors::Error::Ipc { detail: "unexpected code exchange".to_owned() },
                ));
            }
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: serde_json::json!({
                    "access_token": OAUTH_ACCESS,
                    "refresh_token": "fixture-refresh-token",
                    "expires_in": 7200,
                    "scope": "api"
                })
                .to_string()
                .into_bytes(),
            })
        })
    }
}

#[cfg(unix)]
struct CodeBrowser {
    urls: Arc<Mutex<Vec<String>>>,
}

#[cfg(unix)]
impl BrowserOpener for CodeBrowser {
    fn open(&self, url: &str) -> shared_errors::Result<providers::oauth::attempt::BrowserExit> {
        self.urls.lock().unwrap().push(url.to_owned());
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}

#[cfg(unix)]
struct ConnectedSink;

#[cfg(unix)]
impl SignInSink for ConnectedSink {
    fn connect(&self, completion: SignInCompletion) -> ConnectFuture<'_> {
        Box::pin(async move {
            let guard = completion.publication.acquire().await?;
            let account = ProviderAccount {
                connection_id: "gitlab|https://gitlab.com:443/api/v4|4242".to_owned(),
                kind: ProviderKind::GitLab,
                deployment: ProviderDeployment::Cloud,
                account_id: "4242".to_owned(),
                login: "fixture-user".to_owned(),
                api_origin: "https://gitlab.com:443/api/v4".to_owned(),
                web_origin: "https://gitlab.com:443".to_owned(),
                server_version: None,
            };
            let view = shared_types::provider::ProviderAccountView::new(
                account,
                "provider_account:fixture".to_owned(),
            );
            guard.complete(view.clone()).await;
            Ok(view)
        })
    }
}

#[cfg(unix)]
async fn serve_code_fixture(
    listener: tokio::net::UnixListener,
    registry: Arc<providers::oauth::attempt::SignInRegistry>,
) {
    loop {
        let (mut stream, _) = listener.accept().await.unwrap();
        let registry = Arc::clone(&registry);
        tokio::spawn(async move {
            let mut body = Vec::new();
            stream.read_to_end(&mut body).await.unwrap();
            let request: SessionRequest = serde_json::from_slice(&body).unwrap();
            let result = match request {
                SessionRequest::Begin { kind, scope_profile } => {
                    match registry.begin(kind, scope_profile).await {
                        Ok(status) => registry.wait_until_ready(&status.attempt_id).await.map(Some),
                        Err(error) => Err(error),
                    }
                }
                SessionRequest::Poll { attempt_id } => registry.status(&attempt_id).await.map(Some),
                SessionRequest::Cancel { attempt_id } => {
                    registry.cancel(&attempt_id).await.map(Some)
                }
                SessionRequest::Verify { attempt_id } => {
                    registry.reopen_verification(&attempt_id).await.map(|()| None)
                }
                SessionRequest::Callback { url } => {
                    registry.deliver_callback(&url).await.map(|()| None)
                }
            };
            let response = SessionResponse(result.map_err(SessionError::from));
            stream.write_all(&serde_json::to_vec(&response).unwrap()).await.unwrap();
        });
    }
}

#[cfg(unix)]
fn oauth_browser(temp: &tempfile::TempDir) -> (std::ffi::OsString, std::path::PathBuf) {
    let bin = temp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for name in ["open", "xdg-open"] {
        let command = bin.join(name);
        std::fs::write(&command, "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$GITVANE_BROWSER_LOG\"\n")
            .unwrap();
        std::fs::set_permissions(
            &command,
            std::fs::Permissions::from_mode(BROWSER_SCRIPT_PERMISSIONS),
        )
        .unwrap();
    }
    let original = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&original))).unwrap();
    (path, temp.path().join("browser.log"))
}

#[cfg(unix)]
fn oauth_wait_for_browser_log(path: &std::path::Path, expected_lines: usize) -> String {
    assert!(expected_lines > 0);
    let deadline = Instant::now() + SOCKET_READY_DEADLINE;
    loop {
        match std::fs::read_to_string(path) {
            Ok(log) if log.bytes().filter(|byte| *byte == b'\n').count() >= expected_lines => {
                return log;
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("browser log could not be read: {error}"),
        }
        assert!(Instant::now() < deadline, "browser log has fewer than {expected_lines} entries");
        std::thread::sleep(SOCKET_READY_POLL);
    }
}

#[cfg(unix)]
struct UnusedBrowser;

#[cfg(unix)]
impl providers::oauth::attempt::BrowserOpener for UnusedBrowser {
    fn open(&self, _: &str) -> shared_errors::Result<providers::oauth::attempt::BrowserExit> {
        Err(shared_errors::Error::Validation { reason: "unexpected browser open".to_owned() })
    }
}

#[cfg(unix)]
struct UnusedSink;

#[cfg(unix)]
impl providers::oauth::attempt::SignInSink for UnusedSink {
    fn connect(
        &self,
        _: providers::oauth::attempt::SignInCompletion,
    ) -> providers::oauth::attempt::ConnectFuture<'_> {
        Box::pin(async {
            Err(shared_errors::Error::Validation {
                reason: "unexpected account connection".to_owned(),
            })
        })
    }
}

#[cfg(unix)]
fn oauth_wait_for_state(
    directory: &std::path::Path,
    attempt_id: &str,
    state: &str,
) -> serde_json::Value {
    let deadline = Instant::now() + SOCKET_READY_DEADLINE;
    loop {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(["account", "provider", "oauth", "poll", "--attempt-id", attempt_id, "--json"])
            .env("GITVANE_DATA_DIR", directory)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0));
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        if reply["result"]["state"] == state {
            return reply;
        }
        assert!(Instant::now() < deadline, "OAuth attempt did not reach {state}: {reply}");
        std::thread::sleep(SOCKET_READY_POLL);
    }
}

#[cfg(unix)]
fn oauth_callback_cli(directory: &std::path::Path, url: &str) -> std::process::Output {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "callback", "--json"])
        .env("GITVANE_DATA_DIR", directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(url.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn borrowed_credential_failures_keep_typed_exit() {
    let error = shared_errors::Error::MissingCredential {
        host: "tracker.example".to_owned(),
        username: None,
    };
    let failure = gitvane_cli::Failure::from(&error);
    assert_eq!(failure.code(), "missing_credential");
    assert_eq!(failure.exit_code(), 7);

    let mismatch = shared_errors::Error::ProviderAccountMismatch { provider: "gitlab".to_owned() };
    let failure = gitvane_cli::Failure::from(&mismatch);
    let reply = serde_json::to_value(gitvane_cli::Reply::failure(&failure)).unwrap();
    assert_eq!(failure.code(), "provider_account_mismatch");
    assert_eq!(failure.class(), shared_errors::ErrorClass::Credential);
    assert_eq!(failure.exit_code(), gitvane_cli::reply::EXIT_CREDENTIAL);
    assert!(failure.message().contains("different account than the linked connection"));
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "provider_account_mismatch");
    assert_eq!(reply["class"], "credential");
}

#[test]
fn partial_tracker_connect_has_nonzero_typed_exit_and_repair_details() {
    let connection = TrackerConnection {
        connection_id: "tracker".to_owned(),
        base_url: "https://tracker.example".to_owned(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    let outcome = TrackerPersistence::Partial {
        connection,
        previously_configured: false,
        metadata_error: Box::new(shared_errors::Error::Validation {
            reason: "metadata write failed".to_owned(),
        }),
        cleanup_error: Some(Box::new(shared_errors::Error::Validation {
            reason: "credential cleanup failed".to_owned(),
        })),
    };
    let output = gitvane_cli::commands::issue::tracker_connect_output(outcome).unwrap();
    assert_ne!(output.exit_code(), 0);
    let reply = gitvane_cli::reply::Reply::from_output(&output);
    let json: serde_json::Value = serde_json::from_str(&reply.to_json().unwrap()).unwrap();
    assert_eq!(json["status"], "failure");
    assert_eq!(json["code"], "tracker_connect_partial");
    assert_eq!(json["class"], "conflict");
    assert_eq!(json["result"]["kind"], "partial");
    assert_eq!(json["result"]["credentials"], "cleanupUncertain");
    assert!(json["result"]["metadataError"].as_str().unwrap().contains("metadata write failed"));
    assert!(json["result"]["cleanupError"].as_str().unwrap().contains("credential cleanup failed"));
}

#[test]
fn account_issue_feedback_command_tree_has_every_implemented_path() {
    let expected = [
        "account.model.connect",
        "account.model.api-key",
        "account.model.local",
        "account.model.login",
        "account.model.list",
        "account.model.remove",
        "account.model.rename",
        "account.model.enable",
        "account.model.disable",
        "account.model.concurrency",
        "account.model.reorder",
        "account.gitvane.connect",
        "account.gitvane.status",
        "account.gitvane.disconnect",
        "account.provider.list",
        "account.provider.connect",
        "account.provider.disconnect",
        "account.provider.map",
        "account.provider.oauth.availability",
        "account.provider.oauth.begin",
        "account.provider.oauth.verify",
        "account.provider.oauth.callback",
        "account.provider.oauth.poll",
        "account.provider.oauth.cancel",
        "issue.comment",
        "issue.set",
        "issue.time",
        "issue.link",
        "issue.create",
        "issue.provider.list",
        "issue.provider.show",
        "issue.provider.browse",
        "issue.jira.transitions",
        "issue.jira.transition",
        "issue.jira.comment",
        "issue.jira.link-pr",
        "issue.jira.list",
        "issue.jira.show",
        "issue.jira.search",
        "issue.tracker.connections",
        "issue.tracker.connect",
        "issue.tracker.add",
        "issue.tracker.disconnect",
        "issue.tracker.bindings",
        "issue.tracker.bind",
        "issue.tracker.unbind",
        "issue.tracker.preview",
        "issue.tracker.previews",
        "issue.tracker.sources",
        "issue.tracker.asset",
        "issue.tracker.assigned",
        "issue.tracker.open",
        "issue.tracker.browse",
        "feedback.kinds",
        "feedback.logs",
        "feedback.submit",
    ];
    assert_eq!(expected.len(), EXPECTED_COMMAND_LEAVES);
    let tree = Cli::command();
    let mut actual = Vec::new();
    for group in ["account", "issue", "feedback"] {
        let root = tree.find_subcommand(group).unwrap();
        collect_leaves(root, group.to_owned(), &mut actual);
    }
    assert_eq!(actual.len(), EXPECTED_COMMAND_LEAVES);
    for path in expected {
        assert!(actual.iter().any(|actual| actual == path), "missing {path}");
    }
    assert!(matches!(
        Cli::try_parse_from(["gv", "account", "provider", "list"]).unwrap().command,
        Command::Account { .. }
    ));
    assert!(matches!(
        Cli::try_parse_from(["gv", "issue", "tracker", "connections"]).unwrap().command,
        Command::Issue { .. }
    ));
    assert!(matches!(
        Cli::try_parse_from([
            "gv",
            "issue",
            "tracker",
            "asset",
            "--connection-id",
            "tracker",
            "--issue-id",
            "NGG-1",
            "--asset-id",
            "project",
        ])
        .unwrap()
        .command,
        Command::Issue {
            command: gitvane_cli::commands::issue::IssueCommand::Tracker {
                command: gitvane_cli::commands::issue::TrackerCommand::Asset { .. }
            }
        }
    ));
    assert!(matches!(
        Cli::try_parse_from(["gv", "feedback", "kinds"]).unwrap().command,
        Command::Feedback { .. }
    ));
}

#[tokio::test]
async fn tracker_preview_inlines_available_assets_and_types_missing_assets() {
    let issue = TrackerIssuePreview {
        connection_id: "tracker".to_owned(),
        issue_id: "NGG-1".to_owned(),
        summary: "Preview".to_owned(),
        project: TrackerProject {
            key: "NGG".to_owned(),
            name: "GitVane".to_owned(),
            icon: Some(TrackerAsset { asset_id: "project".to_owned() }),
        },
        issue_type: None,
        state: None,
        state_category: TrackerStateCategory::Open,
        priority: None,
        assignees: vec![TrackerAssignee {
            login: "reviewer".to_owned(),
            name: None,
            avatar: Some(TrackerAsset { asset_id: "missing".to_owned() }),
        }],
        labels: Vec::new(),
        due_date_millis: None,
        resolved_at_millis: None,
        description_excerpt: None,
        reporter: None,
        created_at_millis: None,
        updated_at_millis: None,
        linked_issues: Vec::new(),
        subtask_progress: None,
        estimate_minutes: None,
        spent_minutes: None,
        comment_count: None,
        latest_comment: None,
        details: None,
    };
    let preview = gitvane_cli::commands::issue::inline_preview_assets(
        TrackerIssueOutcome::Found { issue: Box::new(issue) },
        |id| async move {
            if id == "project" {
                Ok(vec![1, 2, 3])
            } else {
                Err(shared_errors::Error::Validation { reason: "asset unavailable".to_owned() })
            }
        },
    )
    .await;
    let value = serde_json::to_value(preview).unwrap();
    assert_eq!(value["assets"][0]["assetId"], "project");
    assert_eq!(value["assets"][0]["base64"], "AQID");
    assert_eq!(value["unavailableAssets"][0]["assetId"], "missing");
    assert_eq!(value["kind"], "found");
    assert_eq!(value["issue"]["project"]["icon"]["assetId"], "project");
    assert!(value["issue"]["assignees"][0]["avatar"].is_null());
}

#[tokio::test]
async fn tracker_asset_command_retrieves_an_asset_omitted_from_inline_preview() {
    let issue: TrackerIssuePreview = serde_json::from_value(serde_json::json!({
        "connectionId": "tracker",
        "issueId": "NGG-1",
        "summary": "Preview",
        "project": {
            "key": "NGG",
            "name": "GitVane",
            "icon": { "assetId": "project" }
        },
        "issueType": null,
        "state": null,
        "stateCategory": "open",
        "priority": null,
        "assignees": [],
        "labels": [],
        "dueDateMillis": null,
        "resolvedAtMillis": null,
        "descriptionExcerpt": null,
        "reporter": null,
        "createdAtMillis": null,
        "updatedAtMillis": null,
        "linkedIssues": [],
        "subtaskProgress": null,
        "estimateMinutes": null,
        "spentMinutes": null,
        "commentCount": null,
        "latestComment": null
    }))
    .unwrap();
    let preview = TrackerIssueOutcome::Found { issue: Box::new(issue) };
    let inline = gitvane_cli::commands::issue::inline_preview_assets(preview.clone(), |_| async {
        Ok(vec![42; OVERSIZED_INLINE_ASSET_BYTES])
    })
    .await;
    assert!(inline.assets.is_empty());
    assert_eq!(inline.unavailable_assets.len(), 1);
    let output =
        gitvane_cli::commands::issue::asset_output(preview, "project".to_owned(), |_| async {
            Ok(vec![42; OVERSIZED_INLINE_ASSET_BYTES])
        })
        .await
        .unwrap();
    assert_eq!(output.command, "issue.tracker.asset");
    assert_eq!(output.result["assetId"], "project");
    let encoded = output.result["base64"].as_str().unwrap();
    let decoded =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded).unwrap();
    assert_eq!(decoded.len(), OVERSIZED_INLINE_ASSET_BYTES);
    assert!(decoded.iter().all(|byte| *byte == 42));
    assert_eq!(output.text, format!("{encoded}\n"));
}

fn collect_leaves(command: &clap::Command, prefix: String, leaves: &mut Vec<String>) {
    for child in command.get_subcommands() {
        let path = format!("{prefix}.{}", child.get_name());
        if child.get_subcommands().next().is_some() {
            collect_leaves(child, path, leaves);
        } else {
            leaves.push(path);
        }
    }
}

#[test]
fn saved_provider_accounts_list_without_a_repository_or_secret() {
    let temp = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(temp.path()).unwrap();
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    store::put_provider_profile(&sql, &profile).unwrap();
    common::close_gui_owner(&sql, temp.path());
    drop(sql);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "list", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["command"], "account.provider.list");
    assert_eq!(reply["result"]["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"]["accounts"][0]["account"]["connectionId"], CONNECTION_ID);
    assert!(reply["result"]["accounts"][0].get("token").is_none());
    let human = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "list"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(human.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&human.stdout).contains("tester"));
}

#[test]
fn oauth_availability_does_not_require_a_database_or_repository() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "availability", "--json"])
        .env("GITVANE_DATA_DIR", "")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["command"], "account.provider.oauth.availability");
    assert_eq!(reply["result"]["providers"].as_array().unwrap().len(), 2);
    let human = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "availability"])
        .env("GITVANE_DATA_DIR", "")
        .output()
        .unwrap();
    assert_eq!(human.status.code(), Some(0));
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("gitlab  available"));
    assert!(!text.contains("use GitVane GUI"));
}

#[test]
fn oauth_start_failure_reports_a_typed_cause_without_polling() {
    let temp = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    std::fs::create_dir(temp.path().join("oauth-session.lock")).unwrap();
    let started = Instant::now();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "git-lab", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(reply.to_string().contains("OAuth session startup failed: lock"), "{reply}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn oauth_session_errors_reject_service_supplied_text() {
    let hostile = br#"{"kind":"other","detail":"fixture-access-token\u001b[2J"}"#;
    assert!(serde_json::from_slice::<SessionError>(hostile).is_err());
    for (provider, detail) in [
        (
            ProviderKind::GitHub,
            providers::oauth::attempt::failure_message(
                shared_types::provider::ProviderSignInErrorCode::AttemptLimit,
            ),
        ),
        (
            ProviderKind::GitLab,
            providers::oauth::attempt::failure_message(
                shared_types::provider::ProviderSignInErrorCode::AttemptLimit,
            ),
        ),
    ] {
        let response = SessionResponse(Err(SessionError::from(shared_errors::Error::Provider {
            provider: provider.label().to_owned(),
            detail: detail.to_owned(),
        })));
        let wire = serde_json::to_vec(&response).unwrap();
        assert!(!String::from_utf8_lossy(&wire).contains(detail));
        let decoded: SessionResponse = serde_json::from_slice(&wire).unwrap();
        assert!(matches!(decoded.completed(), Err(shared_errors::Error::Provider {
            provider: actual_provider, detail: actual_detail,
        }) if actual_provider == provider.label() && actual_detail == detail));
    }
    let reason = providers::oauth::attempt::UNKNOWN_ATTEMPT;
    let response = SessionResponse(Err(SessionError::from(shared_errors::Error::Validation {
        reason: reason.to_owned(),
    })));
    let wire = serde_json::to_vec(&response).unwrap();
    assert!(!String::from_utf8_lossy(&wire).contains(reason));
    let decoded: SessionResponse = serde_json::from_slice(&wire).unwrap();
    assert!(matches!(decoded.completed(), Err(shared_errors::Error::Validation {
        reason: actual,
    }) if actual == reason));
}

#[tokio::test]
async fn oauth_startup_eof_reports_exit_and_timeout_preserves_a_running_service() {
    let mut exited = tokio::process::Command::new("sh")
        .args(["-c", "exit 7"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let error = gitvane_cli::oauth_session::await_startup(&mut exited).await.unwrap_err();
    assert!(matches!(
        error,
        shared_errors::Error::OAuthSessionStart {
            reason: shared_errors::OAuthSessionStartFailure::Exited
        }
    ));
    let mut running = tokio::process::Command::new("sh")
        .args(["-c", "exec sleep 60 >/dev/null"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = running.stdout.take().unwrap();
    assert!(stdout.read_u8().await.is_err());
    running.stdout = Some(stdout);
    tokio::time::pause();
    let result = tokio::time::timeout(
        gitvane_core::oauth::SESSION_TIMEOUT * 2,
        gitvane_cli::oauth_session::await_startup(&mut running),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(shared_errors::Error::OAuthSessionUnavailable)));
    assert!(running.try_wait().unwrap().is_none());
    running.kill().await.unwrap();
    running.wait().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn oauth_slow_provider_returns_opening_and_retains_its_network_failure() {
    struct SlowTransport;
    impl HttpTransport for SlowTransport {
        fn send(&self, _request: Request) -> ResponseFuture<'_> {
            Box::pin(async {
                tokio::time::sleep(gitvane_core::oauth::SESSION_TIMEOUT * 2).await;
                Err(TransportFault::with_error(
                    providers::transport::diagnostics::ConnectionFailure::Timeout,
                    shared_errors::Error::Transport {
                        host: "github.com".to_owned(),
                        username: None,
                        cause: shared_errors::TransportCause::TimedOut,
                    },
                ))
            })
        }
    }
    let registry = gitvane_core::oauth::sign_in_registry_with_transport(
        Arc::new(SlowTransport),
        Arc::new(UnusedBrowser),
        Arc::new(UnusedSink),
    );
    let first = registry
        .begin(ProviderKind::GitHub, shared_types::provider::ProviderScopeProfile::Full)
        .await
        .unwrap();
    let opening = tokio::time::timeout(
        gitvane_core::oauth::SESSION_TIMEOUT,
        registry.wait_until_ready(&first.attempt_id),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(opening.state, shared_types::provider::ProviderSignInState::Opening);
    assert_eq!(opening.attempt_id, first.attempt_id);
    let second = registry
        .begin(ProviderKind::GitHub, shared_types::provider::ProviderScopeProfile::Full)
        .await
        .unwrap();
    assert_ne!(second.attempt_id, first.attempt_id);
    tokio::time::timeout(
        gitvane_core::oauth::SESSION_TIMEOUT * 2,
        registry.wait_until_settled(&first.attempt_id),
    )
    .await
    .unwrap()
    .unwrap();
    let failure = registry.status(&first.attempt_id).await.unwrap().failure.unwrap();
    assert_eq!(failure.code, shared_types::provider::ProviderSignInErrorCode::Network);
    assert_eq!(failure.message, providers::oauth::attempt::failure_message(failure.code));
    registry.cancel(&second.attempt_id).await.unwrap();
}

#[tokio::test]
async fn oauth_unresponsive_session_has_an_overall_deadline() {
    let temp = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let listener =
        tokio::net::UnixListener::bind(temp.path().join(gitvane_core::oauth::SESSION_SOCKET_NAME))
            .unwrap();
    let directory = temp.path().to_path_buf();
    let caller = tokio::spawn(async move {
        gitvane_core::oauth::exchange_session(
            &directory,
            &SessionRequest::Poll { attempt_id: "missing".to_owned() },
        )
        .await
    });
    let (_stream, _) = listener.accept().await.unwrap();
    tokio::time::pause();
    tokio::time::advance(gitvane_core::oauth::SESSION_TIMEOUT).await;
    assert!(matches!(
        tokio::time::timeout(gitvane_core::oauth::SESSION_TIMEOUT * 2, caller)
            .await
            .expect("session deadline hung")
            .unwrap(),
        Err(shared_errors::Error::OAuthSessionUnavailable)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oauth_begin_waits_for_ready_without_polling() {
    let temp = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let listener =
        tokio::net::UnixListener::bind(temp.path().join(gitvane_core::oauth::SESSION_SOCKET_NAME))
            .unwrap();
    let service = tokio::spawn(async move {
        let mut status = shared_types::provider::ProviderSignInStatus {
            attempt_id: "fixture-attempt".to_owned(),
            kind: ProviderKind::GitLab,
            state: shared_types::provider::ProviderSignInState::Opening,
            verification_url: None,
            user_code: None,
            expires_in_seconds: None,
            poll_interval_seconds: None,
            account: None,
            failure: None,
        };
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        stream.read_to_end(&mut request).await.unwrap();
        let request: serde_json::Value = serde_json::from_slice(&request).unwrap();
        assert_eq!(request["operation"], "begin");
        status.state = shared_types::provider::ProviderSignInState::Waiting;
        let reply = SessionResponse(Ok(Some(status)));
        stream.write_all(&serde_json::to_vec(&reply).unwrap()).await.unwrap();
    });
    let directory = temp.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(["account", "provider", "oauth", "begin", "git-lab", "--json"])
            .env("GITVANE_DATA_DIR", directory)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    service.await.unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["result"]["state"], "waiting");
}

#[test]
fn oauth_poll_without_a_live_session_reports_transport_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "poll", "--attempt-id", "missing", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(8));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "oauth_session_unavailable", "transport");
    let verify = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "verify", "missing", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(verify.status.code(), Some(8));
    let reply: serde_json::Value = serde_json::from_slice(&verify.stdout).unwrap();
    common::assert_failure(&reply, "oauth_session_unavailable", "transport");
}

#[cfg(unix)]
#[test]
fn oauth_callback_refuses_an_invalid_origin_before_contacting_a_session() {
    let temp = tempfile::tempdir().unwrap();
    let output = oauth_callback_cli(temp.path(), "https://attacker.invalid/oauth?code=secret");
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("secret"));
}

#[cfg(unix)]
#[test]
fn oauth_service_startup_holds_the_lock_before_replacing_a_stale_socket() {
    let temp = tempfile::tempdir().unwrap();
    let socket = temp.path().join(gitvane_core::oauth::SESSION_SOCKET_NAME);
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    let stale = std::fs::metadata(&socket).unwrap().ino();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(SOCKET_LOCK_PERMISSIONS)
        .open(temp.path().join("oauth-session.lock"))
        .unwrap();
    flock(&lock, FlockOperation::LockExclusive).unwrap();
    let mut first = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--oauth-session-service")
        .env("GITVANE_DATA_DIR", temp.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut second = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--oauth-session-service")
        .env("GITVANE_DATA_DIR", temp.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(SOCKET_STARTUP_WAIT);
    assert_eq!(std::fs::metadata(&socket).unwrap().ino(), stale);
    assert!(first.try_wait().unwrap().is_none());
    assert!(second.try_wait().unwrap().is_none());
    #[cfg(target_os = "linux")]
    {
        let process = std::path::PathBuf::from(format!("/proc/{}", first.id()));
        assert_eq!(
            std::fs::read_link(process.join("fd/1")).unwrap(),
            std::path::Path::new("/dev/null")
        );
        let pipe = rustix::fs::fstat(first.stdout.as_ref().unwrap()).unwrap();
        let target = std::path::PathBuf::from(format!("pipe:[{}]", pipe.st_ino));
        let descriptors = std::fs::read_dir(process.join("fd"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert!(descriptors.len() >= 3);
        let inherited = descriptors
            .into_iter()
            .filter(|path| std::fs::read_link(path).unwrap() == target)
            .collect::<Vec<_>>();
        assert_eq!(inherited.len(), 1);
        let descriptor = inherited[0].file_name().unwrap();
        let info = std::fs::read_to_string(process.join("fdinfo").join(descriptor)).unwrap();
        let flags = info.lines().find_map(|line| line.strip_prefix("flags:\t")).unwrap();
        let flags = u32::from_str_radix(flags, 8).unwrap();
        assert_ne!(flags & libc::O_CLOEXEC as u32, 0);
    }
    drop(lock);
    let deadline = Instant::now() + SOCKET_READY_DEADLINE;
    loop {
        let poll = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(["account", "provider", "oauth", "poll", "--attempt-id", "missing", "--json"])
            .env("GITVANE_DATA_DIR", temp.path())
            .output()
            .unwrap();
        if poll.status.code() == Some(2) {
            let reply: serde_json::Value = serde_json::from_slice(&poll.stdout).unwrap();
            common::assert_failure(&reply, "validation", "invalid_input");
            break;
        }
        assert!(Instant::now() < deadline, "OAuth service never acquired the socket");
        std::thread::sleep(SOCKET_READY_POLL);
    }
    for child in [&mut first, &mut second] {
        if child.try_wait().unwrap().is_none() {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }
}

#[test]
#[cfg(unix)]
fn oauth_gitlab_browser_callback_reaches_the_session_registry() {
    let temp = tempfile::tempdir().unwrap();
    let (path, browser_log) = oauth_browser(&temp);
    let release =
        BrowserRelease(temp.path().join("browser-release"), temp.path().join("browser-ack"));
    for name in ["open", "xdg-open"] {
        std::fs::write(temp.path().join("bin").join(name), BLOCKING_BROWSER_SCRIPT).unwrap();
    }
    let mut begin = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "git-lab", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .env("GITVANE_BROWSER_LOG", &browser_log)
        .env("GITVANE_BROWSER_RELEASE", &release.0)
        .env("GITVANE_BROWSER_ACK", &release.1)
        .env("PATH", &path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + BROWSER_COMMAND_DEADLINE;
    loop {
        if begin.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            std::fs::write(&release.0, "release").unwrap();
            begin.kill().unwrap();
            begin.wait().unwrap();
            panic!("GitLab begin waited for the browser opener");
        }
        std::thread::sleep(SOCKET_READY_POLL);
    }
    let begin = begin.wait_with_output().unwrap();
    assert_eq!(begin.status.code(), Some(0), "{}", String::from_utf8_lossy(&begin.stdout));
    let reply: serde_json::Value = serde_json::from_slice(&begin.stdout).unwrap();
    assert_eq!(reply["result"]["kind"], "gitLab");
    assert_eq!(reply["result"]["state"], "waiting");
    let attempt = reply["result"]["attemptId"].as_str().unwrap();
    let opened = oauth_wait_for_browser_log(&browser_log, 1);
    let authorize = reqwest::Url::parse(opened.trim()).unwrap();
    assert_eq!(authorize.host_str(), Some("gitlab.com"));
    assert_eq!(authorize.path(), "/oauth/authorize");
    let state = authorize
        .query_pairs()
        .find(|(name, _)| name == "state")
        .map(|(_, value)| value.into_owned())
        .unwrap();
    let poll = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "poll", "--attempt-id", attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(poll.status.code(), Some(0));
    let waiting: serde_json::Value = serde_json::from_slice(&poll.stdout).unwrap();
    assert_eq!(waiting["result"]["state"], "waiting");
    let verify = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "verify", attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(verify.status.code(), Some(2));
    let refusal: serde_json::Value = serde_json::from_slice(&verify.stdout).unwrap();
    common::assert_failure(&refusal, "validation", "invalid_input");
    let wrong = "dev.gitvane.app://oauth/gitlab?state=wrong&error=access_denied";
    let callback = oauth_callback_cli(temp.path(), wrong);
    assert_eq!(callback.status.code(), Some(2));
    let refusal: serde_json::Value = serde_json::from_slice(&callback.stdout).unwrap();
    common::assert_failure(&refusal, "oauth_callback_unmatched", "invalid_input");
    let callback_url = format!("dev.gitvane.app://oauth/gitlab?state={state}&error=access_denied");
    let callback = oauth_callback_cli(temp.path(), &callback_url);
    assert_eq!(callback.status.code(), Some(0));
    let delivered: serde_json::Value = serde_json::from_slice(&callback.stdout).unwrap();
    assert_eq!(delivered["command"], "account.provider.oauth.callback");
    let denied = oauth_wait_for_state(temp.path(), attempt, "denied");
    assert_eq!(denied["result"]["state"], "denied");
    let cancel = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "cancel", "--attempt-id", attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(cancel.status.code(), Some(0));
    let terminal: serde_json::Value = serde_json::from_slice(&cancel.stdout).unwrap();
    assert_eq!(terminal["result"]["state"], "denied");
    let second = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "git-lab", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(0));
    let second: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(second["result"]["state"], "waiting");
    let second_attempt = second["result"]["attemptId"].as_str().unwrap();
    let cancel = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "cancel", "--attempt-id", second_attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(cancel.status.code(), Some(0));
    let cancelled: serde_json::Value = serde_json::from_slice(&cancel.stdout).unwrap();
    assert_eq!(cancelled["result"]["state"], "cancelled");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oauth_gitlab_authorized_callback_exchanges_code_and_connects() {
    let temp = tempfile::tempdir().unwrap();
    let listener =
        tokio::net::UnixListener::bind(temp.path().join(gitvane_core::oauth::SESSION_SOCKET_NAME))
            .unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let urls = Arc::new(Mutex::new(Vec::new()));
    let registry = gitvane_core::oauth::sign_in_registry_with_transport(
        Arc::new(CodeExchangeFixture { requests: Arc::clone(&requests) }),
        Arc::new(CodeBrowser { urls: Arc::clone(&urls) }),
        Arc::new(ConnectedSink),
    );
    let service = tokio::spawn(serve_code_fixture(listener, registry));
    let begin = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "git-lab", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(begin.status.code(), Some(0), "{}", String::from_utf8_lossy(&begin.stdout));
    let reply: serde_json::Value = serde_json::from_slice(&begin.stdout).unwrap();
    assert_eq!(reply["result"]["state"], "waiting");
    let attempt = reply["result"]["attemptId"].as_str().unwrap();
    let opened = urls.lock().unwrap();
    assert_eq!(opened.len(), 1);
    let authorize = reqwest::Url::parse(&opened[0]).unwrap();
    let state = authorize
        .query_pairs()
        .find(|(name, _)| name == "state")
        .map(|(_, value)| value.into_owned())
        .unwrap();
    drop(opened);
    let callback = format!("dev.gitvane.app://oauth/gitlab?state={state}&code={OAUTH_CODE}");
    let delivered = oauth_callback_cli(temp.path(), &callback);
    assert_eq!(delivered.status.code(), Some(0));
    let connected = oauth_wait_for_state(temp.path(), attempt, "connected");
    assert_eq!(connected["result"]["account"]["login"], "fixture-user");
    assert_eq!(connected["result"]["account"]["kind"], "gitLab");
    assert_eq!(
        connected["result"]["account"]["connectionId"],
        "gitlab|https://gitlab.com:443/api/v4|4242"
    );
    assert!(connected["result"]["failure"].is_null());
    let exchanged = requests.lock().unwrap();
    assert_eq!(exchanged.len(), 1);
    assert_eq!(exchanged[0], providers::oauth::config::GITLAB_TOKEN_URL);
    assert!(!connected.to_string().contains(OAUTH_ACCESS));
    service.abort();
}

#[cfg(unix)]
#[test]
fn oauth_gitlab_deep_link_forwards_to_cli_and_cancel_stops_a_second_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let (path, browser_log) = oauth_browser(&temp);
    let begin = || {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(["account", "provider", "oauth", "begin", "git-lab", "--json"])
            .env("GITVANE_DATA_DIR", temp.path())
            .env("GITVANE_BROWSER_LOG", &browser_log)
            .env("PATH", &path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0));
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let first = begin();
    let first_id = first["result"]["attemptId"].as_str().unwrap();
    let opened = oauth_wait_for_browser_log(&browser_log, 1);
    let authorize = reqwest::Url::parse(opened.lines().next().unwrap()).unwrap();
    let state = authorize
        .query_pairs()
        .find(|(name, _)| name == "state")
        .map(|(_, value)| value.into_owned())
        .unwrap();
    let callback = format!("dev.gitvane.app://oauth/gitlab?state={state}&error=access_denied");
    let registry =
        gitvane_core::oauth::sign_in_registry(Arc::new(UnusedBrowser), Arc::new(UnusedSink))
            .unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(gitvane_core::oauth::deliver_oauth_callback_with_session(
            &registry,
            temp.path(),
            &callback,
        ))
        .unwrap();
    let denied = oauth_wait_for_state(temp.path(), first_id, "denied");
    assert_eq!(denied["result"]["state"], "denied");
    let second = begin();
    let second_id = second["result"]["attemptId"].as_str().unwrap();
    assert_ne!(first_id, second_id);
    let cancel = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "cancel", "--attempt-id", second_id, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(cancel.status.code(), Some(0));
    let cancelled: serde_json::Value = serde_json::from_slice(&cancel.stdout).unwrap();
    assert_eq!(cancelled["result"]["state"], "cancelled");
    let poll = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "poll", "--attempt-id", second_id, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(poll.status.code(), Some(0));
    let cancelled: serde_json::Value = serde_json::from_slice(&poll.stdout).unwrap();
    assert_eq!(cancelled["result"]["state"], "cancelled");
    let opened = oauth_wait_for_browser_log(&browser_log, 2);
    let second_url = reqwest::Url::parse(opened.lines().nth(1).unwrap()).unwrap();
    let second_state = second_url
        .query_pairs()
        .find(|(name, _)| name == "state")
        .map(|(_, value)| value.into_owned())
        .unwrap();
    let callback =
        format!("dev.gitvane.app://oauth/gitlab?state={second_state}&error=access_denied");
    let refused = oauth_callback_cli(temp.path(), &callback);
    assert_eq!(refused.status.code(), Some(2));
    let refusal: serde_json::Value = serde_json::from_slice(&refused.stdout).unwrap();
    common::assert_failure(&refusal, "oauth_callback_unmatched", "invalid_input");
}

#[cfg(unix)]
#[test]
fn oauth_gitlab_begin_reports_browser_launch_failure() {
    let temp = tempfile::tempdir().unwrap();
    let (path, browser_log) = oauth_browser(&temp);
    for name in ["open", "xdg-open"] {
        std::fs::write(temp.path().join("bin").join(name), "#!/missing-browser-interpreter\n")
            .unwrap();
    }
    let begin = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "git-lab", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .env("GITVANE_BROWSER_LOG", &browser_log)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert_eq!(begin.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&begin.stdout).unwrap();
    assert_eq!(reply["result"]["state"], "failed");
    assert_eq!(reply["result"]["failure"]["code"], "browserLaunchFailed");
    assert!(!browser_log.exists());
}

#[cfg(unix)]
#[test]
fn oauth_gitlab_delayed_browser_failure_stops_the_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let (path, browser_log) = oauth_browser(&temp);
    for name in ["open", "xdg-open"] {
        std::fs::write(temp.path().join("bin").join(name), DELAYED_BROWSER_FAILURE_SCRIPT).unwrap();
    }
    let begin = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "git-lab", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .env("GITVANE_BROWSER_LOG", &browser_log)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert_eq!(begin.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&begin.stdout).unwrap();
    let attempt = reply["result"]["attemptId"].as_str().unwrap();
    let opened = oauth_wait_for_browser_log(&browser_log, 1);
    assert!(opened.starts_with("https://gitlab.com/oauth/authorize?"));
    let failed = oauth_wait_for_state(temp.path(), attempt, "failed");
    assert_eq!(failed["result"]["failure"]["code"], "browserLaunchFailed");
}

#[cfg(unix)]
#[test]
fn oauth_device_sign_in_survives_separate_cli_invocations_and_redacts_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let (path, browser_log) = oauth_browser(&temp);
    let release_path = temp.path().join("browser-release");
    let ack_path = temp.path().join("browser-ack");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/device", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut request = [0_u8; 1024];
                    let count = stream.read(&mut request).unwrap();
                    assert!(count > 0);
                    assert!(request[..count].starts_with(b"POST /device HTTP/1.1"));
                    let body = serde_json::json!({
                        "device_code": "device-secret-never-print",
                        "user_code": "ABCD-EFGH",
                        "verification_uri": "https://github.com/login/device",
                        "expires_in": 600,
                        "interval": 300
                    })
                    .to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(response.as_bytes()).unwrap();
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "OAuth device endpoint was not called");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("fake OAuth endpoint failed: {error}"),
            }
        }
    });
    let begin = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "--kind", "github", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .env("GITVANE_OAUTH_DEVICE_ENDPOINT", endpoint)
        .env("GITVANE_BROWSER_LOG", &browser_log)
        .env("GITVANE_BROWSER_RELEASE", &release_path)
        .env("GITVANE_BROWSER_ACK", &ack_path)
        .env("PATH", &path)
        .output()
        .unwrap();
    server.join().unwrap();
    assert_eq!(begin.status.code(), Some(0), "{}", String::from_utf8_lossy(&begin.stdout));
    let reply: serde_json::Value = serde_json::from_slice(&begin.stdout).unwrap();
    assert_eq!(reply["command"], "account.provider.oauth.begin");
    assert_eq!(reply["result"]["state"], "waiting");
    assert_eq!(reply["result"]["userCode"], "ABCD-EFGH");
    assert_eq!(reply["result"]["verificationUrl"], "https://github.com/login/device");
    let attempt = reply["result"]["attemptId"].as_str().unwrap();
    assert!(!String::from_utf8_lossy(&begin.stdout).contains("device-secret-never-print"));
    let verify = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "verify", attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(verify.status.code(), Some(0));
    let opened: serde_json::Value = serde_json::from_slice(&verify.stdout).unwrap();
    assert_eq!(opened["command"], "account.provider.oauth.verify");
    assert_eq!(
        oauth_wait_for_browser_log(&browser_log, 2).lines().collect::<Vec<_>>(),
        vec!["https://github.com/login/device", "https://github.com/login/device"]
    );
    let release = BrowserRelease(release_path, ack_path);
    for name in ["open", "xdg-open"] {
        std::fs::write(
            temp.path().join("bin").join(name),
            format!("{BLOCKING_BROWSER_SCRIPT}exit 7\n"),
        )
        .unwrap();
    }
    let mut verify = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "verify", attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .env("GITVANE_BROWSER_LOG", &browser_log)
        .env("GITVANE_BROWSER_RELEASE", &release.0)
        .env("GITVANE_BROWSER_ACK", &release.1)
        .env("PATH", &path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    oauth_wait_for_browser_log(&browser_log, 3);
    let deadline = Instant::now() + BROWSER_COMMAND_DEADLINE;
    loop {
        if verify.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            std::fs::write(&release.0, "release").unwrap();
            verify.kill().unwrap();
            verify.wait().unwrap();
            panic!("device verification waited for the browser opener to exit");
        }
        std::thread::sleep(SOCKET_READY_POLL);
    }
    let verified = verify.wait_with_output().unwrap();
    assert_eq!(verified.status.code(), Some(0));
    assert!(!release.1.exists());
    drop(release);
    let deadline = Instant::now() + SOCKET_READY_DEADLINE;
    loop {
        let polled = oauth_wait_for_state(temp.path(), attempt, "waiting");
        if polled["result"]["failure"]["code"] == "browserLaunchFailed" {
            break;
        }
        assert!(Instant::now() < deadline, "late browser exit was not recorded");
        std::thread::sleep(SOCKET_READY_POLL);
    }
    for name in ["open", "xdg-open"] {
        std::fs::write(temp.path().join("bin").join(name), "#!/missing-browser-interpreter\n")
            .unwrap();
    }
    let unavailable = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "verify", attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(unavailable.status.code(), Some(common::INTERNAL_EXIT));
    let unavailable: serde_json::Value = serde_json::from_slice(&unavailable.stdout).unwrap();
    common::assert_failure(&unavailable, "ipc", "internal");
    let poll = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "poll", "--attempt-id", attempt])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(poll.status.code(), Some(0));
    let text = String::from_utf8_lossy(&poll.stdout);
    assert!(text.contains("https://github.com/login/device"));
    assert!(text.contains("ABCD-EFGH"));
    assert!(!text.contains("device-secret-never-print"));
    let cancel = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "cancel", "--attempt-id", attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(cancel.status.code(), Some(0));
    let cancelled: serde_json::Value = serde_json::from_slice(&cancel.stdout).unwrap();
    assert_eq!(cancelled["result"]["state"], "cancelled");
    assert!(!String::from_utf8_lossy(&cancel.stdout).contains("device-secret-never-print"));
    let verify = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "verify", attempt, "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(verify.status.code(), Some(2));
    let refusal: serde_json::Value = serde_json::from_slice(&verify.stdout).unwrap();
    common::assert_failure(&refusal, "validation", "invalid_input");
}

#[test]
fn oauth_begin_refuses_an_untrusted_verification_origin() {
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/device", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "OAuth device endpoint was not called");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("fake OAuth endpoint failed: {error}"),
            }
        };
        let mut request = [0_u8; 1024];
        assert!(stream.read(&mut request).unwrap() > 0);
        let body = serde_json::json!({
            "device_code": "untrusted-device-secret",
            "user_code": "EVIL-CODE",
            "verification_uri": "https://attacker.invalid/verify",
            "expires_in": 600,
            "interval": 300
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    let begin = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "--kind", "github", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .env("GITVANE_OAUTH_DEVICE_ENDPOINT", endpoint)
        .output()
        .unwrap();
    server.join().unwrap();
    assert_eq!(begin.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&begin.stdout).unwrap();
    assert_eq!(reply["result"]["state"], "failed");
    assert!(reply["result"]["verificationUrl"].is_null());
    assert!(reply["result"]["userCode"].is_null());
    assert!(!String::from_utf8_lossy(&begin.stdout).contains("untrusted-device-secret"));
    assert!(!String::from_utf8_lossy(&begin.stdout).contains("attacker.invalid"));
}

#[test]
fn tracker_connections_and_bindings_use_shared_store_and_repository() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    let connection = TrackerConnection {
        connection_id: "tracker".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Team tracker".to_owned(),
        source: Default::default(),
    };
    store::put_tracker_connection(&sql, &connection).unwrap();
    let binding = RepositoryTrackerBinding {
        repository_path: fixture.path.to_str().unwrap().to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    store::put_repository_tracker_binding(&sql, &binding).unwrap();
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let list = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "tracker", "connections", "--json"])
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(list.status.code(), Some(0));
    let listed: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(listed["result"].as_array().unwrap().len(), 1);
    assert_eq!(listed["result"][0]["connectionId"], "tracker");
    let bindings = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "tracker", "bindings", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(bindings.status.code(), Some(0));
    let bound: serde_json::Value = serde_json::from_slice(&bindings.stdout).unwrap();
    assert_eq!(bound["result"]["bindings"].as_array().unwrap().len(), 1);
    assert_eq!(bound["result"]["bindings"][0]["prefixes"], serde_json::json!(["NGG"]));
    let unbound = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "tracker", "unbind", "--connection-id", "tracker", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(unbound.status.code(), Some(0));
    let rebound = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "issue",
            "tracker",
            "bind",
            "--connection-id",
            "tracker",
            "--prefix",
            "NGG",
            "--repo",
        ])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(rebound.status.code(), Some(0));
    let saved: serde_json::Value = serde_json::from_slice(&rebound.stdout).unwrap();
    assert_eq!(saved["result"]["prefixes"], serde_json::json!(["NGG"]));
}

#[test]
fn missing_provider_and_tracker_tokens_use_credential_exits() {
    let temp = tempfile::tempdir().unwrap();
    let absent = "GV_NGG_1538_ABSENT_TOKEN";
    let provider = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "account",
            "provider",
            "connect",
            "--kind",
            "github",
            "--api-origin",
            "https://api.github.com",
            "--web-origin",
            "https://github.com",
            "--token-env",
            absent,
            "--json",
        ])
        .env_remove(absent)
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(provider.status.code(), Some(7));
    let provider_reply: serde_json::Value = serde_json::from_slice(&provider.stdout).unwrap();
    common::assert_failure(&provider_reply, "missing_credential", "credential");
    let tracker = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "issue",
            "tracker",
            "connect",
            "--connection-id",
            "tracker",
            "--base-url",
            "https://tracker.example",
            "--label",
            "Tracker",
            "--token-env",
            absent,
            "--json",
        ])
        .env_remove(absent)
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(tracker.status.code(), Some(7));
    let tracker_reply: serde_json::Value = serde_json::from_slice(&tracker.stdout).unwrap();
    common::assert_failure(&tracker_reply, "missing_credential", "credential");
}

#[test]
fn provider_connect_reports_a_typed_transport_exit_without_echoing_the_token() {
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("https://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    drop(stream);
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "provider endpoint was not called");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("fake provider endpoint failed: {error}"),
            }
        }
    });
    let secret = "transport-secret-never-print";
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "account",
            "provider",
            "connect",
            "--kind",
            "github",
            "--deployment",
            "self-hosted",
            "--api-origin",
            &origin,
            "--web-origin",
            &origin,
            "--token-env",
            "GV_NGG_1538_TRANSPORT_SECRET",
            "--json",
        ])
        .env("GITVANE_DATA_DIR", temp.path())
        .env("GV_NGG_1538_TRANSPORT_SECRET", secret)
        .output()
        .unwrap();
    server.join().unwrap();
    assert_eq!(output.status.code(), Some(8));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["class"], "transport");
    assert!(!String::from_utf8_lossy(&output.stdout).contains(secret));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(secret));
}

#[test]
fn provider_connect_failure_redacts_the_environment_token() {
    let temp = tempfile::tempdir().unwrap();
    let secret = "secret-do-not-print";
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "account",
            "provider",
            "connect",
            "--kind",
            "github",
            "--api-origin",
            "invalid",
            "--web-origin",
            "https://github.com",
            "--token-env",
            "GV_NGG_1538_SECRET",
            "--json",
        ])
        .env("GV_NGG_1538_SECRET", secret)
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_ne!(output.status.code(), Some(0));
    assert!(!String::from_utf8_lossy(&output.stdout).contains(secret));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(secret));
}

#[test]
fn oversized_provider_trusted_root_is_rejected_before_network_access() {
    let temp = tempfile::tempdir().unwrap();
    let certificate = temp.path().join("oversized.pem");
    std::fs::write(&certificate, vec![b'a'; providers::transport::MAX_CERTIFICATE_BYTES + 1])
        .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "account",
            "provider",
            "connect",
            "--kind",
            "github",
            "--api-origin",
            "https://api.github.com",
            "--web-origin",
            "https://github.com",
            "--token-env",
            "GV_NGG_1538_SECRET",
            "--trusted-root-pem-file",
        ])
        .arg(&certificate)
        .arg("--json")
        .env("GV_NGG_1538_SECRET", "redacted-secret")
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("redacted-secret"));
}

#[test]
fn feedback_rejects_invalid_draft_before_network_or_repository_access() {
    let output = common::gv(["feedback", "submit", "--draft", "{}", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
    let draft = serde_json::json!({
        "reporter": {"kind": "anonymous"},
        "summary": "",
        "description": "Problem details",
        "kindId": "157-44"
    })
    .to_string();
    let validated = common::gv(["feedback", "submit", "--draft", &draft, "--json"]);
    assert_eq!(validated.status.code(), Some(2));
    let validated_reply: serde_json::Value = serde_json::from_slice(&validated.stdout).unwrap();
    common::assert_failure(&validated_reply, "validation", "invalid_input");
}

#[test]
fn feedback_logs_creates_the_log_before_previewing_a_clean_data_directory() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("app-data");
    assert!(!data_dir.exists());
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["feedback", "logs", "--json"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data_dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], "feedback.logs");
    assert_eq!(reply["result"], "");
    assert!(data_dir.join("gitvane.log").is_file());
}

#[test]
fn feedback_submit_with_logs_previews_a_clean_data_directory_before_draft_validation() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("app-data");
    let draft = serde_json::json!({
        "reporter": {"kind": "anonymous"},
        "summary": "",
        "description": "Problem details",
        "kindId": "157-44"
    })
    .to_string();
    assert!(!data_dir.exists());
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["feedback", "submit", "--draft", &draft, "--logs", "--yes", "--json"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data_dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
    assert!(data_dir.join("gitvane.log").is_file());
}

#[test]
fn feedback_screenshot_is_gui_only() {
    let output = common::gv(["feedback", "submit", "--draft", "{}", "--screenshot", "--json"]);
    assert_eq!(output.status.code(), Some(9));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "feedback_unsupported", "unavailable");
}

#[test]
fn feedback_submit_reports_a_fake_tracker_write_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let configuration = serde_json::json!({
            "form": {
                "uuid": providers::feedback::FEEDBACK_FORM_UUID,
                "disabled": false,
                "useCaptcha": false,
                "allowedOrigins": null,
                "blocks": [
                    {"$type": "EmailFeedbackBlock"},
                    {"$type": "SummaryFeedbackBlock"},
                    {"$type": "DescriptionFeedbackBlock"},
                    {"$type": "CustomFieldFeedbackBlock", "id": "block-1", "projectField": {
                        "$type": "EnumProjectCustomField", "id": "field-1", "field": {
                            "name": "Type", "fieldType": {"isMultiValue": false, "valueType": "enum"}
                        }
                    }},
                    {"$type": "AttachmentsFeedbackBlock", "id": "attachments-1"}
                ]
            }
        }).to_string();
        let kinds = serde_json::json!([{"id": "157-44", "name": "Bug"}]).to_string();
        let replies =
            [("GET ", 200, configuration), ("GET ", 200, kinds), ("POST ", 500, "{}".to_owned())];
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut observed = Vec::new();
        for (method, status, body) in replies {
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "feedback request was not sent");
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("fake feedback endpoint failed: {error}"),
                }
            };
            let mut request = [0_u8; 8192];
            let count = stream.read(&mut request).unwrap();
            assert!(count > 0);
            assert!(request[..count].starts_with(method.as_bytes()));
            observed.push(String::from_utf8_lossy(&request[..count]).to_string());
            let response = format!(
                "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
        observed
    });
    let draft = serde_json::json!({
        "reporter": {"kind": "anonymous"},
        "summary": "Fake tracker failure",
        "description": "Feedback write attempt",
        "kindId": "157-44"
    })
    .to_string();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["feedback", "submit", "--draft", &draft, "--json"])
        .env("GITVANE_FEEDBACK_TEST_ORIGIN", origin)
        .output()
        .unwrap();
    let observed = server.join().unwrap();
    assert_eq!(observed.len(), 3);
    assert!(observed[2].contains("/submit"));
    assert_ne!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "failure");
    assert!(reply.get("result").is_none());
}

#[test]
fn feedback_kinds_and_submission_succeed_against_a_local_tracker() {
    const REQUEST_COUNT: usize = 5;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let configuration = serde_json::json!({
            "form": {
                "uuid": providers::feedback::FEEDBACK_FORM_UUID,
                "disabled": false,
                "useCaptcha": false,
                "allowedOrigins": null,
                "blocks": [
                    {"$type": "EmailFeedbackBlock"},
                    {"$type": "SummaryFeedbackBlock"},
                    {"$type": "DescriptionFeedbackBlock"},
                    {"$type": "CustomFieldFeedbackBlock", "id": "block-1", "projectField": {
                        "$type": "EnumProjectCustomField", "id": "field-1", "field": {
                            "name": "Type", "fieldType": {"isMultiValue": false, "valueType": "enum"}
                        }
                    }},
                    {"$type": "AttachmentsFeedbackBlock", "id": "attachments-1"}
                ]
            }
        })
        .to_string();
        let kinds = serde_json::json!([{"id": "157-44", "name": "Bug"}]).to_string();
        let receipt = serde_json::json!({"idReadable": "GV-1538"}).to_string();
        let replies = [configuration.clone(), kinds.clone(), configuration, kinds, receipt];
        assert_eq!(replies.len(), REQUEST_COUNT);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut observed = Vec::new();
        for body in replies {
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "feedback request was not sent");
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("fake feedback endpoint failed: {error}"),
                }
            };
            let mut request = [0_u8; 8192];
            let count = stream.read(&mut request).unwrap();
            assert!(count > 0);
            observed.push(String::from_utf8_lossy(&request[..count]).to_string());
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
        observed
    });
    let kinds = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["feedback", "kinds", "--json"])
        .env("GITVANE_FEEDBACK_TEST_ORIGIN", &origin)
        .output()
        .unwrap();
    assert_eq!(kinds.status.code(), Some(0));
    let kinds_reply: serde_json::Value = serde_json::from_slice(&kinds.stdout).unwrap();
    assert_eq!(kinds_reply["result"][0]["name"], "Bug");
    let draft = serde_json::json!({
        "reporter": {"kind": "anonymous"},
        "summary": "Feedback success",
        "description": "Local fixture",
        "kindId": "157-44"
    })
    .to_string();
    let submitted = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["feedback", "submit", "--draft", &draft])
        .env("GITVANE_FEEDBACK_TEST_ORIGIN", &origin)
        .output()
        .unwrap();
    let observed = server.join().unwrap();
    assert_eq!(observed.len(), REQUEST_COUNT);
    assert!(observed[0].starts_with("GET "));
    assert!(observed[1].starts_with("GET "));
    assert!(observed[4].starts_with("POST "));
    assert_eq!(submitted.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&submitted.stdout).contains("GV-1538"));
}

#[test]
fn feedback_fixture_override_refuses_a_non_loopback_origin() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["feedback", "kinds", "--json"])
        .env("GITVANE_FEEDBACK_TEST_ORIGIN", "http://attacker.invalid")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn provider_issue_lookup_reports_missing_account_without_network() {
    let temp = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "issue",
            "provider",
            "show",
            "--connection-id",
            "unknown",
            "--repository",
            "team/repo",
            "1",
            "--json",
        ])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "record_not_found", "not_found");
}

#[test]
fn tracker_previews_accepts_multiple_keys_and_requires_a_population() {
    let parsed = Cli::try_parse_from([
        "gv",
        "issue",
        "tracker",
        "previews",
        "--connection-id",
        "tracker",
        "--issue-id",
        "NGG-1",
        "--issue-id",
        "NGG-2",
    ])
    .expect("batch preview command");
    let Command::Issue {
        command:
            gitvane_cli::commands::issue::IssueCommand::Tracker {
                command:
                    gitvane_cli::commands::issue::TrackerCommand::Previews { connection_id, issue_id },
            },
    } = parsed.command
    else {
        panic!("expected batch preview");
    };
    assert!(issue_id.len() >= 2);
    assert_eq!(issue_id, ["NGG-1", "NGG-2"]);
    assert_eq!(connection_id, "tracker");
    assert!(
        Cli::try_parse_from(["gv", "issue", "tracker", "previews", "--connection-id", "tracker",])
            .is_err()
    );
}
