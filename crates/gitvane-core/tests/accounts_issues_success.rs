use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gitvane_core::issue_trackers::{
    TrackerPersistence, TrackerService, asset_admitted, connect_impl, disconnect_impl,
    list_assigned_admitted, list_connections_impl, list_open_admitted, preview_admitted,
};
use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_commands::{
    get_provider_issue_impl, list_provider_issues_impl, map_provider_repository_impl,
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
use providers::issue_tracker::{
    TrackerClient, TrackerCredentialStore, TrackerHttpClient, TrackerTrustRoots,
    ValidatedTrackerConnection,
};
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderIssueState, ProviderKind, ProviderProfile,
    ProviderTokenKind,
};
use shared_types::{
    RepositoryTrackerBinding, TrackerConnection, TrackerIssueListOutcome, TrackerIssueOutcome,
};

const PROVIDER_TOKEN: &str = "core-provider-secret-never-print";
const TRACKER_TOKEN: &str = "core-tracker-secret-never-print";
const SERVER_TIMEOUT: Duration = Duration::from_secs(20);
const TRACKER_LOCK_WAIT: Duration = Duration::from_millis(100);
const MAX_REQUEST_HEADER_BYTES: usize = 16_384;
const CERTIFICATE_SERIAL: u32 = 1538;
const LOOPBACK_NO_PROXY: &str = "localhost,127.0.0.1";
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0,
    5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn certificate() -> (SslAcceptor, Vec<u8>) {
    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap(),
    )
    .unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut certificate = X509::builder().unwrap();
    certificate.set_version(2).unwrap();
    certificate
        .set_serial_number(
            &BigNum::from_u32(CERTIFICATE_SERIAL).unwrap().to_asn1_integer().unwrap(),
        )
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

struct TlsFixture {
    origin: String,
    root: Vec<u8>,
    stop: mpsc::Sender<()>,
    thread: std::thread::JoinHandle<Vec<String>>,
}

impl TlsFixture {
    fn start(
        token: &'static str,
        reply: impl Fn(&str, &str) -> (&'static str, Vec<u8>) + Send + 'static,
    ) -> Self {
        let (acceptor, root) = certificate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("https://localhost:{}", listener.local_addr().unwrap().port());
        let server_origin = origin.clone();
        let (stop, stopped) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let deadline = Instant::now() + SERVER_TIMEOUT;
            let mut paths = Vec::new();
            while stopped.try_recv().is_err() {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let mut stream = acceptor.accept(stream).unwrap();
                        let mut header = Vec::new();
                        while !header.ends_with(b"\r\n\r\n") {
                            assert!(header.len() < MAX_REQUEST_HEADER_BYTES);
                            let mut byte = [0_u8];
                            stream.read_exact(&mut byte).unwrap();
                            header.push(byte[0]);
                        }
                        let request = String::from_utf8(header).unwrap();
                        assert!(request.contains(token));
                        let path = request
                            .lines()
                            .next()
                            .unwrap()
                            .split_whitespace()
                            .nth(1)
                            .unwrap()
                            .to_owned();
                        let (content_type, body) = reply(&path, &server_origin);
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        stream.write_all(response.as_bytes()).unwrap();
                        stream.write_all(&body).unwrap();
                        paths.push(path);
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
        Self { origin, root, stop, thread }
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
            "user": {"login": "author"},
            "html_url": format!("{origin}/team/repo/issues/7")
        })
    } else if path.starts_with("/api/v3/repos/team/repo/issues?") && path.contains("state=closed") {
        serde_json::json!([{
            "number": 6, "state": "closed", "title": "Closed issue",
            "user": {"login": "author"},
            "html_url": format!("{origin}/team/repo/issues/6")
        }])
    } else if path.starts_with("/api/v3/repos/team/repo/issues?") {
        serde_json::json!([{
            "number": 7, "state": "open", "title": "Local issue",
            "user": {"login": "author"},
            "html_url": format!("{origin}/team/repo/issues/7")
        }])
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
    assert!(paths.iter().any(|path| path.contains("/issues?")));
    assert!(paths.iter().any(|path| path.contains("state=closed")));
    assert!(paths.iter().any(|path| path.contains("/issues/7")));
    assert!(paths.iter().any(|path| path.contains("/issues/9")));
}

#[derive(Default)]
struct TrackerCredentials(Mutex<HashMap<String, String>>);

impl TrackerCredentialStore for TrackerCredentials {
    fn load(&self, connection: &ValidatedTrackerConnection) -> Result<Option<ApiToken>> {
        self.0
            .lock()
            .unwrap()
            .get(&connection.credential_account())
            .map(|token| ApiToken::new(token.as_str()))
            .transpose()
    }

    fn save(&self, connection: &ValidatedTrackerConnection, _: &ApiToken) -> Result<()> {
        self.0.lock().unwrap().insert(connection.credential_account(), TRACKER_TOKEN.to_owned());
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

#[tokio::test]
async fn tracker_connect_reads_and_asset_use_injected_credentials_and_trust() {
    unsafe { std::env::set_var("NO_PROXY", LOOPBACK_NO_PROXY) };
    let fixture = TlsFixture::start(TRACKER_TOKEN, tracker_reply);
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path().join("repo")).unwrap();
    let path = repo.path().parent().unwrap().to_str().unwrap().to_owned();
    let sql = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let credentials = Arc::new(TrackerCredentials::default());
    let service = TrackerService::with_dependencies(
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn TrackerCredentialStore>,
        Arc::new(TrackerHttp(fixture.root.clone())),
    );
    let connection = TrackerConnection {
        connection_id: "fixture".to_owned(),
        base_url: fixture.origin.clone(),
        label: "Fixture tracker".to_owned(),
        source: Default::default(),
    };
    assert!(matches!(
        connect_impl(&service, connection.clone(), TRACKER_TOKEN.to_owned()).await.unwrap(),
        TrackerPersistence::Connected(_)
    ));
    assert_eq!(list_connections_impl(&service).await.unwrap().len(), 1);
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: path.clone(),
            connection_id: connection.connection_id.clone(),
            prefixes: vec!["NGG".to_owned()],
        },
    )
    .unwrap();
    let preview = preview_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG-7".to_owned(),
        |store, path| async move {
            admitted_bindings(store, path).await.map_err(PreviewTestError::from)
        },
    )
    .await
    .unwrap();
    let asset_id = match preview {
        TrackerIssueOutcome::Found { issue } => {
            assert_eq!(issue.summary, "Tracker issue");
            issue.project.icon.unwrap().asset_id
        }
        other => panic!("unexpected preview: {other:?}"),
    };
    let assigned = list_assigned_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG".to_owned(),
        0,
        admitted_bindings,
    )
    .await
    .unwrap();
    assert!(matches!(assigned, TrackerIssueListOutcome::Fresh { issues, .. } if issues.len() == 1));
    let open = list_open_admitted(
        &service,
        path.clone(),
        connection.connection_id.clone(),
        "NGG".to_owned(),
        0,
        admitted_bindings,
    )
    .await
    .unwrap();
    assert!(matches!(open, TrackerIssueListOutcome::Fresh { issues, .. } if issues.len() == 1));
    let asset = asset_admitted(
        &service,
        path,
        connection.connection_id.clone(),
        "NGG-7".to_owned(),
        asset_id,
        admitted_bindings,
    )
    .await
    .unwrap();
    assert!(asset.starts_with(&PNG[..8]));
    disconnect_impl(&service, connection).await.unwrap();
    assert!(list_connections_impl(&service).await.unwrap().is_empty());
    assert!(credentials.0.lock().unwrap().is_empty());
    let paths = fixture.finish();
    assert!(paths.iter().any(|path| path.starts_with("/api/issues/NGG-7")));
    assert!(paths.iter().any(|path| path.starts_with("/asset.png")));
}
