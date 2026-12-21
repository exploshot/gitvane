use crate::common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::Parser;
use gitvane_cli::commands::issue::{
    IssueCommand, ProviderIssueCommand, ProviderIssueStateArg, TrackerCommand,
    provider_browse_with, provider_list_with, tracker_browse_with,
};
use gitvane_cli::{Cli, Command};
use gitvane_core::issue_trackers::{self, TrackerService};
use gitvane_core::provider_commands::{ProviderFuture, ProviderIssueBrowserSource};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use providers::contract::dto::{RepositoryPermissions, RepositorySummary};
use providers::contract::identity::{
    AccountId, AccountScope, ProviderInstance, RemoteRepositoryId,
};
use providers::transport::origin::InstanceOrigin;
use shared_errors::Error;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderIssuePage, ProviderIssueState, ProviderKind,
    ProviderProfile, ProviderRepository, ProviderTokenKind,
};
use shared_types::{RepositoryTrackerBinding, TrackerConnection};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const PROVIDER_TOKEN_ENV: &str = "GV_NGG_1621_PROVIDER_TOKEN";
const PROVIDER_TOKEN: &str = "fixture-provider-token";
const SERVER_TIMEOUT: Duration = Duration::from_secs(20);
const SERVER_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_REQUEST_HEADER_BYTES: usize = 16_384;
const LOOPBACK_NO_PROXY: &str = "localhost,127.0.0.1";
const GRAPHQL_PATH: &str = "/api/graphql";
const CERTIFICATE_SERIAL: u32 = 1621;

fn provider_test_certificate() -> (SslAcceptor, String) {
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
    (acceptor.build(), String::from_utf8(certificate.to_pem().unwrap()).unwrap())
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

struct ProviderTestServer {
    origin: String,
    root: String,
    stop: mpsc::Sender<()>,
    thread: std::thread::JoinHandle<Vec<String>>,
}

impl ProviderTestServer {
    fn start() -> Self {
        let (acceptor, root) = provider_test_certificate();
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
                        assert!(request.contains(PROVIDER_TOKEN));
                        let path = request
                            .lines()
                            .next()
                            .unwrap()
                            .split_whitespace()
                            .nth(1)
                            .unwrap()
                            .to_owned();
                        let path = recorded_path(path, &request, &mut stream);
                        let body = provider_test_response(&path, &server_origin).to_string();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        stream.write_all(response.as_bytes()).unwrap();
                        paths.push(path);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "provider fixture timed out");
                        std::thread::sleep(SERVER_POLL_INTERVAL);
                    }
                    Err(error) => panic!("provider fixture failed: {error}"),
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

fn provider_test_response(path: &str, origin: &str) -> serde_json::Value {
    if path == "/api/v3/user" {
        serde_json::json!({"id": 1, "login": "fixture-user"})
    } else if path == "/api/v3/meta" {
        serde_json::json!({"installed_version": "3.21.0"})
    } else if path == "/api/v3/repos/team/repo" {
        serde_json::json!({
            "id": 42, "full_name": "team/repo", "fork": false,
            "default_branch": "main", "html_url": format!("{origin}/team/repo")
        })
    } else if path.starts_with(GRAPHQL_PATH) {
        let (number, state, title) = if path.ends_with("state=closed") {
            (6, "CLOSED", "Closed issue")
        } else {
            (7, "OPEN", "Open issue")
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
    } else {
        panic!("unexpected provider path: {path}")
    }
}

fn provider_repository() -> ProviderRepository {
    ProviderRepository {
        connection_id: CONNECTION_ID.to_owned(),
        remote_id: "42".to_owned(),
        full_path: "team/repo".to_owned(),
        web_url: "https://github.com/team/repo".to_owned(),
        can_write: false,
    }
}

struct BrowserSource {
    scope: AccountScope,
    mapped: RepositorySummary,
}

impl BrowserSource {
    fn new() -> Self {
        let instance = ProviderInstance::new(
            ProviderKind::GitHub,
            ProviderDeployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        );
        Self {
            scope: AccountScope::new(instance, AccountId::new("1").unwrap()),
            mapped: RepositorySummary {
                remote_id: RemoteRepositoryId::new("42").unwrap(),
                full_path: "team/repo".to_owned(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: "https://github.com/team/repo".to_owned(),
            },
        }
    }
}

impl ProviderIssueBrowserSource for BrowserSource {
    fn issue_browser_repository<'a>(
        &'a self,
        _: &'a ProviderRepository,
    ) -> ProviderFuture<'a, (AccountScope, RepositorySummary)> {
        Box::pin(async move { Ok((self.scope.clone(), self.mapped.clone())) })
    }
}

#[tokio::test]
async fn provider_list_passes_selected_open_and_closed_state() {
    for (selection, expected) in
        [("open", ProviderIssueState::Open), ("closed", ProviderIssueState::Closed)]
    {
        let parsed = Cli::try_parse_from([
            "gv",
            "issue",
            "provider",
            "list",
            "--connection-id",
            CONNECTION_ID,
            "--repository",
            "team/repo",
            "--state",
            selection,
        ])
        .unwrap();
        let Command::Issue {
            command: IssueCommand::Provider { command: ProviderIssueCommand::List { state, .. } },
        } = parsed.command
        else {
            panic!("provider list command was not parsed");
        };
        let output = provider_list_with(
            provider_repository(),
            Some("next".to_owned()),
            state.into(),
            |repository, cursor, actual| async move {
                assert_eq!(repository.full_path, "team/repo");
                assert_eq!(cursor.as_deref(), Some("next"));
                assert_eq!(actual, expected);
                Ok(ProviderIssuePage { items: Vec::new(), records: Vec::new(), next_cursor: None })
            },
        )
        .await
        .unwrap();
        assert_eq!(output.command, "issue.provider.list");
    }
    let default = Cli::try_parse_from([
        "gv",
        "issue",
        "provider",
        "list",
        "--connection-id",
        CONNECTION_ID,
        "--repository",
        "team/repo",
    ])
    .unwrap();
    assert!(matches!(
        default.command,
        Command::Issue {
            command: IssueCommand::Provider {
                command: ProviderIssueCommand::List { state: ProviderIssueStateArg::Open, .. }
            }
        }
    ));
    assert!(
        Cli::try_parse_from([
            "gv",
            "issue",
            "provider",
            "list",
            "--connection-id",
            CONNECTION_ID,
            "--repository",
            "team/repo",
            "--state",
            "merged",
        ])
        .is_err()
    );
}

#[test]
fn provider_list_closed_state_reaches_core_listing_through_gv() {
    let server = ProviderTestServer::start();
    let data_dir = tempfile::tempdir().unwrap();
    let api_origin = format!("{}/api/v3", server.origin);
    let connection_id = format!("github|{api_origin}|1");
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: connection_id.clone(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::SelfHosted,
            account_id: "1".to_owned(),
            login: "fixture-user".to_owned(),
            api_origin,
            web_origin: server.origin.clone(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: Some(server.root.clone()),
        oauth: None,
    };
    let sql = store::open_app_sql_store(data_dir.path()).unwrap();
    store::put_provider_profile(&sql, &profile).unwrap();
    crate::common::close_gui_owner(&sql, data_dir.path());
    drop(sql);

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "issue",
            "provider",
            "list",
            "--connection-id",
            &connection_id,
            "--repository",
            "team/repo",
            "--state",
            "closed",
            "--token-env",
            PROVIDER_TOKEN_ENV,
            "--json",
        ])
        .env("GITVANE_DATA_DIR", data_dir.path())
        .env(PROVIDER_TOKEN_ENV, PROVIDER_TOKEN)
        .env("NO_PROXY", LOOPBACK_NO_PROXY)
        .env("no_proxy", LOOPBACK_NO_PROXY)
        .output()
        .unwrap();
    let paths = server.finish();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["command"], "issue.provider.list");
    let items = reply["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["number"], 6);
    assert_eq!(items[0]["state"], "closed");
    let issue_paths: Vec<_> = paths.iter().filter(|path| path.starts_with(GRAPHQL_PATH)).collect();
    assert_eq!(issue_paths, ["/api/graphql?state=closed"]);
}

#[tokio::test]
async fn provider_browse_validates_account_and_repository_before_opening() {
    let source = BrowserSource::new();
    let opened = AtomicBool::new(false);
    let output = provider_browse_with(&source, provider_repository(), 7, |url| {
        assert_eq!(url, "https://github.com/team/repo/issues/7");
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap();
    assert!(opened.load(Ordering::SeqCst));
    assert_eq!(output.command, "issue.provider.browse");

    let mut wrong_account = provider_repository();
    wrong_account.connection_id = "another".to_owned();
    let opened = AtomicBool::new(false);
    let refused = provider_browse_with(&source, wrong_account, 7, |_| {
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(refused.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let mut changed = BrowserSource::new();
    changed.mapped.remote_id = RemoteRepositoryId::new("99").unwrap();
    let opened = AtomicBool::new(false);
    let refused = provider_browse_with(&changed, provider_repository(), 7, |_| {
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(refused.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let mut changed_path = BrowserSource::new();
    changed_path.mapped.full_path = "team/renamed".to_owned();
    let opened = AtomicBool::new(false);
    let refused = provider_browse_with(&changed_path, provider_repository(), 7, |_| {
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(refused.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let opened = AtomicBool::new(false);
    let refused = provider_browse_with(&source, provider_repository(), 0, |_| {
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_ne!(refused.exit_code(), 0);
    assert!(!opened.load(Ordering::SeqCst));
}

#[tokio::test]
async fn provider_browse_reports_opener_failure() {
    let failure = provider_browse_with(&BrowserSource::new(), provider_repository(), 7, |_| {
        Err(Error::Ipc { detail: "browser unavailable".to_owned() })
    })
    .await
    .unwrap_err();
    assert!(failure.message().contains("browser unavailable"));
}

#[test]
fn provider_browse_refuses_missing_account_before_opening() {
    let directory = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "provider", "browse", "unknown", "team/repo", "7", "--json"])
        .env("GITVANE_DATA_DIR", directory.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "record_not_found", "not_found");
}

#[test]
fn tracker_browse_parses_positional_connection_and_issue() {
    let parsed =
        Cli::try_parse_from(["gv", "issue", "tracker", "browse", "tracker", "NGG-7"]).unwrap();
    assert!(matches!(
        parsed.command,
        Command::Issue {
            command: IssueCommand::Tracker {
                command: TrackerCommand::Browse { connection_id, issue_id }
            }
        } if connection_id == "tracker" && issue_id == "NGG-7"
    ));
}

#[test]
fn tracker_browse_binary_refuses_unbound_repository() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "tracker", "browse", "tracker", "NGG-7", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[tokio::test]
async fn tracker_browse_preserves_repository_binding_and_reports_opener_failure() {
    let fixture = common::repository();
    let other = common::repository();
    let database = Arc::new(store::open_app_sql_store(fixture.temp.path()).unwrap());
    let service = TrackerService::new(Arc::clone(&database));
    store::put_tracker_connection(
        &database,
        &TrackerConnection {
            connection_id: "tracker".to_owned(),
            base_url: "https://tracker.example/".to_owned(),
            label: "Tracker".to_owned(),
            source: Default::default(),
        },
    )
    .unwrap();
    store::put_repository_tracker_binding(
        &database,
        &RepositoryTrackerBinding {
            repository_path: fixture.path.to_str().unwrap().to_owned(),
            connection_id: "tracker".to_owned(),
            prefixes: vec!["NGG".to_owned()],
        },
    )
    .unwrap();
    let admitted = |store: Arc<store::SqlStore>, path: String| async move {
        issue_trackers::bindings_from_sources(
            &store,
            &path,
            &workspace_runtime::reads::issue_prefix_sources(&path)?,
        )
    };
    let output = tracker_browse_with(
        &service,
        fixture.path.to_str().unwrap().to_owned(),
        "tracker".to_owned(),
        "NGG-7".to_owned(),
        admitted,
        |url| {
            assert_eq!(url, "https://tracker.example/issue/NGG-7");
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(output.command, "issue.tracker.browse");

    let opened = AtomicBool::new(false);
    let refusal = tracker_browse_with(
        &service,
        other.path.to_str().unwrap().to_owned(),
        "tracker".to_owned(),
        "NGG-7".to_owned(),
        admitted,
        |_| {
            opened.store(true, Ordering::SeqCst);
            Ok(())
        },
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let opened = AtomicBool::new(false);
    let refusal = tracker_browse_with(
        &service,
        fixture.path.to_str().unwrap().to_owned(),
        "tracker".to_owned(),
        "OTHER-7".to_owned(),
        admitted,
        |_| {
            opened.store(true, Ordering::SeqCst);
            Ok(())
        },
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let failure = tracker_browse_with(
        &service,
        fixture.path.to_str().unwrap().to_owned(),
        "tracker".to_owned(),
        "NGG-7".to_owned(),
        admitted,
        |_| Err(Error::Ipc { detail: "browser unavailable".to_owned() }),
    )
    .await
    .unwrap_err();
    assert!(failure.message().contains("browser unavailable"));
}
