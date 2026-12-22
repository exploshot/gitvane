use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gitvane_core::issue_previews;
use gitvane_core::issue_trackers::{
    PREVIEW_REQUEST_CAPACITY, TrackerPersistence, TrackerService, asset_admitted,
    batch_previews_admitted, connect_impl, disconnect_impl, list_assigned_admitted,
    list_connections_impl, list_open_admitted, preview_admitted, preview_request_admitted,
    put_binding_admitted, put_binding_impl, remove_binding_admitted,
};
use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_commands::{
    get_provider_issue_impl, get_provider_reference_impl, list_provider_issues_impl,
    map_provider_repository_impl,
};
use gitvane_core::provider_service::ProviderService;
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::credential_store::{CREDENTIAL_STORE_DEADLINE, Keychain, read_with, retry_all};
use providers::issue_tracker::{
    TrackerClient, TrackerCredentialStore, TrackerHttpClient, TrackerTrustRoots,
    ValidatedTrackerConnection, credential_fingerprint,
};
use providers::jira::{JiraClient, JiraCredential, OsJiraCredentialStore};
use providers::transport::{HttpTransport, ReqwestTransport, SpendCaller, TransportConfig};
use reqwest::StatusCode;
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderIssueState, ProviderKind, ProviderProfile,
    ProviderTokenKind,
};
use shared_types::{
    RepositoryTrackerBinding, TrackerConnection, TrackerIssueListOutcome, TrackerIssueOutcome,
};
use workspace_runtime::issue_previews::{TrackerPreviewOperation, TrackerPreviewResult};

const PROVIDER_TOKEN: &str = "core-provider-secret-never-print";
const TRACKER_TOKEN: &str = "core-tracker-secret-never-print";
const ROTATED_TRACKER_TOKEN: &str = "core-tracker-rotated-secret-never-print";
const SERVER_TIMEOUT: Duration = Duration::from_secs(20);
const TRACKER_LOCK_WAIT: Duration = Duration::from_millis(100);
const JIRA_PREVIEW_TEST_TIMEOUT: Duration = Duration::from_millis(100);
const JIRA_PREVIEW_TEST_HOST: &str = "fixture.atlassian.net";
const JIRA_PREVIEW_TEST_ENDPOINT: &str = "127.0.0.1:9";
const JIRA_BASIC_AUTH_MARKER: &str = "Basic ";
const JIRA_TEST_EMAIL: &str = "fixture@example.com";
const JIRA_CACHE_WAIT: Duration = Duration::from_millis(500);
const JIRA_TIMEOUT_MARGIN: Duration = Duration::from_millis(500);
const MAX_REQUEST_HEADER_BYTES: usize = 16_384;
const GRAPHQL_PATH: &str = "/api/graphql";
const CERTIFICATE_SERIAL_START: u32 = 1538;
const DISPATCH_DETAIL_COMMENT_COUNT: usize = 2;
const DISPATCH_DETAIL_REQUEST_COUNT: usize = 4;
const PREVIEW_OPERATION_COUNT: usize = 3;
const MUTATION_PREVIEW_TIMEOUT: Duration = Duration::from_secs(2);
const MUTATION_SAVE_FAILURE: &str = "credential save failed after mutation";
static NEXT_CERTIFICATE_SERIAL: AtomicU32 = AtomicU32::new(CERTIFICATE_SERIAL_START);
const LOOPBACK_NO_PROXY: &str = "localhost,127.0.0.1";
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0,
    5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn certificate() -> (SslAcceptor, Vec<u8>) {
    let serial = NEXT_CERTIFICATE_SERIAL.fetch_add(1, Ordering::SeqCst);
    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap(),
    )
    .unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", &format!("fixture-{serial}")).unwrap();
    let name = name.build();
    let mut certificate = X509::builder().unwrap();
    certificate.set_version(2).unwrap();
    certificate
        .set_serial_number(&BigNum::from_u32(serial).unwrap().to_asn1_integer().unwrap())
        .unwrap();
    certificate.set_subject_name(&name).unwrap();
    certificate.set_issuer_name(&name).unwrap();
    certificate.set_pubkey(&key).unwrap();
    certificate.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    certificate.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
    certificate.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap();
    let names = SubjectAlternativeName::new()
        .dns("localhost")
        .build(&certificate.x509v3_context(None, None))
        .unwrap();
    certificate.append_extension(names).unwrap();
    certificate.sign(&key, MessageDigest::sha256()).unwrap();
    let certificate = certificate.build();
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).unwrap();
    acceptor.set_certificate(&certificate).unwrap();
    acceptor.set_private_key(&key).unwrap();
    acceptor.check_private_key().unwrap();
    (acceptor.build(), certificate.to_pem().unwrap())
}

fn recorded_path(path: String, request: &str, stream: &mut impl Read) -> String {
    if path != GRAPHQL_PATH {
        return path;
    }
    let length = request
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
        .unwrap();
    assert!(length <= MAX_REQUEST_HEADER_BYTES);
    let mut body = vec![0_u8; length];
    stream.read_exact(&mut body).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let state = body["variables"]["states"][0].as_str().unwrap().to_ascii_lowercase();
    format!("{path}?state={state}")
}

struct TlsFixture {
    origin: String,
    root: Vec<u8>,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    stop: mpsc::Sender<()>,
    thread: std::thread::JoinHandle<Vec<String>>,
}

impl TlsFixture {
    fn start(
        token: &'static str,
        reply: impl Fn(&str, &str) -> (&'static str, Vec<u8>) + Send + 'static,
    ) -> Self {
        Self::start_accepting(vec![token], reply)
    }

    fn start_accepting(
        tokens: Vec<&'static str>,
        reply: impl Fn(&str, &str) -> (&'static str, Vec<u8>) + Send + 'static,
    ) -> Self {
        Self::start_with_status(tokens, move |path, origin| {
            let (content_type, body) = reply(path, origin);
            (StatusCode::OK, content_type, body)
        })
    }

    fn start_with_status(
        tokens: Vec<&'static str>,
        reply: impl Fn(&str, &str) -> (StatusCode, &'static str, Vec<u8>) + Send + 'static,
    ) -> Self {
        let (acceptor, root) = certificate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("https://localhost:{}", listener.local_addr().unwrap().port());
        let server_origin = origin.clone();
        let (stop, stopped) = mpsc::channel();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&requests);
        let thread = std::thread::spawn(move || {
            let deadline = Instant::now() + SERVER_TIMEOUT;
            let mut paths = Vec::new();
            while stopped.try_recv().is_err() {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let Ok(mut stream) = acceptor.accept(stream) else { continue };
                        let mut header = Vec::new();
                        let mut readable = true;
                        while readable && !header.ends_with(b"\r\n\r\n") {
                            assert!(header.len() < MAX_REQUEST_HEADER_BYTES);
                            let mut byte = [0_u8];
                            readable = stream.read_exact(&mut byte).is_ok();
                            header.push(byte[0]);
                        }
                        if !readable {
                            continue;
                        }
                        let request = String::from_utf8(header).unwrap();
                        let token =
                            tokens.iter().find(|token| request.contains(*token)).copied().unwrap();
                        let path = request
                            .lines()
                            .next()
                            .unwrap()
                            .split_whitespace()
                            .nth(1)
                            .unwrap()
                            .to_owned();
                        let path = recorded_path(path, &request, &mut stream);
                        let (status, content_type, body) = reply(&path, &server_origin);
                        observed.lock().unwrap().push((path.clone(), token.to_owned()));
                        let response = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        if stream
                            .write_all(response.as_bytes())
                            .and_then(|()| stream.write_all(&body))
                            .is_ok()
                        {
                            paths.push(path);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "TLS fixture timed out");
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("TLS fixture failed: {error}"),
                }
            }
            paths
        });
        Self { origin, root, requests, stop, thread }
    }

    fn finish(self) -> Vec<String> {
        self.stop.send(()).unwrap();
        self.thread.join().unwrap()
    }
}

#[derive(Default)]
struct ProviderCredentials(Mutex<HashMap<String, String>>);

impl ApiCredentialStore for ProviderCredentials {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken> {
        self.0
            .lock()
            .unwrap()
            .get(&scope.id())
            .map(|token| ApiToken::new(token.as_str()))
            .transpose()?
            .ok_or_else(|| Error::MissingCredential {
                host: scope.instance().origin().host().to_owned(),
                username: None,
            })
    }

    fn save(&self, scope: &AccountScope, _: &ApiToken) -> Result<()> {
        self.0.lock().unwrap().insert(scope.id(), PROVIDER_TOKEN.to_owned());
        Ok(())
    }

    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        self.0.lock().unwrap().remove(&scope.id());
        Ok(())
    }
}

struct ProviderHttp(Vec<u8>);

impl ProviderTransportFactory for ProviderHttp {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::new(ReqwestTransport::new(TransportConfig {
            trusted_root_pem: vec![self.0.clone()],
            ..TransportConfig::default()
        })?))
    }
}

fn provider_reply(path: &str, origin: &str) -> (&'static str, Vec<u8>) {
    let value = if path.starts_with("/api/v3/user") {
        serde_json::json!({"id": 1, "login": "fixture-user"})
    } else if path.starts_with("/api/v3/meta") {
        serde_json::json!({"installed_version": "3.21.0"})
    } else if path.starts_with("/api/v3/repos/team/repo/issues/9") {
        serde_json::json!({
            "number": 8, "state": "open", "title": "Wrong issue",
            "user": {"login": "author"},
            "html_url": format!("{origin}/team/repo/issues/8")
        })
    } else if path.starts_with("/api/v3/repos/team/repo/issues/7/comments") {
        serde_json::json!([{"body":"Review note","user":{"login":"reviewer"},"created_at":"2026-10-07T09:30:00Z"}])
    } else if path.starts_with("/api/v3/repos/team/repo/issues/7/timeline") {
        serde_json::json!([])
    } else if path.starts_with("/api/v3/repos/team/repo/issues/7") {
        serde_json::json!({
            "number": 7, "state": "open", "title": "Local issue",
            "user": {"login": "author"}, "comments": 1,
            "html_url": format!("{origin}/team/repo/issues/7")
        })
    } else if path.starts_with(GRAPHQL_PATH) {
        let (number, state, title) = if path.ends_with("state=closed") {
            (6, "CLOSED", "Closed issue")
        } else {
            (7, "OPEN", "Local issue")
        };
        serde_json::json!({"data": {
            "repository": {"databaseId": 42, "hasIssuesEnabled": true, "issues": {
                "nodes": [{
                    "number": number, "state": state, "title": title, "body": "",
                    "url": format!("{origin}/team/repo/issues/{number}"),
                    "updatedAt": "2026-10-07T09:30:00Z",
                    "author": {"__typename": "User", "login": "author"},
                    "assignedActors": {"nodes": [], "pageInfo": {"hasNextPage": false}},
                    "labels": {"nodes": [], "pageInfo": {"hasNextPage": false}},
                    "comments": {"totalCount": 0}
                }],
                "pageInfo": {"hasNextPage": false, "endCursor": null}
            }},
            "rateLimit": {"cost": 1}
        }})
    } else if path.starts_with("/api/v3/repos/team/repo") {
        serde_json::json!({
            "id": 42, "full_name": "team/repo", "fork": false,
            "default_branch": "main", "html_url": format!("{origin}/team/repo")
        })
    } else {
        panic!("unexpected provider path: {path}")
    };
    ("application/json", value.to_string().into_bytes())
}

#[tokio::test]
async fn provider_connect_restore_map_stateful_read_and_disconnect_use_injected_credentials_and_trust()
 {
    let fixture = TlsFixture::start(PROVIDER_TOKEN, provider_reply);
    let root = tempfile::tempdir().unwrap();
    let sql = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let credentials = Arc::new(ProviderCredentials::default());
    let http = Arc::new(ProviderHttp(fixture.root.clone()));
    let service = ProviderService::with_dependencies(
        Arc::clone(&sql),
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn ApiCredentialStore>,
        Arc::new(providers::oauth::secret::OsOAuthCredentialStore),
        http.clone(),
        SpendCaller::ManualRefresh,
    )
    .unwrap();
    let request = ProviderConnectRequest {
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::SelfHosted,
        api_origin: format!("{}/api/v3", fixture.origin),
        web_origin: fixture.origin.clone(),
        token: PROVIDER_TOKEN.to_owned(),
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
    };
    let transport: Arc<dyn HttpTransport> = Arc::new(
        ReqwestTransport::new(TransportConfig {
            trusted_root_pem: vec![fixture.root.clone()],
            ..TransportConfig::default()
        })
        .unwrap(),
    );
    let connected = service.connect_with_transport(request, transport).await.unwrap();
    assert_eq!(connected.login, "fixture-user");
    drop(service);
    let restored = ProviderService::with_dependencies(
        Arc::clone(&sql),
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn ApiCredentialStore>,
        Arc::new(providers::oauth::secret::OsOAuthCredentialStore),
        http.clone(),
        SpendCaller::ManualRefresh,
    )
    .unwrap();
    assert_eq!(restored.accounts().await.unwrap().accounts.len(), 1);
    let mapped = map_provider_repository_impl(
        &restored,
        connected.connection_id.clone(),
        "team/repo".to_owned(),
    )
    .await
    .unwrap();
    assert_eq!(mapped.full_path, "team/repo");
    let listed =
        list_provider_issues_impl(&restored, mapped.clone(), None, ProviderIssueState::Open)
            .await
            .unwrap();
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0].number, 7);
    let closed =
        list_provider_issues_impl(&restored, mapped.clone(), None, ProviderIssueState::Closed)
            .await
            .unwrap();
    assert_eq!(closed.items.len(), 1);
    assert_eq!(closed.items[0].number, 6);
    let shown = get_provider_issue_impl(&restored, mapped.clone(), 7).await.unwrap();
    assert_eq!(shown.title, "Local issue");
    assert_eq!(shown.details.as_ref().unwrap().comments.as_ref().unwrap().len(), 1);
    let hover_request_start = fixture.requests.lock().unwrap().len();
    let hovered = get_provider_reference_impl(&restored, mapped.clone(), 7, false).await.unwrap();
    let shared_types::provider::ProviderReferenceOutcome::Issue { issue } = hovered else {
        panic!("issue number must resolve to an issue");
    };
    assert_eq!(issue.title, "Local issue");
    assert!(issue.details.is_none());
    assert_eq!(issue.comment_count, Some(1));
    let hover_paths = fixture.requests.lock().unwrap()[hover_request_start..]
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        hover_paths,
        ["/api/v3/repos/team/repo".to_owned(), "/api/v3/repos/team/repo/issues/7".to_owned(),]
    );
    assert!(matches!(
        get_provider_issue_impl(&restored, mapped, 9).await.unwrap_err(),
        Error::Validation { .. }
    ));
    let headless = gitvane_core::provider_accounts::Session::open_with_dependencies(
        Arc::clone(&sql),
        &connected.connection_id,
        None,
        credentials.as_ref(),
        Arc::new(providers::oauth::secret::OsOAuthCredentialStore),
        Arc::new(providers::contract::time::SystemClock),
        http.as_ref(),
    )
    .await
    .unwrap();
    let mapped = headless.map("team/repo").await.unwrap();
    assert_eq!(
        list_provider_issues_impl(&headless, mapped.clone(), None, ProviderIssueState::Open)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(headless.issue(mapped, 7).await.unwrap().number, 7);
    restored.disconnect(&connected.connection_id).await.unwrap();
    assert!(restored.accounts().await.unwrap().accounts.is_empty());
    assert!(credentials.0.lock().unwrap().is_empty());
    let paths = fixture.finish();
    assert!(paths.iter().any(|path| path == "/api/graphql?state=open"));
    assert!(paths.iter().any(|path| path == "/api/graphql?state=closed"));
    assert!(paths.iter().any(|path| path.contains("/issues/7")));
    assert!(paths.iter().any(|path| path.contains("/issues/9")));
}

#[derive(Default)]
struct TrackerCredentials(Mutex<HashMap<String, String>>, AtomicUsize);

#[derive(Default)]
struct MemoryKeychain {
    records: Mutex<HashMap<(String, String), Vec<u8>>>,
    reads: AtomicUsize,
}

impl MemoryKeychain {
    fn identity(&self) -> (String, String, Vec<u8>) {
        let records = self.records.lock().unwrap();
        assert_eq!(records.len(), 1);
        let ((service, account), bytes) = records.iter().next().unwrap();
        (service.clone(), account.clone(), bytes.clone())
    }
}

impl Keychain for MemoryKeychain {
    fn read(
        &self,
        service: &str,
        account: &str,
    ) -> std::result::Result<Option<Vec<u8>>, keyring::Error> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.records.lock().unwrap().get(&(service.to_owned(), account.to_owned())).cloned())
    }

    fn write(
        &self,
        service: &str,
        account: &str,
        bytes: &[u8],
    ) -> std::result::Result<(), keyring::Error> {
        self.records
            .lock()
            .unwrap()
            .insert((service.to_owned(), account.to_owned()), bytes.to_vec());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> std::result::Result<(), keyring::Error> {
        self.records.lock().unwrap().remove(&(service.to_owned(), account.to_owned()));
        Ok(())
    }
}

impl TrackerCredentialStore for TrackerCredentials {
    fn load(&self, connection: &ValidatedTrackerConnection) -> Result<Option<ApiToken>> {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0
            .lock()
            .unwrap()
            .get(&connection.credential_account())
            .map(|token| ApiToken::new(token.as_str()))
            .transpose()
    }

    fn save(&self, connection: &ValidatedTrackerConnection, token: &ApiToken) -> Result<()> {
        let saved = if credential_fingerprint(token)
            == credential_fingerprint(&ApiToken::new(TRACKER_TOKEN)?)
        {
            TRACKER_TOKEN
        } else if credential_fingerprint(token)
            == credential_fingerprint(&ApiToken::new(ROTATED_TRACKER_TOKEN)?)
        {
            ROTATED_TRACKER_TOKEN
        } else {
            return Err(Error::Validation { reason: "unexpected tracker credential".to_owned() });
        };
        self.0.lock().unwrap().insert(connection.credential_account(), saved.to_owned());
        Ok(())
    }

    fn disconnect(&self, connection: &ValidatedTrackerConnection) -> Result<()> {
        self.0.lock().unwrap().remove(&connection.credential_account());
        Ok(())
    }
}

struct PausedTrackerCredentials {
    saved: TrackerCredentials,
    saved_signal: Mutex<Option<mpsc::Sender<()>>>,
    resume: Mutex<mpsc::Receiver<()>>,
}

impl TrackerCredentialStore for PausedTrackerCredentials {
    fn load(&self, connection: &ValidatedTrackerConnection) -> Result<Option<ApiToken>> {
        self.saved.load(connection)
    }

    fn save(&self, connection: &ValidatedTrackerConnection, token: &ApiToken) -> Result<()> {
        self.saved.save(connection, token)?;
        self.saved_signal.lock().unwrap().take().unwrap().send(()).unwrap();
        self.resume.lock().unwrap().recv().unwrap();
        Ok(())
    }

    fn disconnect(&self, connection: &ValidatedTrackerConnection) -> Result<()> {
        self.saved.disconnect(connection)
    }
}

struct CredentialMutationPause {
    entered: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
    fail_after_save: bool,
}

#[derive(Default)]
struct PausedBeforeSaveCredentials {
    saved: TrackerCredentials,
    pause: Mutex<Option<CredentialMutationPause>>,
}

impl TrackerCredentialStore for PausedBeforeSaveCredentials {
    fn load(&self, connection: &ValidatedTrackerConnection) -> Result<Option<ApiToken>> {
        self.saved.load(connection)
    }

    fn save(&self, connection: &ValidatedTrackerConnection, token: &ApiToken) -> Result<()> {
        let pause = self.pause.lock().unwrap().take();
        if let Some(pause) = pause {
            pause.entered.send(()).unwrap();
            pause.resume.recv_timeout(SERVER_TIMEOUT).unwrap();
            self.saved.save(connection, token)?;
            if pause.fail_after_save {
                return Err(Error::Validation { reason: MUTATION_SAVE_FAILURE.to_owned() });
            }
            return Ok(());
        }
        self.saved.save(connection, token)
    }

    fn disconnect(&self, connection: &ValidatedTrackerConnection) -> Result<()> {
        self.saved.disconnect(connection)
    }
}

struct TrackerHttp(Vec<u8>);

struct CountingTrackerHttp {
    root: Vec<u8>,
    constructions: AtomicUsize,
}

impl TrackerHttpClient for CountingTrackerHttp {
    fn client(
        &self,
        connection: ValidatedTrackerConnection,
        token: ApiToken,
    ) -> Result<TrackerClient> {
        self.constructions.fetch_add(1, Ordering::SeqCst);
        TrackerHttp(self.root.clone()).client(connection, token)
    }
}

impl TrackerHttpClient for TrackerHttp {
    fn client(
        &self,
        connection: ValidatedTrackerConnection,
        token: ApiToken,
    ) -> Result<TrackerClient> {
        TrackerClient::with_trust_roots(
            connection,
            token,
            TrackerTrustRoots::from_pem(vec![self.0.clone()])?,
        )
    }
}

struct MultiTrackerHttp(Vec<Vec<u8>>);

impl TrackerHttpClient for MultiTrackerHttp {
    fn client(
        &self,
        connection: ValidatedTrackerConnection,
        token: ApiToken,
    ) -> Result<TrackerClient> {
        TrackerClient::with_trust_roots(
            connection,
            token,
            TrackerTrustRoots::from_pem(self.0.clone())?,
        )
    }
}

fn tracker_reply(path: &str, origin: &str) -> (&'static str, Vec<u8>) {
    if path.starts_with("/asset.png") {
        return ("image/png", PNG.to_vec());
    }
    let issue = serde_json::json!({
        "idReadable": "NGG-7", "summary": "Tracker issue", "resolved": null,
        "project": {"shortName": "NGG", "name": "GitVane", "iconUrl": format!("{origin}/asset.png")}
    });
    let value = if path.starts_with("/api/users/me") {
        serde_json::json!({"login": "fixture-user"})
    } else if path.starts_with("/api/issues/NGG-7") {
        issue
    } else if path.starts_with("/api/issues?") {
        serde_json::json!([issue])
    } else {
        panic!("unexpected tracker path: {path}")
    };
    ("application/json", value.to_string().into_bytes())
}

fn tracker_issue_reply(path: &str, _origin: &str) -> (&'static str, Vec<u8>) {
    let value = if path.starts_with("/api/users/me") {
        serde_json::json!({"login": "fixture-user"})
    } else if let Some(issue_id) = path.strip_prefix("/api/issues/") {
        let issue_id = issue_id.split('?').next().unwrap();
        serde_json::json!({
            "idReadable": issue_id, "summary": "Tracker issue", "resolved": null,
            "project": {"shortName": "NGG", "name": "GitVane"}
        })
    } else {
        panic!("unexpected tracker path: {path}")
    };
    ("application/json", value.to_string().into_bytes())
}

fn tracker_project_reply(path: &str, origin: &str, project: &str) -> (&'static str, Vec<u8>) {
    if path.starts_with("/api/admin/projects") {
        return (
            "application/json",
            serde_json::json!([{"shortName": project}]).to_string().into_bytes(),
        );
    }
    tracker_issue_reply(path, origin)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tracker_connect_disconnect_across_store_instances_keeps_credentials_in_sync() {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start(TRACKER_TOKEN, tracker_reply);
    let root = tempfile::tempdir().unwrap();
    let connector_store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let remover_store = Arc::new(store::open_peer_sql_store(root.path()).unwrap());
    let (saved_signal, saved) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let credentials = Arc::new(PausedTrackerCredentials {
        saved: TrackerCredentials::default(),
        saved_signal: Mutex::new(Some(saved_signal)),
        resume: Mutex::new(resumed),
    });
    let connector = TrackerService::with_dependencies(
        connector_store,
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let remover = TrackerService::with_dependencies(
        Arc::clone(&remover_store),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let connection = TrackerConnection {
        connection_id: "racing-tracker".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Racing tracker".to_owned(),
        source: Default::default(),
    };
    let connecting_connection = connection.clone();
    let connecting = tokio::spawn(async move {
        connect_impl(&connector, connecting_connection, TRACKER_TOKEN.to_owned()).await
    });
    tokio::task::spawn_blocking(move || saved.recv_timeout(SERVER_TIMEOUT)).await.unwrap().unwrap();
    let disconnecting_connection = connection.clone();
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut disconnecting = tokio::spawn(async move {
        started.send(()).unwrap();
        disconnect_impl(&remover, disconnecting_connection).await
    });
    ready.await.unwrap();
    assert!(tokio::time::timeout(TRACKER_LOCK_WAIT, &mut disconnecting).await.is_err());
    resume.send(()).unwrap();
    assert!(matches!(connecting.await.unwrap().unwrap(), TrackerPersistence::Connected(_)));
    disconnecting.await.unwrap().unwrap();
    assert!(
        store::get_tracker_connection(&remover_store, &connection.connection_id).unwrap().is_none()
    );
    assert!(
        credentials.load(&ValidatedTrackerConnection::new(&connection).unwrap()).unwrap().is_none()
    );
    fixture.finish();
}

async fn admitted_bindings(
    store: Arc<store::SqlStore>,
    path: String,
) -> Result<Vec<RepositoryTrackerBinding>> {
    store::get_repository_tracker_bindings(&store, Path::new(&path))
}

#[derive(Debug)]
struct PreviewTestError {
    _error: Error,
}

impl From<Error> for PreviewTestError {
    fn from(error: Error) -> Self {
        Self { _error: error }
    }
}

impl From<&Error> for PreviewTestError {
    fn from(error: &Error) -> Self {
        Self { _error: error.clone() }
    }
}

impl std::fmt::Display for PreviewTestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self._error)
    }
}

impl std::error::Error for PreviewTestError {}

async fn preview_test(
    service: &TrackerService,
    path: &str,
    connection_id: &str,
    issue_id: &str,
) -> std::result::Result<TrackerIssueOutcome, PreviewTestError> {
    preview_admitted(
        service,
        path.to_owned(),
        connection_id.to_owned(),
        issue_id.to_owned(),
        |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await
}

async fn memo_preview_test(
    service: &TrackerService,
    path: &str,
    connection_id: &str,
    issue_id: &str,
    request_id: &str,
    admissions: Arc<AtomicUsize>,
) -> std::result::Result<TrackerIssueOutcome, PreviewTestError> {
    preview_request_admitted(
        service,
        path.to_owned(),
        connection_id.to_owned(),
        issue_id.to_owned(),
        request_id.to_owned(),
        move |store, path| async move {
            admissions.fetch_add(1, Ordering::SeqCst);
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await
}

fn preview_operations(
    path: &str,
    connection_id: &str,
    issue_id: &str,
    request_prefix: &str,
) -> [TrackerPreviewOperation; PREVIEW_OPERATION_COUNT] {
    [
        TrackerPreviewOperation::Lookup {
            repo_path: path.to_owned(),
            connection_id: connection_id.to_owned(),
            issue_id: issue_id.to_owned(),
            request_id: Some(format!("{request_prefix}-lookup")),
        },
        TrackerPreviewOperation::Warm {
            repo_path: path.to_owned(),
            connection_id: connection_id.to_owned(),
            issue_ids: vec![issue_id.to_owned()],
            request_id: format!("{request_prefix}-warm"),
        },
        TrackerPreviewOperation::Refresh {
            repo_path: path.to_owned(),
            connection_id: connection_id.to_owned(),
            issue_id: issue_id.to_owned(),
            request_id: format!("{request_prefix}-refresh"),
        },
    ]
}

fn preview_outcomes(result: TrackerPreviewResult) -> Vec<TrackerIssueOutcome> {
    match result {
        TrackerPreviewResult::Preview(outcome) => vec![outcome],
        TrackerPreviewResult::Warmed(outcomes) | TrackerPreviewResult::Sourced(outcomes) => {
            outcomes
        }
        TrackerPreviewResult::Cancelled => panic!("unexpected preview cancellation result"),
    }
}

#[derive(Clone, Copy)]
enum CredentialMutationCompletion {
    Success,
    Failure,
    Cancelled,
}

async fn assert_paused_credential_mutation_fences_preview(
    completion: CredentialMutationCompletion,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start_accepting(
        vec![TRACKER_TOKEN, ROTATED_TRACKER_TOKEN],
        tracker_issue_reply,
    );
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("workdir missing")?.to_str().ok_or("invalid path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let peer_sql = Arc::new(store::open_peer_sql_store(root.path())?);
    let credentials = Arc::new(PausedBeforeSaveCredentials::default());
    let primary = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let peer = TrackerService::with_dependencies(
        peer_sql,
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let connection = TrackerConnection {
        connection_id: "paused-credential-mutation".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&primary, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let admissions = Arc::new(AtomicUsize::new(0));
    assert!(matches!(
        memo_preview_test(
            &primary,
            path,
            &connection.connection_id,
            "NGG-7",
            "mutation-prime",
            Arc::clone(&admissions),
        )
        .await?,
        TrackerIssueOutcome::Found { .. }
    ));
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    let issue_requests = || {
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.starts_with("/api/issues"))
            .cloned()
            .collect::<Vec<_>>()
    };
    let primed = issue_requests();
    assert_eq!(primed.len(), 1);
    assert!(primed.iter().all(|(_, token)| token == TRACKER_TOKEN));
    let (resume, mutation) = if matches!(completion, CredentialMutationCompletion::Cancelled) {
        let (entered, started) = tokio::sync::oneshot::channel();
        let updating = Arc::clone(&credentials);
        let update_store = peer.store();
        let edited_connection = connection.clone();
        let mutation = tokio::spawn(async move {
            let connection_id = edited_connection.connection_id.clone();
            let update = tokio::task::spawn_blocking(move || {
                store::begin_tracker_credential_update(&update_store, &connection_id)
            })
            .await
            .unwrap()?;
            let guard = Arc::new(update);
            updating.save_guarded(
                &ValidatedTrackerConnection::new(&edited_connection)?,
                &ApiToken::new(ROTATED_TRACKER_TOKEN)?,
                Arc::clone(&guard) as Arc<dyn Send + Sync>,
            )?;
            entered.send(()).unwrap();
            let result = std::future::pending::<Result<TrackerPersistence>>().await;
            drop(guard);
            result
        });
        tokio::time::timeout(SERVER_TIMEOUT, started).await??;
        (None, mutation)
    } else {
        let (entered, started) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        *credentials.pause.lock().unwrap() = Some(CredentialMutationPause {
            entered,
            resume: release,
            fail_after_save: matches!(completion, CredentialMutationCompletion::Failure),
        });
        let edited_connection = connection.clone();
        let mutation = tokio::spawn(async move {
            connect_impl(&peer, edited_connection, ROTATED_TRACKER_TOKEN.to_owned()).await
        });
        tokio::task::spawn_blocking(move || started.recv_timeout(SERVER_TIMEOUT)).await??;
        (Some(resume), mutation)
    };
    let mut rejected = 0;
    for operation in preview_operations(path, &connection.connection_id, "NGG-7", "mutation-paused")
    {
        let result = tokio::time::timeout(
            MUTATION_PREVIEW_TIMEOUT,
            issue_previews::execute(&primary, operation, |store, path| async move {
                admitted_bindings(store, path).await.map_err(PreviewTestError::from)
            }),
        )
        .await??;
        let outcomes = preview_outcomes(result);
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes.iter().all(|outcome| matches!(
            outcome,
            TrackerIssueOutcome::Unavailable {
                reason: shared_types::TrackerUnavailableReason::ConnectionUnavailable,
                ..
            }
        )));
        rejected += 1;
    }
    assert_eq!(rejected, PREVIEW_OPERATION_COUNT);
    assert_eq!(issue_requests(), primed);
    if matches!(completion, CredentialMutationCompletion::Cancelled) {
        mutation.abort();
    }
    if let Some(resume) = resume {
        resume.send(())?;
    }
    let result = tokio::time::timeout(SERVER_TIMEOUT, mutation).await?;
    match completion {
        CredentialMutationCompletion::Success => {
            assert!(matches!(result??, TrackerPersistence::Connected(_)));
        }
        CredentialMutationCompletion::Failure => {
            assert!(
                matches!(result?, Err(Error::Validation { reason }) if reason == MUTATION_SAVE_FAILURE)
            );
        }
        CredentialMutationCompletion::Cancelled => {
            assert!(result.is_err_and(|error| error.is_cancelled()));
        }
    }
    assert!(matches!(
        memo_preview_test(
            &primary,
            path,
            &connection.connection_id,
            "NGG-7",
            "mutation-completed",
            Arc::clone(&admissions),
        )
        .await?,
        TrackerIssueOutcome::Found { .. }
    ));
    let requests = issue_requests();
    assert_eq!(requests.len(), primed.len() + 1);
    assert_eq!(requests.iter().filter(|(_, token)| token == TRACKER_TOKEN).count(), primed.len());
    assert_eq!(requests.iter().filter(|(_, token)| token == ROTATED_TRACKER_TOKEN).count(), 1);
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn successful_credential_mutation_fences_cached_preview_before_save()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_paused_credential_mutation_fences_preview(CredentialMutationCompletion::Success).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_credential_mutation_discards_previous_preview_credentials()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_paused_credential_mutation_fences_preview(CredentialMutationCompletion::Failure).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_credential_mutation_discards_previous_preview_credentials()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_paused_credential_mutation_fences_preview(CredentialMutationCompletion::Cancelled).await
}

#[tokio::test]
async fn preview_binding_memo_is_scoped_by_repository_and_sync_generation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let first_repo = git2::Repository::init(root.path().join("first"))?;
    let second_repo = git2::Repository::init(root.path().join("second"))?;
    let first_path = first_repo
        .workdir()
        .ok_or("first workdir missing")?
        .to_str()
        .ok_or("invalid first path")?;
    let second_path = second_repo
        .workdir()
        .ok_or("second workdir missing")?
        .to_str()
        .ok_or("invalid second path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let connection = TrackerConnection {
        connection_id: "binding-memo".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    store::put_tracker_connection(&sql, &connection)?;
    let first_binding = RepositoryTrackerBinding {
        repository_path: first_path.to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    let second_binding = RepositoryTrackerBinding {
        repository_path: second_path.to_owned(),
        ..first_binding.clone()
    };
    store::put_repository_tracker_binding(&sql, &first_binding)?;
    store::put_repository_tracker_binding(&sql, &second_binding)?;
    let service = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
    );
    let admissions = Arc::new(AtomicUsize::new(0));
    for (index, issue_id) in ["NGG-1", "NGG-2"].iter().enumerate() {
        let request_id = format!("memo-first-{index}");
        assert!(matches!(
            memo_preview_test(
                &service,
                first_path,
                &connection.connection_id,
                issue_id,
                &request_id,
                Arc::clone(&admissions)
            )
            .await?,
            TrackerIssueOutcome::SignInRequired { .. }
        ));
    }
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    assert!(matches!(
        memo_preview_test(
            &service,
            second_path,
            &connection.connection_id,
            "NGG-3",
            "memo-second",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::SignInRequired { .. }
    ));
    assert_eq!(admissions.load(Ordering::SeqCst), 2);
    service.refresh_project_lists(std::slice::from_ref(&first_binding)).await?;
    assert!(matches!(
        memo_preview_test(
            &service,
            first_path,
            &connection.connection_id,
            "NGG-4",
            "memo-synced",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::SignInRequired { .. }
    ));
    assert_eq!(admissions.load(Ordering::SeqCst), 3);
    put_binding_admitted(
        &service,
        RepositoryTrackerBinding { prefixes: vec!["PC".to_owned()], ..first_binding },
        |store, binding| async move {
            put_binding_impl(&store, &binding).map_err(PreviewTestError::from)
        },
    )
    .await?;
    assert!(
        memo_preview_test(
            &service,
            first_path,
            &connection.connection_id,
            "NGG-5",
            "memo-removed-prefix",
            Arc::clone(&admissions)
        )
        .await
        .is_err()
    );
    assert_eq!(admissions.load(Ordering::SeqCst), 4);
    assert!(matches!(
        memo_preview_test(
            &service,
            first_path,
            &connection.connection_id,
            "PC-5",
            "memo-new-prefix",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::SignInRequired { .. }
    ));
    assert_eq!(admissions.load(Ordering::SeqCst), 5);
    Ok(())
}

async fn assert_peer_removed_memo_is_invalidated(
    retain_other_connection: bool,
    refresh: bool,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("workdir missing")?.to_str().ok_or("invalid path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let peer_sql = Arc::new(store::open_peer_sql_store(root.path())?);
    let connection = TrackerConnection {
        connection_id: "removed-memo".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    store::put_tracker_connection(&sql, &connection)?;
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    if retain_other_connection {
        let remaining =
            TrackerConnection { connection_id: "remaining-memo".to_owned(), ..connection.clone() };
        store::put_tracker_connection(&sql, &remaining)?;
        store::put_repository_tracker_binding(
            &sql,
            &RepositoryTrackerBinding {
                repository_path: path.to_owned(),
                connection_id: remaining.connection_id,
                prefixes: vec!["PC".to_owned()],
            },
        )?;
    }
    let initial = admitted_bindings(Arc::clone(&sql), path.to_owned()).await?;
    assert!(!initial.is_empty());
    assert_eq!(initial.len(), 1 + usize::from(retain_other_connection));
    let primary = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
    );
    let peer = TrackerService::with_dependencies(
        peer_sql,
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
    );
    let admissions = AtomicUsize::new(0);
    let admit = |store, path| {
        admissions.fetch_add(1, Ordering::SeqCst);
        async move { admitted_bindings(store, path).await.map_err(PreviewTestError::from) }
    };
    for request_id in ["memo-prime", "memo-hit"] {
        let result = issue_previews::execute(
            &primary,
            TrackerPreviewOperation::Lookup {
                repo_path: path.to_owned(),
                connection_id: connection.connection_id.clone(),
                issue_id: "NGG-7".to_owned(),
                request_id: Some(request_id.to_owned()),
            },
            admit,
        )
        .await?
        .into_preview()?;
        assert!(matches!(result, TrackerIssueOutcome::SignInRequired { .. }));
    }
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    remove_binding_admitted(
        &peer,
        path.to_owned(),
        connection.connection_id.clone(),
        |store, path, connection_id| async move {
            store::remove_repository_tracker_binding(&store, Path::new(&path), &connection_id)
        },
    )
    .await?;
    let candidates = admitted_bindings(Arc::clone(&sql), path.to_owned()).await?;
    assert_eq!(candidates.len() + 1, initial.len());
    if refresh {
        primary.refresh_project_lists(&candidates).await?;
    }
    let operations = [
        TrackerPreviewOperation::Lookup {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            issue_id: "NGG-7".to_owned(),
            request_id: Some("memo-after-sync".to_owned()),
        },
        TrackerPreviewOperation::Warm {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            issue_ids: vec!["NGG-7".to_owned()],
            request_id: "warm-after-sync".to_owned(),
        },
        TrackerPreviewOperation::Refresh {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            issue_id: "NGG-7".to_owned(),
            request_id: "refresh-after-sync".to_owned(),
        },
    ];
    let before = admissions.load(Ordering::SeqCst);
    assert!(before >= 1);
    let mut refusals = 0;
    for operation in operations {
        let result = issue_previews::execute(&primary, operation, admit).await;
        assert!(matches!(
            result,
            Err(PreviewTestError { _error: Error::Validation { reason } })
                if reason == "issue prefix is not configured for this repository"
        ));
        refusals += 1;
    }
    assert_eq!(admissions.load(Ordering::SeqCst) - before, 3);
    assert!(refusals >= 3);
    if retain_other_connection {
        let remaining = issue_previews::execute(
            &primary,
            TrackerPreviewOperation::Lookup {
                repo_path: path.to_owned(),
                connection_id: "remaining-memo".to_owned(),
                issue_id: "PC-7".to_owned(),
                request_id: Some("memo-retained-peer".to_owned()),
            },
            admit,
        )
        .await?
        .into_preview()?;
        assert!(matches!(remaining, TrackerIssueOutcome::SignInRequired { .. }));
    }
    Ok(())
}

#[tokio::test]
async fn dispatcher_sync_with_empty_candidates_revokes_peer_removed_memo()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_peer_removed_memo_is_invalidated(false, true).await
}

#[tokio::test]
async fn dispatcher_sync_with_remaining_connection_revokes_peer_removed_memo()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_peer_removed_memo_is_invalidated(true, true).await
}

#[tokio::test]
async fn dispatcher_without_sync_revokes_peer_removed_memo()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_peer_removed_memo_is_invalidated(false, false).await
}

#[tokio::test]
async fn dispatcher_without_sync_retains_other_connection_after_peer_removal()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_peer_removed_memo_is_invalidated(true, false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatcher_empty_sync_fences_first_admission_in_flight()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture =
        TlsFixture::start(TRACKER_TOKEN, |path, origin| tracker_project_reply(path, origin, "NGG"));
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("workdir missing")?.to_str().ok_or("invalid path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let peer = store::open_peer_sql_store(root.path())?;
    let service = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let connection = TrackerConnection {
        connection_id: "sync-in-flight".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&service, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let syncing_service = &service;
    let peer_store = &peer;
    let syncing_id = connection.connection_id.clone();
    let outcome = issue_previews::execute(
        &service,
        TrackerPreviewOperation::Lookup {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            issue_id: "NGG-7".to_owned(),
            request_id: Some("in-flight-sync".to_owned()),
        },
        move |store, path| async move {
            let captured = admitted_bindings(store, path.clone()).await?;
            assert!(!captured.is_empty());
            store::remove_repository_tracker_binding(peer_store, Path::new(&path), &syncing_id)?;
            let current = store::get_repository_tracker_bindings(peer_store, Path::new(&path))?;
            assert_eq!(current.len() + 1, captured.len());
            syncing_service.refresh_project_lists(&current).await?;
            Ok::<_, PreviewTestError>(captured)
        },
    )
    .await?
    .into_preview()?;
    assert!(matches!(
        outcome,
        TrackerIssueOutcome::Unavailable {
            reason: shared_types::TrackerUnavailableReason::ConnectionUnavailable,
            ..
        }
    ));
    {
        let requests = fixture.requests.lock().map_err(|_| "requests unavailable")?;
        assert!(!requests.is_empty());
        assert!(requests.iter().all(|(path, _)| path.starts_with("/api/users/me")));
    }
    let next = issue_previews::execute(
        &service,
        TrackerPreviewOperation::Lookup {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id,
            issue_id: "NGG-7".to_owned(),
            request_id: Some("after-in-flight-sync".to_owned()),
        },
        |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await;
    assert!(matches!(next, Err(PreviewTestError { _error: Error::Validation { .. } })));
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_cache_and_client_memo_avoid_repeated_credentials_and_construction()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start(TRACKER_TOKEN, tracker_issue_reply);
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("repository has no workdir")?.to_str().ok_or("invalid path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let credentials = Arc::new(TrackerCredentials::default());
    let http = Arc::new(CountingTrackerHttp {
        root: fixture.root.clone(),
        constructions: AtomicUsize::new(0),
    });
    let service = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::clone(&http) as Arc<dyn TrackerHttpClient>,
    );
    let connection = TrackerConnection {
        connection_id: "memo-test".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&service, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    let binding = RepositoryTrackerBinding {
        repository_path: path.to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    store::put_repository_tracker_binding(&sql, &binding)?;
    assert!(matches!(
        preview_test(&service, path, &connection.connection_id, "NGG-7").await?,
        TrackerIssueOutcome::Found { .. }
    ));
    let read_count = credentials.1.load(Ordering::SeqCst);
    let client_count = http.constructions.load(Ordering::SeqCst);
    let issue_fetch_count = || {
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.starts_with("/api/issues/"))
            .count()
    };
    let fetch_count = issue_fetch_count();
    assert!(read_count >= 1);
    assert!(client_count >= 1);
    assert!(fetch_count >= 1);
    assert!(matches!(
        preview_test(&service, path, &connection.connection_id, "NGG-7").await?,
        TrackerIssueOutcome::Found { .. }
    ));
    assert_eq!(credentials.1.load(Ordering::SeqCst), read_count);
    assert_eq!(http.constructions.load(Ordering::SeqCst), client_count);
    assert_eq!(issue_fetch_count(), fetch_count);
    assert!(matches!(
        preview_test(&service, path, &connection.connection_id, "NGG-8").await?,
        TrackerIssueOutcome::Found { .. }
    ));
    assert_eq!(credentials.1.load(Ordering::SeqCst), read_count);
    assert_eq!(http.constructions.load(Ordering::SeqCst), client_count);
    assert_eq!(issue_fetch_count(), fetch_count + 1);
    service.refresh_project_lists(&[binding]).await?;
    assert!(matches!(
        preview_test(&service, path, &connection.connection_id, "NGG-7").await?,
        TrackerIssueOutcome::Found { .. }
    ));
    assert_eq!(credentials.1.load(Ordering::SeqCst), read_count + 1);
    assert_eq!(http.constructions.load(Ordering::SeqCst), client_count + 1);
    assert_eq!(issue_fetch_count(), fetch_count + 2);
    let refreshed = issue_previews::execute(
        &service,
        TrackerPreviewOperation::Refresh {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id,
            issue_id: "NGG-7".to_owned(),
            request_id: "refresh-memo-test".to_owned(),
        },
        |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await?
    .into_preview()?;
    assert!(matches!(refreshed, TrackerIssueOutcome::Found { .. }));
    assert_eq!(issue_fetch_count(), fetch_count + 2);
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detected_project_cache_hit_avoids_reloading_credentials()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture =
        TlsFixture::start(TRACKER_TOKEN, |path, origin| tracker_project_reply(path, origin, "NGG"));
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("repository has no workdir")?.to_str().ok_or("invalid path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let credentials = Arc::new(TrackerCredentials::default());
    let service = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let connection = TrackerConnection {
        connection_id: "detected-memo-test".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&service, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    let binding = RepositoryTrackerBinding {
        repository_path: path.to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    let mut initial_reads = 0;
    for attempt in 0..2 {
        let candidate = binding.clone();
        assert!(matches!(
            preview_admitted(
                &service,
                path.to_owned(),
                connection.connection_id.clone(),
                "NGG-7".to_owned(),
                move |_store, _path| async move {
                    Ok::<Vec<RepositoryTrackerBinding>, PreviewTestError>(vec![candidate])
                },
            )
            .await?,
            TrackerIssueOutcome::Found { .. }
        ));
        if attempt == 0 {
            initial_reads = credentials.1.load(Ordering::SeqCst);
            assert!(initial_reads >= 1);
        } else {
            assert_eq!(credentials.1.load(Ordering::SeqCst), initial_reads);
        }
    }
    let project_fetches = fixture
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with("/api/admin/projects"))
        .count();
    assert_eq!(project_fetches, 1);
    fixture.finish();
    Ok(())
}

async fn assert_new_detected_prefix_refreshes_memo(
    batch: bool,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start(TRACKER_TOKEN, |path, origin| {
        let issue = |issue_id: &str| {
            let (prefix, _) = issue_id.split_once('-').unwrap();
            serde_json::json!({
                "idReadable": issue_id, "summary": "Detected issue", "resolved": null,
                "project": {"shortName": prefix, "name": prefix}
            })
        };
        let value = if path.starts_with("/api/admin/projects") {
            serde_json::json!([{"shortName": "NGG"}, {"shortName": "PC"}])
        } else if path.starts_with("/api/issues?") {
            serde_json::json!([issue("PC-8")])
        } else if let Some(issue_id) = path.strip_prefix("/api/issues/") {
            issue(issue_id.split('?').next().unwrap())
        } else {
            return tracker_issue_reply(path, origin);
        };
        ("application/json", value.to_string().into_bytes())
    });
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("workdir missing")?.to_str().ok_or("invalid path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let service = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let connection = TrackerConnection {
        connection_id: "new-detected-prefix".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&service, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    let candidate = RepositoryTrackerBinding {
        repository_path: path.to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    let admissions = Arc::new(AtomicUsize::new(0));
    let priming_admissions = Arc::clone(&admissions);
    let first = candidate.clone();
    assert!(matches!(
        preview_request_admitted(
            &service,
            path.to_owned(),
            connection.connection_id.clone(),
            "NGG-7".to_owned(),
            "detected-prefix-prime".to_owned(),
            move |_store, _path| async move {
                priming_admissions.fetch_add(1, Ordering::SeqCst);
                Ok::<_, PreviewTestError>(vec![first])
            },
        )
        .await?,
        TrackerIssueOutcome::Found { .. }
    ));
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    let candidate =
        RepositoryTrackerBinding { prefixes: vec!["NGG".to_owned(), "PC".to_owned()], ..candidate };
    let discovered = service.verify_detected_bindings(path, vec![candidate.clone()], true).await?;
    assert_eq!(discovered.bindings.len(), 1);
    assert_eq!(discovered.bindings[0].prefixes, ["NGG", "PC"]);
    let next_admissions = Arc::clone(&admissions);
    let operation = if batch {
        TrackerPreviewOperation::Warm {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            issue_ids: vec!["NGG-7".to_owned(), "PC-8".to_owned()],
            request_id: "detected-prefix-warm".to_owned(),
        }
    } else {
        TrackerPreviewOperation::Lookup {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            issue_id: "PC-8".to_owned(),
            request_id: Some("detected-prefix-hover".to_owned()),
        }
    };
    let result = issue_previews::execute(&service, operation, move |_store, _path| async move {
        next_admissions.fetch_add(1, Ordering::SeqCst);
        Ok::<_, PreviewTestError>(vec![candidate])
    })
    .await?;
    let outcomes = preview_outcomes(result);
    assert_eq!(outcomes.len(), 1 + usize::from(batch));
    assert!(outcomes.iter().all(|outcome| matches!(outcome, TrackerIssueOutcome::Found { .. })));
    let issue_ids: Vec<_> = outcomes
        .iter()
        .map(|outcome| match outcome {
            TrackerIssueOutcome::Found { issue } => issue.issue_id.as_str(),
            _ => panic!("detected preview missing"),
        })
        .collect();
    if batch {
        assert_eq!(issue_ids, ["NGG-7", "PC-8"]);
    } else {
        assert_eq!(issue_ids, ["PC-8"]);
    }
    assert_eq!(admissions.load(Ordering::SeqCst), 2);
    let requests = fixture.requests.lock().unwrap().clone();
    assert!(requests.len() >= 3);
    assert_eq!(
        requests.iter().filter(|(path, _)| path.starts_with("/api/admin/projects")).count(),
        1
    );
    let issue_fetches = requests.iter().filter(|(path, _)| path.starts_with("/api/issues")).count();
    assert_eq!(issue_fetches, 2);
    let invalid = RepositoryTrackerBinding {
        repository_path: path.to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["MISSING".to_owned()],
    };
    assert!(matches!(
        preview_request_admitted(
            &service,
            path.to_owned(),
            connection.connection_id,
            "MISSING-9".to_owned(),
            "detected-prefix-unverified".to_owned(),
            move |_store, _path| async move { Ok::<_, PreviewTestError>(vec![invalid]) },
        )
        .await,
        Err(PreviewTestError { _error: Error::Validation { .. } })
    ));
    assert_eq!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.starts_with("/api/issues"))
            .count(),
        issue_fetches
    );
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn newly_detected_prefix_is_admitted_after_hover_memo_creation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_new_detected_prefix_refreshes_memo(false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_prefix_batch_readmits_new_prefix_after_memo_creation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_new_detected_prefix_refreshes_memo(true).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batch_preview_preserves_missing_keys_with_one_provider_fetch()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start(TRACKER_TOKEN, tracker_reply);
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("repository has no workdir")?.to_str().ok_or("invalid path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let service = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let connection = TrackerConnection {
        connection_id: "batch-test".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&service, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let outcomes = issue_previews::execute(
        &service,
        TrackerPreviewOperation::Warm {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id,
            issue_ids: vec!["NGG-7".to_owned(), "NGG-8".to_owned()],
            request_id: "batch-test-request".to_owned(),
        },
        |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await?
    .into_warmed()?;
    assert_eq!(outcomes.len(), 2);
    assert!(
        matches!(&outcomes[0], TrackerIssueOutcome::Found { issue } if issue.issue_id == "NGG-7")
    );
    assert!(
        matches!(&outcomes[1], TrackerIssueOutcome::NotFound { issue_id, .. } if issue_id == "NGG-8")
    );
    let fetch_count = fixture
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with("/api/issues?"))
        .count();
    assert_eq!(fetch_count, 1);
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatcher_warm_hover_then_select_loads_full_comments_once()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let comments: Vec<_> = (0..DISPATCH_DETAIL_COMMENT_COUNT)
        .map(|index| {
            serde_json::json!({
                "text": format!("Reply {index}"),
                "created": 1_800_000_000_000_u64 + index as u64,
                "author": {"login": "reviewer"}
            })
        })
        .collect();
    let fixture = TlsFixture::start(TRACKER_TOKEN, move |path, origin| {
        let issue = serde_json::json!({
            "idReadable": "NGG-7", "summary": "Partial comments", "resolved": null,
            "project": {"shortName": "NGG", "name": "GitVane"},
            "description": "Issue body", "commentsCount": DISPATCH_DETAIL_COMMENT_COUNT,
            "comments": &comments[..1]
        });
        let body = if path.starts_with("/api/issues/NGG-7/comments?") {
            serde_json::json!(&comments)
        } else if path.starts_with("/api/issues/NGG-7?") {
            issue
        } else if path.starts_with("/api/issues?") {
            serde_json::json!([issue])
        } else {
            return tracker_reply(path, origin);
        };
        ("application/json", body.to_string().into_bytes())
    });
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("workdir missing")?.to_str().ok_or("invalid path")?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let service = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let connection = TrackerConnection {
        connection_id: "dispatcher-full-detail".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&service, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let admit = |store, path| async move {
        admitted_bindings(store, path).await.map_err(PreviewTestError::from)
    };
    let warmed = issue_previews::execute(
        &service,
        TrackerPreviewOperation::Warm {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            issue_ids: vec!["NGG-7".to_owned()],
            request_id: "detail-warm".to_owned(),
        },
        admit,
    )
    .await?
    .into_warmed()?;
    assert!(!warmed.is_empty());
    assert_eq!(warmed.len(), 1);
    let TrackerIssueOutcome::Found { issue } = &warmed[0] else {
        return Err("warm preview missing".into());
    };
    assert!(issue.details.as_ref().ok_or("warm details missing")?.partial);
    let warm_requests = fixture.requests.lock().map_err(|_| "requests unavailable")?.len();
    assert!(warm_requests >= 2);
    let hovered = issue_previews::execute(
        &service,
        TrackerPreviewOperation::Lookup {
            repo_path: path.to_owned(),
            connection_id: connection.connection_id.clone(),
            issue_id: "NGG-7".to_owned(),
            request_id: Some("detail-hover".to_owned()),
        },
        admit,
    )
    .await?
    .into_preview()?;
    assert_eq!(hovered, warmed[0]);
    assert_eq!(fixture.requests.lock().map_err(|_| "requests unavailable")?.len(), warm_requests);
    for request_id in [None, None, Some("detail-cached-hover".to_owned())] {
        let selected = issue_previews::execute(
            &service,
            TrackerPreviewOperation::Lookup {
                repo_path: path.to_owned(),
                connection_id: connection.connection_id.clone(),
                issue_id: "NGG-7".to_owned(),
                request_id,
            },
            admit,
        )
        .await?
        .into_preview()?;
        let TrackerIssueOutcome::Found { issue } = selected else {
            return Err("selected preview missing".into());
        };
        let details = issue.details.ok_or("selected details missing")?;
        let actual_comments = details.comments.ok_or("selected comments missing")?;
        assert!(actual_comments.len() > 1);
        assert_eq!(actual_comments.len(), DISPATCH_DETAIL_COMMENT_COUNT);
        for (index, comment) in actual_comments.iter().enumerate() {
            assert_eq!(comment.body, format!("Reply {index}"));
        }
        assert!(!details.partial);
        assert_eq!(
            fixture.requests.lock().map_err(|_| "requests unavailable")?.len(),
            DISPATCH_DETAIL_REQUEST_COUNT
        );
    }
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_binding_in_peer_service_blocks_cached_preview_and_warm_fetch()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start(TRACKER_TOKEN, tracker_issue_reply);
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .workdir()
        .ok_or("repository has no workdir")?
        .to_str()
        .ok_or("invalid repository path")?
        .to_owned();
    let primary_store = Arc::new(store::open_app_sql_store(root.path())?);
    let peer_store = Arc::new(store::open_peer_sql_store(root.path())?);
    let credentials = Arc::new(TrackerCredentials::default());
    let http = Arc::new(TrackerHttp(fixture.root.clone()));
    let primary = TrackerService::with_dependencies(
        Arc::clone(&primary_store),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::clone(&http) as Arc<dyn TrackerHttpClient>,
    );
    let peer = TrackerService::with_dependencies(
        peer_store,
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        http as Arc<dyn TrackerHttpClient>,
    );
    let connection = TrackerConnection {
        connection_id: "removed-binding-peer".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&primary, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &primary_store,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let admissions = Arc::new(AtomicUsize::new(0));
    for request_id in ["peer-binding-prime", "peer-binding-hit"] {
        assert!(matches!(
            memo_preview_test(
                &primary,
                &path,
                &connection.connection_id,
                "NGG-7",
                request_id,
                Arc::clone(&admissions),
            )
            .await?,
            TrackerIssueOutcome::Found { .. }
        ));
    }
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    let issue_fetches = || {
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.starts_with("/api/issues/"))
            .count()
    };
    let priming_fetches = issue_fetches();
    assert!(priming_fetches >= 1);
    remove_binding_admitted(
        &peer,
        path.clone(),
        connection.connection_id.clone(),
        |store, path, connection_id| async move {
            store::remove_repository_tracker_binding(&store, Path::new(&path), &connection_id)
                .map_err(PreviewTestError::from)
        },
    )
    .await?;
    let mut refused = 0;
    for operation in
        preview_operations(&path, &connection.connection_id, "NGG-7", "peer-binding-removed")
    {
        let result = issue_previews::execute(&primary, operation, |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        })
        .await;
        assert!(matches!(result, Err(PreviewTestError { _error: Error::Validation { .. } })));
        refused += 1;
    }
    assert_eq!(refused, PREVIEW_OPERATION_COUNT);
    assert_eq!(issue_fetches(), priming_fetches);
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnected_connection_in_peer_service_blocks_cached_preview_and_warm_fetch()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start(TRACKER_TOKEN, tracker_issue_reply);
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .workdir()
        .ok_or("repository has no workdir")?
        .to_str()
        .ok_or("invalid repository path")?
        .to_owned();
    let primary_store = Arc::new(store::open_app_sql_store(root.path())?);
    let peer_store = Arc::new(store::open_peer_sql_store(root.path())?);
    let credentials = Arc::new(TrackerCredentials::default());
    let http = Arc::new(TrackerHttp(fixture.root.clone()));
    let primary = TrackerService::with_dependencies(
        Arc::clone(&primary_store),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::clone(&http) as Arc<dyn TrackerHttpClient>,
    );
    let peer = TrackerService::with_dependencies(
        peer_store,
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        http as Arc<dyn TrackerHttpClient>,
    );
    let connection = TrackerConnection {
        connection_id: "disconnected-peer".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&primary, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &primary_store,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let admissions = Arc::new(AtomicUsize::new(0));
    for request_id in ["peer-disconnect-prime", "peer-disconnect-hit"] {
        assert!(matches!(
            memo_preview_test(
                &primary,
                &path,
                &connection.connection_id,
                "NGG-7",
                request_id,
                Arc::clone(&admissions),
            )
            .await?,
            TrackerIssueOutcome::Found { .. }
        ));
    }
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    let issue_fetches = || {
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.starts_with("/api/issues/"))
            .count()
    };
    let priming_fetches = issue_fetches();
    assert!(priming_fetches >= 1);
    disconnect_impl(&peer, connection.clone()).await?;
    assert!(store::get_repository_tracker_bindings(&primary_store, Path::new(&path))?.is_empty());
    let mut refused = 0;
    for operation in
        preview_operations(&path, &connection.connection_id, "NGG-7", "peer-disconnected")
    {
        let result = issue_previews::execute(&primary, operation, |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        })
        .await;
        assert!(matches!(result, Err(PreviewTestError { _error: Error::Validation { .. } })));
        refused += 1;
    }
    assert_eq!(refused, PREVIEW_OPERATION_COUNT);
    assert_eq!(issue_fetches(), priming_fetches);
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_token_rotation_is_observed_without_preview_sync()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start_accepting(
        vec![TRACKER_TOKEN, ROTATED_TRACKER_TOKEN],
        tracker_issue_reply,
    );
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .workdir()
        .ok_or("repository has no workdir")?
        .to_str()
        .ok_or("invalid repository path")?
        .to_owned();
    let primary_store = Arc::new(store::open_app_sql_store(root.path())?);
    let peer_store = Arc::new(store::open_peer_sql_store(root.path())?);
    let credentials = Arc::new(TrackerCredentials::default());
    let http = Arc::new(TrackerHttp(fixture.root.clone()));
    let primary = TrackerService::with_dependencies(
        Arc::clone(&primary_store),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::clone(&http) as Arc<dyn TrackerHttpClient>,
    );
    let peer = TrackerService::with_dependencies(
        peer_store,
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        http as Arc<dyn TrackerHttpClient>,
    );
    let connection = TrackerConnection {
        connection_id: "rotated-token-peer".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&primary, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &primary_store,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let admissions = Arc::new(AtomicUsize::new(0));
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &connection.connection_id,
            "NGG-7",
            "peer-rotation-prime",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::Found { .. }
    ));
    let old_issue_fetches = || {
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, token)| path.starts_with("/api/issues/") && token == TRACKER_TOKEN)
            .count()
    };
    let priming_fetches = old_issue_fetches();
    assert!(priming_fetches >= 1);
    connect_impl(&peer, connection.clone(), ROTATED_TRACKER_TOKEN.to_owned()).await?;
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &connection.connection_id,
            "NGG-7",
            "peer-rotation-changed",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::Found { .. }
    ));
    assert_eq!(old_issue_fetches(), priming_fetches);
    let new_issue_fetches = fixture
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, token)| path.starts_with("/api/issues/") && token == ROTATED_TRACKER_TOKEN)
        .count();
    assert_eq!(new_issue_fetches, 1);
    assert_eq!(admissions.load(Ordering::SeqCst), 2);
    fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_same_id_recreate_with_new_origin_rebuilds_preview_client()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let old_fixture = TlsFixture::start(TRACKER_TOKEN, tracker_issue_reply);
    let new_fixture = TlsFixture::start(TRACKER_TOKEN, tracker_issue_reply);
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .workdir()
        .ok_or("repository has no workdir")?
        .to_str()
        .ok_or("invalid repository path")?
        .to_owned();
    let primary_store = Arc::new(store::open_app_sql_store(root.path())?);
    let peer_store = Arc::new(store::open_peer_sql_store(root.path())?);
    let credentials = Arc::new(TrackerCredentials::default());
    let http = Arc::new(MultiTrackerHttp(vec![old_fixture.root.clone(), new_fixture.root.clone()]));
    let primary = TrackerService::with_dependencies(
        Arc::clone(&primary_store),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::clone(&http) as Arc<dyn TrackerHttpClient>,
    );
    let peer = TrackerService::with_dependencies(
        peer_store,
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        http as Arc<dyn TrackerHttpClient>,
    );
    let connection = TrackerConnection {
        connection_id: "recreated-origin-peer".to_owned(),
        base_url: old_fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&primary, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &primary_store,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let admissions = Arc::new(AtomicUsize::new(0));
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &connection.connection_id,
            "NGG-7",
            "peer-origin-prime",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::Found { .. }
    ));
    let old_issue_fetches = || {
        old_fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.starts_with("/api/issues/"))
            .count()
    };
    let priming_fetches = old_issue_fetches();
    assert!(priming_fetches >= 1);
    disconnect_impl(&peer, connection.clone()).await?;
    let replacement = TrackerConnection { base_url: new_fixture.origin.clone(), ..connection };
    connect_impl(&peer, replacement.clone(), TRACKER_TOKEN.to_owned()).await?;
    store::put_repository_tracker_binding(
        &primary_store,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: replacement.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &replacement.connection_id,
            "NGG-7",
            "peer-origin-changed",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::Found { .. }
    ));
    assert_eq!(old_issue_fetches(), priming_fetches);
    let new_issue_fetches = new_fixture
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with("/api/issues/"))
        .count();
    assert_eq!(new_issue_fetches, 1);
    assert_eq!(admissions.load(Ordering::SeqCst), 2);
    old_fixture.finish();
    new_fixture.finish();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_origin_change_rechecks_auto_detected_project_prefix()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let old_fixture =
        TlsFixture::start(TRACKER_TOKEN, |path, origin| tracker_project_reply(path, origin, "NGG"));
    let new_fixture = TlsFixture::start(TRACKER_TOKEN, |path, origin| {
        tracker_project_reply(path, origin, "OTHER")
    });
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .workdir()
        .ok_or("repository has no workdir")?
        .to_str()
        .ok_or("invalid repository path")?
        .to_owned();
    let primary_store = Arc::new(store::open_app_sql_store(root.path())?);
    let peer_store = Arc::new(store::open_peer_sql_store(root.path())?);
    let credentials = Arc::new(TrackerCredentials::default());
    let http = Arc::new(MultiTrackerHttp(vec![old_fixture.root.clone(), new_fixture.root.clone()]));
    let primary = TrackerService::with_dependencies(
        Arc::clone(&primary_store),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::clone(&http) as Arc<dyn TrackerHttpClient>,
    );
    let peer = TrackerService::with_dependencies(
        peer_store,
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        http as Arc<dyn TrackerHttpClient>,
    );
    let connection = TrackerConnection {
        connection_id: "detected-origin-peer".to_owned(),
        base_url: old_fixture.origin.clone(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    connect_impl(&primary, connection.clone(), TRACKER_TOKEN.to_owned()).await?;
    let candidate = RepositoryTrackerBinding {
        repository_path: path.clone(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    let first = primary.verify_detected_bindings(&path, vec![candidate.clone()], false).await?;
    assert_eq!(first.bindings.len(), 1);
    let old_project_requests = old_fixture
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with("/api/admin/projects"))
        .count();
    assert_eq!(old_project_requests, 1);
    disconnect_impl(&peer, connection.clone()).await?;
    let replacement = TrackerConnection { base_url: new_fixture.origin.clone(), ..connection };
    connect_impl(&peer, replacement, TRACKER_TOKEN.to_owned()).await?;
    let second = primary.verify_detected_bindings(&path, vec![candidate], false).await?;
    let new_project_requests = new_fixture
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with("/api/admin/projects"))
        .count();
    assert_eq!(new_project_requests, 1);
    assert!(second.bindings.is_empty());
    old_fixture.finish();
    new_fixture.finish();
    Ok(())
}

#[tokio::test]
async fn jira_preview_client_construction_is_reused_across_hovers()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .workdir()
        .ok_or("repository has no workdir")?
        .to_str()
        .ok_or("invalid repository path")?
        .to_owned();
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let connection = TrackerConnection {
        connection_id: "jira-preview".to_owned(),
        base_url: format!("https://{JIRA_PREVIEW_TEST_HOST}/"),
        label: "Jira".to_owned(),
        source: shared_types::TrackerSource::Jira,
    };
    store::put_tracker_connection(&sql, &connection)?;
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["PC".to_owned()],
        },
    )?;
    let transport = reqwest::Client::builder()
        .no_proxy()
        .resolve(JIRA_PREVIEW_TEST_HOST, JIRA_PREVIEW_TEST_ENDPOINT.parse()?)
        .timeout(JIRA_PREVIEW_TEST_TIMEOUT)
        .build()?;
    let constructions = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&constructions);
    let keychain = Arc::new(MemoryKeychain::default());
    let jira_credentials =
        Arc::new(OsJiraCredentialStore::with_keychain(Arc::clone(&keychain) as Arc<dyn Keychain>));
    jira_credentials.save(
        &ValidatedTrackerConnection::new(&connection)?,
        &JiraCredential::new(JIRA_TEST_EMAIL, ApiToken::new(TRACKER_TOKEN)?)?,
    )?;
    let service = TrackerService::with_jira_preview_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
        jira_credentials,
        Arc::new(move |connection, credential| {
            counted.fetch_add(1, Ordering::SeqCst);
            let validated = ValidatedTrackerConnection::new(connection)?;
            JiraClient::with_client(validated, credential, transport.clone())
        }),
    );
    let requested = ["PC-2243", "PC-2244"];
    let mut hover_count = 0;
    let mut initial_reads = None;
    for issue_id in requested {
        assert!(matches!(
            preview_test(&service, &path, &connection.connection_id, issue_id).await?,
            TrackerIssueOutcome::Unavailable { .. }
        ));
        if let Some(reads) = initial_reads {
            assert_eq!(keychain.reads.load(Ordering::SeqCst), reads);
        } else {
            initial_reads = Some(keychain.reads.load(Ordering::SeqCst));
        }
        hover_count += 1;
    }
    let bindings = admitted_bindings(Arc::clone(&sql), path).await?;
    assert!(!bindings.is_empty());
    assert!(hover_count > 1);
    assert!(keychain.reads.load(Ordering::SeqCst) >= 1);
    assert_eq!(constructions.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn jira_peer_rotation_after_timed_out_read_is_observed_without_sync()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .workdir()
        .ok_or("repository has no workdir")?
        .to_str()
        .ok_or("invalid repository path")?
        .to_owned();
    let primary_store = Arc::new(store::open_app_sql_store(root.path())?);
    let peer_store = Arc::new(store::open_peer_sql_store(root.path())?);
    let connection = TrackerConnection {
        connection_id: "jira-credential-peer".to_owned(),
        base_url: format!("https://{JIRA_PREVIEW_TEST_HOST}/"),
        label: "Jira".to_owned(),
        source: shared_types::TrackerSource::Jira,
    };
    store::put_tracker_connection(&primary_store, &connection)?;
    store::put_repository_tracker_binding(
        &primary_store,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["PC".to_owned()],
        },
    )?;
    let transport = reqwest::Client::builder()
        .no_proxy()
        .resolve(JIRA_PREVIEW_TEST_HOST, JIRA_PREVIEW_TEST_ENDPOINT.parse()?)
        .timeout(JIRA_PREVIEW_TEST_TIMEOUT)
        .build()?;
    let keychain = Arc::new(MemoryKeychain::default());
    let primary_credentials =
        Arc::new(OsJiraCredentialStore::with_keychain(Arc::clone(&keychain) as Arc<dyn Keychain>));
    let peer_credentials =
        Arc::new(OsJiraCredentialStore::with_keychain(Arc::clone(&keychain) as Arc<dyn Keychain>));
    let validated = ValidatedTrackerConnection::new(&connection)?;
    primary_credentials
        .save(&validated, &JiraCredential::new(JIRA_TEST_EMAIL, ApiToken::new(TRACKER_TOKEN)?)?)?;
    let observed = Arc::new(Mutex::new(Vec::<[u8; 32]>::new()));
    let recorded = Arc::clone(&observed);
    let primary_transport = transport.clone();
    let primary = TrackerService::with_jira_preview_dependencies(
        primary_store,
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
        primary_credentials,
        Arc::new(move |connection, credential| {
            recorded.lock().unwrap().push(credential.fingerprint());
            JiraClient::with_client(
                ValidatedTrackerConnection::new(connection)?,
                credential,
                primary_transport.clone(),
            )
        }),
    );
    let peer = TrackerService::with_jira_preview_dependencies(
        peer_store,
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
        Arc::clone(&peer_credentials),
        Arc::new(move |connection, credential| {
            JiraClient::with_client(
                ValidatedTrackerConnection::new(connection)?,
                credential,
                transport.clone(),
            )
        }),
    );
    let admissions = Arc::new(AtomicUsize::new(0));
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &connection.connection_id,
            "PC-2243",
            "jira-peer-prime",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::Unavailable { .. }
    ));
    let first = JiraCredential::new(JIRA_TEST_EMAIL, ApiToken::new(TRACKER_TOKEN)?)?.fingerprint();
    let second =
        JiraCredential::new(JIRA_TEST_EMAIL, ApiToken::new(ROTATED_TRACKER_TOKEN)?)?.fingerprint();
    assert_eq!(observed.lock().unwrap().as_slice(), &[first]);
    let (service_name, account_name, old_record) = keychain.identity();
    peer_credentials.save(
        &validated,
        &JiraCredential::new(JIRA_TEST_EMAIL, ApiToken::new(ROTATED_TRACKER_TOKEN)?)?,
    )?;
    let (release, held) = mpsc::channel::<()>();
    let started = Instant::now();
    let timed_out = read_with(&service_name, &account_name, move || {
        held.recv().expect("release late Jira credential read");
        Ok(Some(old_record))
    });
    assert!(matches!(
        timed_out,
        Err(Error::CredentialStoreUnavailable {
            reason: shared_errors::CredentialStoreUnavailableReason::Slow,
        })
    ));
    assert!(started.elapsed() < CREDENTIAL_STORE_DEADLINE + JIRA_TIMEOUT_MARGIN);
    release.send(())?;
    std::thread::sleep(JIRA_CACHE_WAIT);
    retry_all()?;
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &connection.connection_id,
            "PC-2243",
            "jira-peer-rotated",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::Unavailable { .. }
    ));
    assert_eq!(observed.lock().unwrap().as_slice(), &[first, second]);
    assert!(matches!(
        preview_test(&peer, &path, &connection.connection_id, "PC-2246").await?,
        TrackerIssueOutcome::Unavailable { .. }
    ));
    peer_credentials.disconnect(&validated)?;
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &connection.connection_id,
            "PC-2243",
            "jira-peer-removed",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::SignInRequired { .. }
    ));
    assert_eq!(observed.lock().unwrap().as_slice(), &[first, second]);
    Ok(())
}

#[tokio::test]
async fn binding_change_invalidates_memo_after_store_commit()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .workdir()
        .ok_or("repository has no workdir")?
        .to_str()
        .ok_or("invalid repository path")?
        .to_owned();
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let connection = TrackerConnection {
        connection_id: "binding-change".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    store::put_tracker_connection(&sql, &connection)?;
    let old = RepositoryTrackerBinding {
        repository_path: path.clone(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    store::put_repository_tracker_binding(&sql, &old)?;
    let service = Arc::new(TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
    ));
    let admissions = Arc::new(AtomicUsize::new(0));
    assert!(matches!(
        memo_preview_test(
            &service,
            &path,
            &connection.connection_id,
            "NGG-7",
            "binding-edit-prime",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::SignInRequired { .. }
    ));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let editing = Arc::clone(&service);
    let next = RepositoryTrackerBinding {
        repository_path: path.clone(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["PC".to_owned()],
    };
    let edit = tokio::spawn(async move {
        put_binding_admitted(&editing, next, |store, binding| async move {
            assert!(entered_tx.send(()).is_ok());
            assert!(release_rx.await.is_ok());
            put_binding_impl(&store, &binding).map_err(PreviewTestError::from)
        })
        .await
    });
    entered_rx.await?;
    assert!(matches!(
        memo_preview_test(
            &service,
            &path,
            &connection.connection_id,
            "NGG-7",
            "binding-edit-held",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::SignInRequired { .. }
    ));
    release_tx.send(()).map_err(|_| "binding edit receiver closed")?;
    edit.await??;
    let stored = admitted_bindings(Arc::clone(&sql), path.clone()).await?;
    assert!(!stored.is_empty());
    assert!(
        memo_preview_test(
            &service,
            &path,
            &connection.connection_id,
            "NGG-7",
            "binding-edit-removed",
            Arc::clone(&admissions)
        )
        .await
        .is_err()
    );
    assert!(matches!(
        memo_preview_test(
            &service,
            &path,
            &connection.connection_id,
            "PC-7",
            "binding-edit-new",
            Arc::clone(&admissions)
        )
        .await?,
        TrackerIssueOutcome::SignInRequired { .. }
    ));
    Ok(())
}

#[tokio::test]
async fn cold_preview_admission_does_not_wait_for_held_edit_lock()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo.workdir().ok_or("workdir missing")?.to_str().ok_or("invalid path")?.to_owned();
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let connection = TrackerConnection {
        connection_id: "cold-edit-lock".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    store::put_tracker_connection(&sql, &connection)?;
    let binding = RepositoryTrackerBinding {
        repository_path: path.clone(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    store::put_repository_tracker_binding(&sql, &binding)?;
    let service = Arc::new(TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
    ));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let editing = Arc::clone(&service);
    let edit = tokio::spawn(async move {
        put_binding_admitted(&editing, binding, |_store, _binding| async move {
            assert!(entered_tx.send(()).is_ok());
            assert!(release_rx.await.is_ok());
            Ok::<(), PreviewTestError>(())
        })
        .await
    });
    entered_rx.await?;
    let admissions = Arc::new(AtomicUsize::new(0));
    let preview = tokio::time::timeout(
        MUTATION_PREVIEW_TIMEOUT,
        memo_preview_test(
            &service,
            &path,
            &connection.connection_id,
            "NGG-7",
            "cold-edit-lock-preview",
            Arc::clone(&admissions),
        ),
    )
    .await;
    release_tx.send(()).map_err(|_| "binding edit receiver closed")?;
    edit.await??;
    assert!(matches!(preview??, TrackerIssueOutcome::SignInRequired { .. }));
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn warm_request_cancellation_drops_in_flight_admission()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let service = Arc::new(TrackerService::with_dependencies(
        sql,
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
    ));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (_release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let running = Arc::clone(&service);
    let warm = tokio::spawn(async move {
        batch_previews_admitted(
            &running,
            "/repo".to_owned(),
            "tracker".to_owned(),
            vec!["NGG-1".to_owned()],
            "warm-cancel-test".to_owned(),
            |_store, _path| async move {
                assert!(entered_tx.send(()).is_ok());
                assert!(release_rx.await.is_ok());
                Ok::<Vec<RepositoryTrackerBinding>, PreviewTestError>(Vec::new())
            },
        )
        .await
    });
    entered_rx.await?;
    service.cancel_preview_request("warm-cancel-test")?;
    assert!(warm.await??.is_empty());
    service.cancel_preview_request("warm-cancel-before-start")?;
    let admissions = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&admissions);
    assert!(
        batch_previews_admitted(
            &service,
            "/repo".to_owned(),
            "tracker".to_owned(),
            vec!["NGG-1".to_owned()],
            "warm-cancel-before-start".to_owned(),
            move |_store, _path| async move {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok::<Vec<RepositoryTrackerBinding>, PreviewTestError>(Vec::new())
            },
        )
        .await
        .is_err()
    );
    assert_eq!(admissions.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn preview_request_cancellation_drops_in_flight_admission()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let service = Arc::new(TrackerService::with_dependencies(
        sql,
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
    ));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (_release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let running = Arc::clone(&service);
    let lookup = tokio::spawn(async move {
        preview_request_admitted(
            &running,
            "/repo".to_owned(),
            "tracker".to_owned(),
            "NGG-1".to_owned(),
            "preview-cancel-test".to_owned(),
            |_store, _path| async move {
                assert!(entered_tx.send(()).is_ok());
                assert!(release_rx.await.is_ok());
                Ok::<Vec<RepositoryTrackerBinding>, PreviewTestError>(Vec::new())
            },
        )
        .await
    });
    entered_rx.await?;
    service.cancel_preview_request("preview-cancel-test")?;
    assert!(lookup.await?.is_err());
    let admissions = AtomicUsize::new(0);
    let next = preview_request_admitted(
        &service,
        "/repo".to_owned(),
        "tracker".to_owned(),
        "NGG-1".to_owned(),
        "preview-cancel-test".to_owned(),
        |_store, _path| async {
            admissions.fetch_add(1, Ordering::SeqCst);
            Ok::<Vec<RepositoryTrackerBinding>, PreviewTestError>(Vec::new())
        },
    )
    .await;
    assert!(next.is_err());
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    service.cancel_preview_request("preview-early-cancel")?;
    let early = preview_request_admitted(
        &service,
        "/repo".to_owned(),
        "tracker".to_owned(),
        "NGG-1".to_owned(),
        "preview-early-cancel".to_owned(),
        |_store, _path| async {
            admissions.fetch_add(1, Ordering::SeqCst);
            Ok::<Vec<RepositoryTrackerBinding>, PreviewTestError>(Vec::new())
        },
    )
    .await;
    assert!(early.is_err());
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn late_warm_cancellation_does_not_exhaust_request_capacity()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    const LATE_CANCEL_COUNT: usize = PREVIEW_REQUEST_CAPACITY + 1;
    let root = tempfile::tempdir()?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let service = TrackerService::with_dependencies(
        sql,
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
    );
    let completed = batch_previews_admitted(
        &service,
        "/repo".to_owned(),
        "tracker".to_owned(),
        vec!["NGG-1".to_owned()],
        "finished".to_owned(),
        |_store, _path| async { Ok::<Vec<RepositoryTrackerBinding>, PreviewTestError>(Vec::new()) },
    )
    .await;
    assert!(completed.is_err());
    let ids: Vec<String> = (0..LATE_CANCEL_COUNT).map(|index| format!("late-{index}")).collect();
    assert!(ids.len() > 1);
    for id in &ids {
        service.cancel_preview_request(id)?;
    }
    service.cancel_preview_request("finished")?;
    let admissions = AtomicUsize::new(0);
    assert!(
        batch_previews_admitted(
            &service,
            "/repo".to_owned(),
            "tracker".to_owned(),
            vec!["NGG-1".to_owned()],
            "after-late-cancel".to_owned(),
            |_store, _path| async {
                admissions.fetch_add(1, Ordering::SeqCst);
                Ok::<Vec<RepositoryTrackerBinding>, PreviewTestError>(Vec::new())
            },
        )
        .await
        .is_err()
    );
    assert_eq!(admissions.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn tracker_connect_reads_and_asset_use_injected_credentials_and_trust()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start(TRACKER_TOKEN, tracker_reply);
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path().join("repo"))?;
    let path = repo
        .path()
        .parent()
        .ok_or("repository parent missing")?
        .to_str()
        .ok_or("repository path invalid")?
        .to_owned();
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    let credentials = Arc::new(TrackerCredentials::default());
    let service = Arc::new(TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::new(TrackerHttp(fixture.root.clone())),
    ));
    let connection = TrackerConnection {
        connection_id: "fixture".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Fixture tracker".to_owned(),
        source: Default::default(),
    };
    assert!(matches!(
        connect_impl(&service, connection.clone(), TRACKER_TOKEN.to_owned()).await?,
        TrackerPersistence::Connected(_)
    ));
    assert_eq!(list_connections_impl(&service).await?.len(), 1);
    assert!(!credentials.0.lock().map_err(|_| "credentials lock unavailable")?.is_empty());
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )?;
    let preview = preview_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG-7".to_owned(),
        |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await?;
    let denied = preview_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG-7".to_owned(),
        |_store, _path| async {
            Err::<Vec<RepositoryTrackerBinding>, PreviewTestError>(PreviewTestError::from(
                Error::RepositoryNotInSession { path: None },
            ))
        },
    )
    .await;
    assert!(denied.is_err());
    assert!(!admitted_bindings(Arc::clone(&sql), path.clone()).await?.is_empty());
    let denied_admissions = AtomicUsize::new(0);
    let denied_preview = preview_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG-7".to_owned(),
        |_store, _path| async {
            denied_admissions.fetch_add(1, Ordering::SeqCst);
            Err::<Vec<RepositoryTrackerBinding>, PreviewTestError>(PreviewTestError::from(
                Error::Validation { reason: "repository admission denied".to_owned() },
            ))
        },
    )
    .await;
    assert!(denied_preview.is_err());
    assert_eq!(denied_admissions.load(Ordering::SeqCst), 1);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let edit_service = Arc::clone(&service);
    let edit_binding = RepositoryTrackerBinding {
        repository_path: path.clone(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    let edit = tokio::spawn(async move {
        put_binding_admitted(&edit_service, edit_binding, |_store, _binding| async move {
            assert!(entered_tx.send(()).is_ok());
            assert!(release_rx.await.is_ok());
            Ok::<(), PreviewTestError>(())
        })
        .await
    });
    entered_rx.await?;
    let unlocked_preview = tokio::time::timeout(Duration::from_secs(3), async {
        issue_previews::execute(
            &service,
            TrackerPreviewOperation::Lookup {
                repo_path: path.clone(),
                connection_id: connection.connection_id.clone(),
                issue_id: "NGG-7".to_owned(),
                request_id: None,
            },
            |store, path| async move {
                admitted_bindings(store, path).await.map_err(PreviewTestError::from)
            },
        )
        .await?
        .into_preview()
        .map_err(PreviewTestError::from)
    })
    .await;
    release_tx.send(()).map_err(|_| "edit release receiver closed")?;
    edit.await??;
    assert!(matches!(unlocked_preview??, TrackerIssueOutcome::Found { .. }));
    let asset_id = match preview {
        TrackerIssueOutcome::Found { issue } => {
            assert_eq!(issue.summary, "Tracker issue");
            issue.project.icon.ok_or("issue project icon missing")?.asset_id
        }
        other => return Err(format!("unexpected preview: {other:?}").into()),
    };
    let assigned = list_assigned_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG".to_owned(),
        0,
        admitted_bindings,
    )
    .await?;
    assert!(
        matches!(assigned, TrackerIssueListOutcome::Fresh { issues, .. } if !issues.is_empty() && issues.len() == 1)
    );
    let open = list_open_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG".to_owned(),
        0,
        admitted_bindings,
    )
    .await?;
    assert!(
        matches!(open, TrackerIssueListOutcome::Fresh { issues, .. } if !issues.is_empty() && issues.len() == 1)
    );
    let asset = asset_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG-7".to_owned(),
        asset_id,
        admitted_bindings,
    )
    .await?;
    assert!(asset.starts_with(&PNG[..8]));
    store::remove_repository_tracker_binding(&sql, Path::new(&path), &connection.connection_id)?;
    assert!(admitted_bindings(Arc::clone(&sql), path.clone()).await?.is_empty());
    assert!(
        preview_admitted(
            &service,
            path,
            connection.connection_id.clone(),
            "NGG-7".to_owned(),
            |store, path| async move {
                admitted_bindings(store, path).await.map_err(PreviewTestError::from)
            },
        )
        .await
        .is_err()
    );
    disconnect_impl(&service, connection).await?;
    assert!(list_connections_impl(&service).await?.is_empty());
    assert!(credentials.0.lock().map_err(|_| "credentials lock unavailable")?.is_empty());
    let paths = fixture.finish();
    assert!(!paths.is_empty());
    assert!(paths.iter().any(|path| path.starts_with("/api/issues/NGG-7")));
    assert!(paths.iter().any(|path| path.starts_with("/asset.png")));
    Ok(())
}

#[tokio::test]
async fn cut_short_jira_queue_run_returns_recorded_failure_with_the_sign_in_error()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use gitvane_core::issue_intake::IssueIntake;
    use shared_types::jira_outbox::{
        JiraEdit, JiraEntryError, JiraField, JiraQueueAction as Action,
    };
    use shared_types::outbox::OutboxState;

    let fixture = TlsFixture::start_with_status(vec![JIRA_BASIC_AUTH_MARKER], |path, _| {
        let Some(key) =
            path.strip_prefix("/rest/api/3/issue/").and_then(|rest| rest.split('?').next())
        else {
            return (StatusCode::NOT_FOUND, "application/json", Vec::new());
        };
        if key == "PROJ-2" {
            return (StatusCode::UNAUTHORIZED, "application/json", Vec::new());
        }
        let issue = serde_json::json!({
            "key": key,
            "fields": {
                "project": {"key": "PROJ", "name": "Project"},
                "summary": "Moved in Jira",
                "updated": "2026-10-13T09:30:00.000+0200",
                "status": {"name": "Open", "statusCategory": {"key": "new"}},
                "priority": {"name": "Highest"}
            }
        });
        (StatusCode::OK, "application/json", issue.to_string().into_bytes())
    });
    let port = fixture.origin.rsplit(':').next().ok_or("fixture origin has no port")?.parse()?;
    let root = tempfile::tempdir()?;
    let sql = Arc::new(store::open_app_sql_store(root.path())?);
    sql.attach_issue_cache(Arc::new(store::open_or_create(
        &root.path().join("issue-cache.redb"),
    )?))?;
    let connection = TrackerConnection {
        connection_id: "jira-cut-short".to_owned(),
        base_url: format!("https://{JIRA_PREVIEW_TEST_HOST}/"),
        label: "Jira".to_owned(),
        source: shared_types::TrackerSource::Jira,
    };
    store::put_tracker_connection(&sql, &connection)?;
    let transport = reqwest::Client::builder()
        .no_proxy()
        .tls_danger_accept_invalid_certs(true)
        .resolve(JIRA_PREVIEW_TEST_HOST, std::net::SocketAddr::from(([127, 0, 0, 1], port)))
        .timeout(MUTATION_PREVIEW_TIMEOUT)
        .build()?;
    let jira_credentials = Arc::new(OsJiraCredentialStore::with_keychain(Arc::new(
        MemoryKeychain::default(),
    )
        as Arc<dyn Keychain>));
    jira_credentials.save(
        &ValidatedTrackerConnection::new(&connection)?,
        &JiraCredential::new(JIRA_TEST_EMAIL, ApiToken::new(TRACKER_TOKEN)?)?,
    )?;
    let service = TrackerService::with_jira_preview_dependencies(
        Arc::clone(&sql),
        Arc::new(TrackerCredentials::default()),
        Arc::new(TrackerHttp(Vec::new())),
        jira_credentials,
        Arc::new(move |connection, credential| {
            JiraClient::with_client(
                ValidatedTrackerConnection::new(connection)?,
                credential,
                transport.clone(),
            )
        }),
    );
    let intake = IssueIntake::with_tracker_service(Arc::clone(&sql), service);
    let edit = |key: &str| {
        Action::Enqueue(JiraEdit {
            key: key.to_owned(),
            field: JiraField::Priority,
            base: "Medium".to_owned(),
            value: "High".to_owned(),
            created_at: 1,
        })
    };
    intake.jira_queue(connection.clone(), edit("PROJ-1")).await?;
    intake.jira_queue(connection.clone(), edit("PROJ-2")).await?;
    let run = intake.jira_queue(connection, Action::Check).await?;
    let failures: Vec<_> = run.queue.entries.iter().filter_map(|entry| entry.error).collect();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0], JiraEntryError::FieldChanged);
    assert_eq!(run.queue.entries[1].state, OutboxState::Queued);
    assert!(matches!(run.interrupted, Some(Error::JiraSignInRequired)));
    fixture.finish();
    Ok(())
}
