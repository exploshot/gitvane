use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use gitvane_core::gitvane_account::GitVaneAccountRelay;
use providers::credential_store::Keychain;
use providers::gitvane_account::{OsGitVaneAccountStore, RelayClient, RelayOrigin};
use providers::transport::ReqwestTransport;
use shared_errors::Error;
use shared_types::gitvane_account::{
    GitVaneConnectionState, GitVaneEndpointStatus, GitVaneEnrollmentPoll,
};
use workspace_runtime::gitvane_account::AccountRelay;

const MAX_REQUEST_BYTES: usize = 16_384;
const DEVICE_TOKEN: &str = "fixture-device-token-never-live";
const DEVICE_ID: &str = "00112233-4455-6677-8899-aabbccddeeff";

#[derive(Default)]
struct MemoryKeychain {
    records: Mutex<HashMap<(String, String), Vec<u8>>>,
}

impl Keychain for MemoryKeychain {
    fn read(
        &self,
        service: &str,
        account: &str,
    ) -> std::result::Result<Option<Vec<u8>>, keyring::Error> {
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

fn read_request(stream: &mut std::net::TcpStream) -> String {
    let mut request = Vec::new();
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
        assert!(request.len() < MAX_REQUEST_BYTES);
    }
    let headers = String::from_utf8(request).unwrap();
    let length = headers
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase().strip_prefix("content-length:").map(str::to_owned)
        })
        .map(|value| value.trim().parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    format!("{headers}{}", String::from_utf8(body).unwrap())
}

fn serve(
    listener: TcpListener,
    script: Vec<(&'static str, String)>,
) -> thread::JoinHandle<Vec<String>> {
    thread::spawn(move || {
        let mut requests = Vec::new();
        for (status_line, body) in script {
            let (mut stream, _) = listener.accept().unwrap();
            requests.push(read_request(&mut stream));
            if status_line.is_empty() {
                continue;
            }
            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
        requests
    })
}

#[tokio::test]
async fn approved_device_is_stored_reported_and_a_second_connect_is_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin_text = format!("http://{}/", listener.local_addr().unwrap());
    let enrolled = format!(
        r#"{{"device_code":"fixture-device-code","user_code":"ABCD-EFGH","verification_uri":"{origin_text}link","expires_in":600,"interval":5}}"#
    );
    let approved = format!(r#"{{"device_token":"{DEVICE_TOKEN}","device_id":"{DEVICE_ID}"}}"#);
    let devices = format!(r#"[{{"id":"{DEVICE_ID}","revoked":false}}]"#);
    let server = serve(
        listener,
        vec![
            ("201 Created", enrolled),
            ("200 OK", approved),
            ("200 OK", devices),
            ("204 No Content", String::new()),
        ],
    );
    let origin = RelayOrigin::parse(&origin_text).unwrap();
    let keychain = Arc::new(MemoryKeychain::default());
    let store = OsGitVaneAccountStore::with_keychain(&origin, keychain.clone());
    let transport = Arc::new(ReqwestTransport::oauth_loopback_fixture().unwrap());
    let relay = GitVaneAccountRelay::with_key_vault(
        RelayClient::new(transport, origin),
        store,
        Arc::new(Identity),
    );

    assert_eq!(relay.status().await.unwrap().state, GitVaneConnectionState::Disconnected);
    assert!(matches!(relay.disconnect().await, Err(Error::GitVaneAccountNotConnected)));

    let attempt = relay.enroll().await.unwrap();
    assert_eq!(attempt.user_code, "ABCD-EFGH");
    let polled = relay.poll(&attempt.credential).await.unwrap();
    assert!(
        matches!(polled, GitVaneEnrollmentPoll::Approved { ref device_id } if device_id == DEVICE_ID)
    );
    assert_eq!(keychain.records.lock().unwrap().len(), 1);

    let status = relay.status().await.unwrap();
    assert_eq!(status.state, GitVaneConnectionState::Connected);
    assert_eq!(status.device_id.as_deref(), Some(DEVICE_ID));

    assert!(matches!(relay.enroll().await, Err(Error::GitVaneAccountAlreadyConnected)));

    relay.disconnect().await.unwrap();
    assert!(keychain.records.lock().unwrap().is_empty());
    assert_eq!(relay.status().await.unwrap().state, GitVaneConnectionState::Disconnected);

    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 4);
    let body: serde_json::Value =
        serde_json::from_str(requests[1].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(
        body["endpoint_key"],
        team_docs::DeviceKey::load_existing(&Identity).unwrap().unwrap().device_id().to_hex()
    );
    assert_eq!(body["endpoint_proof"].as_str().unwrap().len(), 128);
    assert!(requests[2].contains(&format!("Bearer {DEVICE_TOKEN}")));
    assert!(requests[3].starts_with(&format!("DELETE /v1/devices/{DEVICE_ID} ")));
}

struct Identity;
impl team_docs::KeyVault for Identity {
    fn read(&self) -> shared_errors::Result<Option<Vec<u8>>> {
        Ok(Some(vec![7; 32]))
    }
    fn write(&self, _: &[u8]) -> shared_errors::Result<()> {
        panic!("existing key")
    }
}

#[tokio::test]
async fn existing_device_binds_once() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin =
        RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let devices = format!(r#"[{{"id":"{DEVICE_ID}","revoked":false}}]"#);
    let server = serve(
        listener,
        vec![("200 OK", devices.clone()), ("204 No Content", String::new()), ("200 OK", devices)],
    );
    let store = OsGitVaneAccountStore::with_keychain(&origin, Arc::new(MemoryKeychain::default()));
    store
        .save(&providers::gitvane_account::DeviceCredential {
            device_id: DEVICE_ID.to_owned(),
            token: providers::oauth::secret::OAuthSecret::new(DEVICE_TOKEN).unwrap(),
        })
        .unwrap();
    let relay = GitVaneAccountRelay::with_key_vault(
        RelayClient::new(Arc::new(ReqwestTransport::oauth_loopback_fixture().unwrap()), origin),
        store,
        Arc::new(Identity),
    );
    for _ in 0..2 {
        assert_eq!(relay.status().await.unwrap().state, GitVaneConnectionState::Connected);
    }
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].starts_with("PUT /v1/devices/endpoint-key "));
}

#[tokio::test]
async fn failed_binding_is_not_cached_and_unauthorized_devices_are_revoked() {
    for (status, code) in [
        ("401 Unauthorized", "unauthorized"),
        ("409 Conflict", "endpoint_key_in_use"),
        ("400 Bad Request", "invalid_endpoint_proof"),
        ("404 Not Found", ""),
        ("405 Method Not Allowed", ""),
        ("503 Service Unavailable", "unavailable"),
        ("", "connection_closed"),
        ("429 Too Many Requests", "slow_down"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin =
            RelayOrigin::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let devices = format!(r#"[{{"id":"{DEVICE_ID}","revoked":false}}]"#);
        let server = serve(
            listener,
            vec![
                ("200 OK", devices.clone()),
                (status, code.to_owned()),
                ("200 OK", devices),
                ("204 No Content", String::new()),
            ],
        );
        let store =
            OsGitVaneAccountStore::with_keychain(&origin, Arc::new(MemoryKeychain::default()));
        store
            .save(&providers::gitvane_account::DeviceCredential {
                device_id: DEVICE_ID.to_owned(),
                token: providers::oauth::secret::OAuthSecret::new(DEVICE_TOKEN).unwrap(),
            })
            .unwrap();
        let relay = GitVaneAccountRelay::with_key_vault(
            RelayClient::new(Arc::new(ReqwestTransport::oauth_loopback_fixture().unwrap()), origin),
            store,
            Arc::new(Identity),
        );
        let result = relay.status().await.unwrap();
        assert_eq!(result.device_id.as_deref(), Some(DEVICE_ID));
        if code == "unauthorized" {
            assert_eq!(result.state, GitVaneConnectionState::Revoked);
        } else {
            assert_eq!(result.state, GitVaneConnectionState::Connected);
            if code == "connection_closed" {
                assert!(matches!(result.endpoint, Some(GitVaneEndpointStatus::Unbound { .. })));
            } else {
                let expected = match code {
                    "endpoint_key_in_use" => "gitvane_endpoint_key_in_use",
                    "invalid_endpoint_proof" => "gitvane_invalid_endpoint_proof",
                    _ => "gitvane_relay_rejected",
                };
                assert_eq!(
                    result.endpoint,
                    Some(GitVaneEndpointStatus::Unbound { code: expected.to_owned() })
                );
            }
        }
        let retried = relay.status().await.unwrap();
        assert_eq!(retried.state, GitVaneConnectionState::Connected);
        assert_eq!(retried.endpoint, Some(GitVaneEndpointStatus::Bound));
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(requests[1].starts_with("PUT /v1/devices/endpoint-key "));
        assert!(requests[3].starts_with("PUT /v1/devices/endpoint-key "));
    }
}

struct CompletedTransport {
    inner: ReqwestTransport,
    completed: tokio::sync::mpsc::UnboundedSender<()>,
}

impl providers::transport::HttpTransport for CompletedTransport {
    fn send(&self, request: reqwest::Request) -> providers::transport::ResponseFuture<'_> {
        Box::pin(async move {
            let response = providers::transport::HttpTransport::send(&self.inner, request).await;
            self.completed.send(()).unwrap();
            response
        })
    }
}

#[tokio::test]
async fn poll_conflict_through_service_explains_how_to_release_the_old_device() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin_text = format!("http://{}/", listener.local_addr().unwrap());
    let enrolled = format!(
        r#"{{"device_code":"fixture-device-code","user_code":"ABCD-EFGH","verification_uri":"{origin_text}link","expires_in":600,"interval":5}}"#
    );
    let server = serve(
        listener,
        vec![
            ("201 Created", enrolled),
            ("409 Conflict", "endpoint_key_in_use".to_owned()),
            ("409 Conflict", "endpoint_key_in_use".to_owned()),
            ("409 Conflict", "endpoint_key_in_use".to_owned()),
        ],
    );
    let origin = RelayOrigin::parse(&origin_text).unwrap();
    let keychain = Arc::new(MemoryKeychain::default());
    let (completed, mut responses) = tokio::sync::mpsc::unbounded_channel();
    let relay = GitVaneAccountRelay::with_key_vault(
        RelayClient::new(
            Arc::new(CompletedTransport {
                inner: ReqwestTransport::oauth_loopback_fixture().unwrap(),
                completed,
            }),
            origin.clone(),
        ),
        OsGitVaneAccountStore::with_keychain(&origin, keychain.clone()),
        Arc::new(Identity),
    );
    let service = workspace_runtime::gitvane_account::GitVaneAccountService::new(Arc::new(relay));
    let enrollment = service.begin().await.unwrap();
    responses.recv().await.unwrap();
    const WALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);
    const POLL_FAILURES: usize = 3;
    tokio::time::pause();
    for _ in 0..POLL_FAILURES {
        tokio::task::yield_now().await;
        tokio::time::advance(std::time::Duration::from_secs(u64::from(
            enrollment.poll_interval_seconds,
        )))
        .await;
        tokio::time::resume();
        tokio::time::timeout(WALL_BUDGET, responses.recv()).await.unwrap().unwrap();
        tokio::time::pause();
    }
    let error = service.status().await.unwrap_err();
    tokio::time::resume();
    assert!(matches!(error, Error::GitVaneEndpointKeyInUse));
    assert_eq!(error.code(), "gitvane_endpoint_key_in_use");
    assert!(error.to_string().contains("revoke the old device on the web"));
    assert_eq!(service.status().await.unwrap().state, GitVaneConnectionState::Disconnected);
    assert!(OsGitVaneAccountStore::with_keychain(&origin, keychain).load().unwrap().is_none());
    assert_eq!(server.join().unwrap().len(), 4);
}
