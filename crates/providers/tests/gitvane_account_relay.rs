use providers::gitvane_account::{RelayClient, RelayOrigin, RelayPoll};
use providers::oauth::secret::OAuthSecret;
use providers::transport::ReqwestTransport;
use shared_errors::Error;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

const MAX_REQUEST_BYTES: usize = 16_384;
const DEVICE_TOKEN: &str = "fixture-device-token-never-live";
const DEVICE_ID: &str = "dev-0001";

struct Scripted {
    status_line: &'static str,
    body: String,
}

fn scripted(status_line: &'static str, body: &str) -> Scripted {
    Scripted { status_line, body: body.to_owned() }
}

fn read_request(stream: &mut std::net::TcpStream) -> String {
    let mut request = Vec::new();
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).expect("request byte");
        request.push(byte[0]);
        assert!(request.len() < MAX_REQUEST_BYTES);
    }
    let headers = String::from_utf8(request.clone()).expect("headers");
    let length = headers
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase().strip_prefix("content-length:").map(str::to_owned)
        })
        .map(|value| value.trim().parse::<usize>().expect("content length"))
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).expect("request body");
    format!("{headers}{}", String::from_utf8(body).expect("body"))
}

fn serve(listener: TcpListener, script: Vec<Scripted>) -> thread::JoinHandle<Vec<String>> {
    thread::spawn(move || {
        let mut requests = Vec::new();
        for reply in script {
            let (mut stream, _) = listener.accept().expect("client connection");
            requests.push(read_request(&mut stream));
            let response = format!(
                "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.status_line,
                reply.body.len(),
                reply.body
            );
            stream.write_all(response.as_bytes()).expect("response");
        }
        requests
    })
}

fn client(origin: &str) -> RelayClient {
    let transport = ReqwestTransport::oauth_loopback_fixture().expect("transport");
    RelayClient::new(Arc::new(transport), RelayOrigin::parse(origin).expect("origin"))
}

#[tokio::test]
async fn enrollment_polls_to_approval_then_lists_and_revokes() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let origin = format!("http://{}/", listener.local_addr().expect("address"));
    let enrolled = format!(
        r#"{{"device_code":"fixture-device-code","user_code":"ABCD-EFGH","verification_uri":"{origin}link","expires_in":600,"interval":5}}"#
    );
    let approved = format!(r#"{{"device_token":"{DEVICE_TOKEN}","device_id":"{DEVICE_ID}"}}"#);
    let devices = format!(r#"[{{"id":"{DEVICE_ID}","revoked":false}}]"#);
    let server = serve(
        listener,
        vec![
            scripted("201 Created", &enrolled),
            scripted("400 Bad Request", "authorization_pending"),
            scripted("400 Bad Request", "slow_down"),
            scripted("200 OK", &approved),
            scripted("200 OK", &devices),
            scripted("204 No Content", ""),
        ],
    );
    let relay = client(&origin);

    let enrollment = relay.enroll("macos", "macos").await.expect("enroll");
    assert_eq!(enrollment.user_code, "ABCD-EFGH");
    assert!(enrollment.verification_url.starts_with(&origin));

    assert!(matches!(
        relay.poll(&enrollment.device_code).await.expect("pending"),
        RelayPoll::Pending
    ));
    assert!(matches!(
        relay.poll(&enrollment.device_code).await.expect("slow"),
        RelayPoll::SlowDown
    ));
    let token = match relay.poll(&enrollment.device_code).await.expect("approved") {
        RelayPoll::Approved { device_id, token } => {
            assert_eq!(device_id, DEVICE_ID);
            token
        }
        other => panic!("expected approval, got {other:?}"),
    };

    let listed = relay.list_devices(&token).await.expect("devices");
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].revoked);
    relay.revoke(&token, DEVICE_ID).await.expect("revoke");

    let requests = server.join().expect("server");
    assert_eq!(requests.len(), 6);
    assert!(requests[0].starts_with("POST /v1/devices/enroll "));
    assert!(requests[1].starts_with("POST /v1/devices/enroll/token "));
    assert!(requests[4].starts_with("GET /v1/devices "));
    assert!(requests[4].contains(&format!("Bearer {DEVICE_TOKEN}")));
    assert!(requests[5].starts_with(&format!("DELETE /v1/devices/{DEVICE_ID} ")));
}

#[tokio::test]
async fn cross_origin_verification_uri_is_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let origin = format!("http://{}/", listener.local_addr().expect("address"));
    let enrolled = r#"{"device_code":"fixture-device-code","user_code":"ABCD-EFGH","verification_uri":"https://evil.example/link","expires_in":600,"interval":5}"#;
    let server = serve(listener, vec![scripted("201 Created", enrolled)]);

    let outcome = client(&origin).enroll("macos", "macos").await;

    assert!(matches!(outcome, Err(Error::GitVaneRelayRejected { .. })));
    assert_eq!(server.join().expect("server").len(), 1);
}

#[tokio::test]
async fn denied_and_expired_codes_decide_the_poll() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let origin = format!("http://{}/", listener.local_addr().expect("address"));
    let server = serve(
        listener,
        vec![
            scripted("400 Bad Request", "access_denied"),
            scripted("400 Bad Request", "expired_token"),
        ],
    );
    let relay = client(&origin);
    let code = OAuthSecret::new("fixture-device-code").expect("code");

    assert!(matches!(relay.poll(&code).await.expect("denied"), RelayPoll::Denied));
    assert!(matches!(relay.poll(&code).await.expect("expired"), RelayPoll::Expired));
    assert_eq!(server.join().expect("server").len(), 2);
}
