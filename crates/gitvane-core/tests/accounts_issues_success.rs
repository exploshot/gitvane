#[path = "../../providers/tests/fixtures/repository_issues_page.rs"]
mod repository_issues_page;
use repository_issues_page::{repository_issue_node, repository_issues_page};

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
    TrackerPersistence, TrackerService, asset_admitted, connect_impl, disconnect_impl,
    list_connections_impl, list_issues_admitted, preview_admitted, preview_request_mode_admitted,
    put_binding_admitted,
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
use providers::credential_store::Keychain;
use providers::issue_tracker::{
    TrackerClient, TrackerCredentialStore, TrackerHttpClient, TrackerIssueQuery, TrackerTrustRoots,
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
use workspace_runtime::issue_previews::TrackerPreviewOperation;

const PROVIDER_TOKEN: &str = "core-provider-secret-never-print";
const TRACKER_TOKEN: &str = "core-tracker-secret-never-print";
const SERVER_TIMEOUT: Duration = Duration::from_secs(20);
const JIRA_PREVIEW_TEST_HOST: &str = "fixture.atlassian.net";
const JIRA_BASIC_AUTH_MARKER: &str = "Basic ";
const JIRA_TEST_EMAIL: &str = "fixture@example.com";
const MAX_REQUEST_HEADER_BYTES: usize = 16_384;
const GRAPHQL_PATH: &str = "/api/graphql";
const CERTIFICATE_SERIAL_START: u32 = 1538;
const MUTATION_PREVIEW_TIMEOUT: Duration = Duration::from_secs(2);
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
        repository_issues_page(
            &[repository_issue_node(&format!("{origin}/team/repo"), number, state, title)],
            None,
        )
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
        token: PROVIDER_TOKEN.to_owned().into(),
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
    let shown = get_provider_issue_impl(&restored, mapped.clone(), 7, &|_| Ok(())).await.unwrap();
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
        get_provider_issue_impl(&restored, mapped, 9, &|_| Ok(())).await.unwrap_err(),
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
        if credential_fingerprint(token) != credential_fingerprint(&ApiToken::new(TRACKER_TOKEN)?) {
            return Err(Error::Validation { reason: "unexpected tracker credential".to_owned() });
        }
        self.0.lock().unwrap().insert(connection.credential_account(), TRACKER_TOKEN.to_owned());
        Ok(())
    }

    fn disconnect(&self, connection: &ValidatedTrackerConnection) -> Result<()> {
        self.0.lock().unwrap().remove(&connection.credential_account());
        Ok(())
    }
}

struct TrackerHttp(Vec<u8>);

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
        "idReadable": "PROJ-7", "summary": "Tracker issue", "resolved": null,
        "project": {"shortName": "PROJ", "name": "GitVane", "iconUrl": format!("{origin}/asset.png")}
    });
    let value = if path.starts_with("/api/users/me") {
        serde_json::json!({"login": "fixture-user"})
    } else if path.starts_with("/api/issues/PROJ-7") {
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
            "project": {"shortName": "PROJ", "name": "GitVane"}
        })
    } else {
        panic!("unexpected tracker path: {path}")
    };
    ("application/json", value.to_string().into_bytes())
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

async fn memo_preview_test(
    service: &TrackerService,
    path: &str,
    connection_id: &str,
    issue_id: &str,
    request_id: &str,
    admissions: Arc<AtomicUsize>,
) -> std::result::Result<TrackerIssueOutcome, PreviewTestError> {
    preview_request_mode_admitted(
        service,
        path.to_owned(),
        connection_id.to_owned(),
        issue_id.to_owned(),
        request_id.to_owned(),
        false,
        move |store, path| async move {
            admissions.fetch_add(1, Ordering::SeqCst);
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await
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
            prefixes: vec!["PROJ".to_owned()],
        },
    )?;
    let admissions = Arc::new(AtomicUsize::new(0));
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &connection.connection_id,
            "PROJ-7",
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
            prefixes: vec!["PROJ".to_owned()],
        },
    )?;
    assert!(matches!(
        memo_preview_test(
            &primary,
            &path,
            &replacement.connection_id,
            "PROJ-7",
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
            prefixes: vec!["PROJ".to_owned()],
        },
    )?;
    let preview = preview_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "PROJ-7".to_owned(),
        |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await?;
    let denied = preview_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "PROJ-7".to_owned(),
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
        "PROJ-7".to_owned(),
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
        prefixes: vec!["PROJ".to_owned()],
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
                issue_id: "PROJ-7".to_owned(),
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
    let assigned = list_issues_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "PROJ".to_owned(),
        0,
        TrackerIssueQuery::Assigned,
        admitted_bindings,
    )
    .await?;
    assert!(
        matches!(assigned, TrackerIssueListOutcome::Fresh { issues, .. } if !issues.is_empty() && issues.len() == 1)
    );
    let open = list_issues_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "PROJ".to_owned(),
        0,
        TrackerIssueQuery::Open,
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
        "PROJ-7".to_owned(),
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
            "PROJ-7".to_owned(),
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
    assert!(paths.iter().any(|path| path.starts_with("/api/issues/PROJ-7")));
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
