use crate::common;

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::{CommandFactory, Parser};
use gitvane_cli::{Cli, commands::Command};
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
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::{RepositoryTrackerBinding, TrackerConnection};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const EXPECTED_COMMAND_LEAVES: usize = 22;
const PROVIDER_SECRET: &str = "fake-provider-secret-never-print";
const PROVIDER_SECRET_ENV: &str = "GV_NGG_1538_PROVIDER_SECRET";
const PROVIDER_RESPONSE_TIMEOUT: Duration = Duration::from_secs(20);
const PROVIDER_CERT_SERIAL: u32 = 1538;
const MAX_PROVIDER_REQUEST_HEADER_BYTES: usize = 16_384;

#[derive(Default)]
struct FixtureProviderCredentials {
    saved: Mutex<HashSet<String>>,
}

impl ApiCredentialStore for FixtureProviderCredentials {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken, shared_errors::Error> {
        if self.saved.lock().unwrap().contains(&scope.id()) {
            ApiToken::new(PROVIDER_SECRET)
        } else {
            Err(shared_errors::Error::MissingCredential {
                host: scope.instance().origin().host().to_owned(),
                username: None,
            })
        }
    }

    fn save(&self, scope: &AccountScope, _: &ApiToken) -> Result<(), shared_errors::Error> {
        self.saved.lock().unwrap().insert(scope.id());
        Ok(())
    }

    fn disconnect(&self, scope: &AccountScope) -> Result<(), shared_errors::Error> {
        self.saved.lock().unwrap().remove(&scope.id());
        Ok(())
    }
}

fn provider_certificate() -> (SslAcceptor, String) {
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
            &BigNum::from_u32(PROVIDER_CERT_SERIAL).unwrap().to_asn1_integer().unwrap(),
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

fn provider_reply(path: &str, web_origin: &str) -> serde_json::Value {
    if path.starts_with("/api/v3/user") {
        serde_json::json!({"id": 1, "login": "fixture-user"})
    } else if path.starts_with("/api/v3/meta") {
        serde_json::json!({"installed_version": "3.21.0"})
    } else if path.starts_with("/api/v3/repos/team/repo/issues/9") {
        serde_json::json!({
            "number": 8, "state": "open", "title": "Wrong issue",
            "user": {"login": "author"},
            "html_url": format!("{web_origin}/team/repo/issues/8")
        })
    } else if path.starts_with("/api/v3/repos/team/repo/issues/7") {
        serde_json::json!({
            "number": 7, "state": "open", "title": "Local issue",
            "user": {"login": "author"},
            "html_url": format!("{web_origin}/team/repo/issues/7")
        })
    } else if path.starts_with("/api/v3/repos/team/repo/issues?") {
        serde_json::json!([{
            "number": 7, "state": "open", "title": "Local issue",
            "user": {"login": "author"},
            "html_url": format!("{web_origin}/team/repo/issues/7")
        }])
    } else if path.starts_with("/api/v3/repos/team/repo") {
        serde_json::json!({
            "id": 42, "full_name": "team/repo", "fork": false,
            "default_branch": "main",
            "html_url": format!("{web_origin}/team/repo")
        })
    } else {
        panic!("unexpected provider path: {path}")
    }
}

#[tokio::test]
async fn provider_accounts_and_issue_reads_use_a_local_tls_fixture_and_refuse_wrong_issue_data() {
    let temp = tempfile::tempdir().unwrap();
    let (acceptor, pem) = provider_certificate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let web_origin = format!("https://localhost:{}", listener.local_addr().unwrap().port());
    let api_origin = format!("{web_origin}/api/v3");
    let connection_id = format!("github|{api_origin}|1");
    let sql = Arc::new(store::open_app_sql_store(temp.path()).unwrap());
    let credentials = Arc::new(FixtureProviderCredentials::default());
    let service = gitvane_core::provider_service::ProviderService::with_stores(
        Arc::clone(&sql),
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn ApiCredentialStore>,
        Arc::new(providers::oauth::secret::OsOAuthCredentialStore),
    )
    .unwrap();
    let server_origin = web_origin.clone();
    let (stop, stopped) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + PROVIDER_RESPONSE_TIMEOUT;
        let mut paths = Vec::new();
        while stopped.try_recv().is_err() {
            match listener.accept() {
                Ok((stream, _)) => {
                    let mut stream = acceptor.accept(stream).unwrap();
                    let mut header = Vec::new();
                    while !header.ends_with(b"\r\n\r\n") {
                        assert!(header.len() < MAX_PROVIDER_REQUEST_HEADER_BYTES);
                        let mut byte = [0_u8];
                        stream.read_exact(&mut byte).unwrap();
                        header.push(byte[0]);
                    }
                    let request = String::from_utf8(header).unwrap();
                    assert!(request.contains(PROVIDER_SECRET));
                    let path = request
                        .lines()
                        .next()
                        .unwrap()
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .to_owned();
                    let body = provider_reply(&path, &server_origin).to_string();
                    paths.push(path);
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).unwrap();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "provider fixture timed out");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("fake provider endpoint failed: {error}"),
            }
        }
        paths
    });
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(args)
            .env("GITVANE_DATA_DIR", temp.path())
            .env(PROVIDER_SECRET_ENV, PROVIDER_SECRET)
            .env("NO_PROXY", "localhost")
            .output()
            .unwrap()
    };
    let request = shared_types::provider::ProviderConnectRequest {
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::SelfHosted,
        api_origin,
        web_origin,
        token: PROVIDER_SECRET.to_owned(),
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: Some(pem),
    };
    let transport = gitvane_core::provider_accounts::connect_transport(&request).unwrap();
    let connected = service.connect_with_transport(request, transport).await.unwrap();
    assert_eq!(connected.connection_id, connection_id);
    assert_eq!(service.accounts().await.unwrap().accounts.len(), 1);
    assert_eq!(credentials.saved.lock().unwrap().len(), 1);
    let saved = run(&["account", "provider", "list", "--json"]);
    assert_eq!(saved.status.code(), Some(0));
    let saved_reply: serde_json::Value = serde_json::from_slice(&saved.stdout).unwrap();
    assert_eq!(saved_reply["result"]["accounts"].as_array().unwrap().len(), 1);
    let mapped = run(&[
        "account",
        "provider",
        "map",
        "--connection-id",
        &connection_id,
        "--full-path",
        "team/repo",
        "--token-env",
        PROVIDER_SECRET_ENV,
        "--json",
    ]);
    assert_eq!(mapped.status.code(), Some(0), "{}", String::from_utf8_lossy(&mapped.stdout));
    let map_reply: serde_json::Value = serde_json::from_slice(&mapped.stdout).unwrap();
    assert_eq!(map_reply["result"]["fullPath"], "team/repo");
    let listed = run(&[
        "issue",
        "provider",
        "list",
        "--connection-id",
        &connection_id,
        "--repository",
        "team/repo",
        "--token-env",
        PROVIDER_SECRET_ENV,
        "--json",
    ]);
    assert_eq!(listed.status.code(), Some(0), "{}", String::from_utf8_lossy(&listed.stdout));
    let list_reply: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(list_reply["result"]["items"][0]["number"], 7);
    let shown = run(&[
        "issue",
        "provider",
        "show",
        "--connection-id",
        &connection_id,
        "--repository",
        "team/repo",
        "--token-env",
        PROVIDER_SECRET_ENV,
        "7",
    ]);
    assert_eq!(shown.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&shown.stdout).contains("Local issue"));
    let refused = run(&[
        "issue",
        "provider",
        "show",
        "--connection-id",
        &connection_id,
        "--repository",
        "team/repo",
        "--token-env",
        PROVIDER_SECRET_ENV,
        "9",
        "--json",
    ]);
    service.disconnect(&connection_id).await.unwrap();
    assert!(service.accounts().await.unwrap().accounts.is_empty());
    assert!(credentials.saved.lock().unwrap().is_empty());
    let removed = run(&["account", "provider", "list", "--json"]);
    assert_eq!(removed.status.code(), Some(0));
    let removed_reply: serde_json::Value = serde_json::from_slice(&removed.stdout).unwrap();
    assert_eq!(removed_reply["result"]["accounts"].as_array().unwrap().len(), 0);
    stop.send(()).unwrap();
    let paths = server.join().unwrap();
    assert!(paths.len() >= 8);
    assert!(paths.iter().any(|path| path.contains("/issues?")));
    assert!(paths.iter().any(|path| path.contains("/issues/9")));
    assert_eq!(refused.status.code(), Some(2));
    let failure: serde_json::Value = serde_json::from_slice(&refused.stdout).unwrap();
    common::assert_failure(&failure, "validation", "invalid_input");
    for output in [&saved, &mapped, &listed, &shown, &refused, &removed] {
        assert!(!String::from_utf8_lossy(&output.stdout).contains(PROVIDER_SECRET));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(PROVIDER_SECRET));
    }
}

#[test]
fn borrowed_tracker_failure_keeps_typed_credential_exit() {
    let error = shared_errors::Error::MissingCredential {
        host: "tracker.example".to_owned(),
        username: None,
    };
    let failure = gitvane_cli::Failure::from(&error);
    assert_eq!(failure.code(), "missing_credential");
    assert_eq!(failure.exit_code(), 7);
}

#[test]
fn account_issue_feedback_command_tree_has_every_implemented_path() {
    let expected = [
        "account.provider.list",
        "account.provider.connect",
        "account.provider.disconnect",
        "account.provider.map",
        "account.provider.oauth.availability",
        "account.provider.oauth.begin",
        "account.provider.oauth.poll",
        "account.provider.oauth.cancel",
        "issue.provider.list",
        "issue.provider.show",
        "issue.tracker.connections",
        "issue.tracker.connect",
        "issue.tracker.disconnect",
        "issue.tracker.bindings",
        "issue.tracker.bind",
        "issue.tracker.unbind",
        "issue.tracker.preview",
        "issue.tracker.assigned",
        "issue.tracker.open",
        "issue.tracker.asset",
        "feedback.kinds",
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
        Cli::try_parse_from(["gv", "feedback", "kinds"]).unwrap().command,
        Command::Feedback { .. }
    ));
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
    common::assert_failure(&reply, "remote_transport", "transport");
}

#[test]
fn oauth_begin_refuses_a_provider_without_a_cli_device_flow() {
    let temp = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "begin", "--kind", "gitlab", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn oauth_device_sign_in_survives_separate_cli_invocations_and_redacts_secrets() {
    let temp = tempfile::tempdir().unwrap();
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
    };
    store::put_tracker_connection(&sql, &connection).unwrap();
    let binding = RepositoryTrackerBinding {
        repository_path: fixture.path.to_str().unwrap().to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    store::put_repository_tracker_binding(&sql, &binding).unwrap();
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
                    }}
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
                    }}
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
