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
use shared_types::gitvane_account::{GitVaneConnectionState, GitVaneEnrollmentPoll};
use workspace_runtime::gitvane_account::AccountRelay;

const MAX_REQUEST_BYTES: usize = 16_384;
const DEVICE_TOKEN: &str = "fixture-device-token-never-live";
const DEVICE_ID: &str = "dev-0001";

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
    headers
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
    let relay = GitVaneAccountRelay::new(RelayClient::new(transport, origin), store);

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
    assert!(requests[2].contains(&format!("Bearer {DEVICE_TOKEN}")));
    assert!(requests[3].starts_with(&format!("DELETE /v1/devices/{DEVICE_ID} ")));
}
