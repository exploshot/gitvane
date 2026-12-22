use crate::common;

#[cfg(unix)]
use rustix::fs::{FlockOperation, flock};
#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::sync::Mutex;
#[cfg(unix)]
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

use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::{
    RepositoryTrackerBinding, TrackerConnection, TrackerIssueOutcome, TrackerIssuePreview,
};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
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
const OAUTH_CODE: &str = "fixture-authorized-code";
#[cfg(unix)]
const OAUTH_ACCESS: &str = "fixture-access-token";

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

#[cfg(unix)]
struct DeviceCodeTransport {
    client: reqwest::Client,
    endpoint: reqwest::Url,
}

#[cfg(unix)]
impl HttpTransport for DeviceCodeTransport {
    fn send(&self, mut request: Request) -> ResponseFuture<'_> {
        assert_eq!(request.method(), Method::POST);
        assert_eq!(request.url().as_str(), providers::oauth::config::GITHUB_DEVICE_CODE_URL);
        *request.url_mut() = self.endpoint.clone();
        Box::pin(async move {
            let failure = || {
                TransportFault::new(providers::transport::diagnostics::ConnectionFailure::Routing)
            };
            let response = self.client.execute(request).await.map_err(|_| failure())?;
            let status = response.status();
            let headers = response.headers().clone();
            let body = response.bytes().await.map_err(|_| failure())?.to_vec();
            Ok(HttpResponse { status, headers, body })
        })
    }
}

#[cfg(unix)]
async fn oauth_device_service(
    directory: &std::path::Path,
    verification_url: &str,
    urls: Arc<Mutex<Vec<String>>>,
) -> tokio::task::JoinHandle<()> {
    let device = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint =
        reqwest::Url::parse(&format!("http://{}/device", device.local_addr().unwrap())).unwrap();
    let body = serde_json::json!({
        "device_code": "device-secret-never-print",
        "user_code": "ABCD-EFGH",
        "verification_uri": verification_url,
        "expires_in": 600,
        "interval": 300
    })
    .to_string();
    tokio::spawn(async move {
        let (mut stream, _) = device.accept().await.unwrap();
        let mut bytes = Vec::new();
        loop {
            assert!(stream.read_buf(&mut bytes).await.unwrap() > 0);
            if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                let headers = std::str::from_utf8(&bytes[..end]).unwrap();
                assert!(headers.starts_with("POST /device HTTP/1.1"));
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let listener =
        tokio::net::UnixListener::bind(directory.join(gitvane_core::oauth::SESSION_SOCKET_NAME))
            .unwrap();
    let registry = gitvane_core::oauth::sign_in_registry_with_transport(
        Arc::new(DeviceCodeTransport {
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            endpoint,
        }),
        Arc::new(CodeBrowser { urls }),
        Arc::new(ConnectedSink),
    );
    tokio::spawn(serve_code_fixture(listener, registry))
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oauth_device_sign_in_survives_separate_cli_invocations_and_redacts_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let urls = Arc::new(Mutex::new(Vec::new()));
    let service =
        oauth_device_service(temp.path(), "https://github.com/login/device", urls.clone()).await;
    let begin = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "--kind", "github", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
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
    let deadline = Instant::now() + SOCKET_READY_DEADLINE;
    loop {
        if urls.lock().unwrap().len() == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "verification was not reopened");
        tokio::task::yield_now().await;
    }
    assert_eq!(
        *urls.lock().unwrap(),
        vec!["https://github.com/login/device", "https://github.com/login/device"]
    );
    let poll = oauth_wait_for_state(temp.path(), attempt, "waiting");
    assert_eq!(poll["result"]["userCode"], "ABCD-EFGH");
    assert!(!poll.to_string().contains("device-secret-never-print"));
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
    service.abort();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oauth_begin_refuses_an_untrusted_verification_origin() {
    let temp = tempfile::tempdir().unwrap();
    let urls = Arc::new(Mutex::new(Vec::new()));
    let service =
        oauth_device_service(temp.path(), "https://attacker.invalid/verify", urls.clone()).await;
    let begin = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "--kind", "github", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(begin.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&begin.stdout).unwrap();
    assert_eq!(reply["result"]["state"], "failed");
    assert!(reply["result"]["verificationUrl"].is_null());
    assert!(reply["result"]["userCode"].is_null());
    assert!(!String::from_utf8_lossy(&begin.stdout).contains("device-secret-never-print"));
    assert!(!String::from_utf8_lossy(&begin.stdout).contains("attacker.invalid"));
    assert!(urls.lock().unwrap().is_empty());
    service.abort();
}
