use ed25519_dalek::{Signature, VerifyingKey};
use providers::gitvane_account::{RelayClient, RelayOrigin, RelayPoll};
use providers::oauth::secret::OAuthSecret;
use providers::transport::ReqwestTransport;
use shared_errors::Error;
use team_docs::{DeviceKey, KeyVault};

struct Identity;

impl KeyVault for Identity {
    fn read(&self) -> shared_errors::Result<Option<Vec<u8>>> {
        Ok(Some(vec![7; 32]))
    }
    fn write(&self, _: &[u8]) -> shared_errors::Result<()> {
        panic!("existing key")
    }
}

pub(crate) fn identity() -> DeviceKey {
    DeviceKey::load_existing(&Identity).unwrap().unwrap()
}

fn verify_message(body: &str, message: &[u8]) {
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    let decode = |field: &str| {
        let hex = body[field].as_str().unwrap();
        hex.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>()
    };
    let key: [u8; 32] = decode("endpoint_key").try_into().unwrap();
    assert_eq!(key, *identity().device_id().as_bytes());
    let proof = Signature::from_slice(&decode("endpoint_proof")).unwrap();
    VerifyingKey::from_bytes(&key).unwrap().verify_strict(message, &proof).unwrap();
}
fn verify_proof(request: &str, origin: &str, domain: &[u8], context: &[u8]) {
    let origin = reqwest::Url::parse(origin).unwrap().origin().ascii_serialization();
    let key = identity().device_id();
    verify_message(
        request.split_once("\r\n\r\n").unwrap().1,
        &[domain, &(origin.len() as u64).to_be_bytes(), origin.as_bytes(), context, key.as_bytes()]
            .concat(),
    );
}

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

const MAX_REQUEST_BYTES: usize = 16_384;
const DEVICE_TOKEN: &str = "fixture-device-token-never-live";
const DEVICE_ID: &str = "00112233-4455-6677-8899-aabbccddeeff";

pub(crate) struct Scripted {
    status_line: &'static str,
    body: String,
}

pub(crate) fn scripted(status_line: &'static str, body: &str) -> Scripted {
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

pub(crate) fn serve(
    listener: TcpListener,
    script: Vec<Scripted>,
) -> thread::JoinHandle<Vec<String>> {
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

pub(crate) fn client(origin: &str) -> RelayClient {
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
        relay.poll(&enrollment.device_code, &identity()).await.expect("pending"),
        RelayPoll::Pending
    ));
    assert!(matches!(
        relay.poll(&enrollment.device_code, &identity()).await.expect("slow"),
        RelayPoll::SlowDown
    ));
    let token = match relay.poll(&enrollment.device_code, &identity()).await.expect("approved") {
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
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(requests[0].split_once("\r\n\r\n").unwrap().1)
            .unwrap(),
        serde_json::json!({"device_name": "macos", "platform": "macos"})
    );
    assert!(requests[1].starts_with("POST /v1/devices/enroll/token "));
    for request in &requests[1..4] {
        verify_proof(request, &origin, b"gitvane.relay.endpoint.enroll.v1", b"fixture-device-code");
    }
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

    assert!(matches!(relay.poll(&code, &identity()).await.expect("denied"), RelayPoll::Denied));
    assert!(matches!(relay.poll(&code, &identity()).await.expect("expired"), RelayPoll::Expired));
    assert_eq!(server.join().expect("server").len(), 2);
}

#[tokio::test]
async fn endpoint_binding_signs_raw_uuid_and_rejects_missing_routes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let server = serve(
        listener,
        vec![
            scripted("204 No Content", ""),
            scripted("404 Not Found", ""),
            scripted("405 Method Not Allowed", ""),
            scripted("401 Unauthorized", "unauthorized"),
            scripted("429 Too Many Requests", "slow_down"),
        ],
    );
    let relay = client(&origin);
    let token = OAuthSecret::new(DEVICE_TOKEN).unwrap();
    relay.bind_endpoint_key(&token, DEVICE_ID, &identity()).await.unwrap();
    for expected in [404, 405, 401, 429] {
        assert!(
            matches!(relay.bind_endpoint_key(&token, DEVICE_ID, &identity()).await, Err(Error::GitVaneRelayRejected { status_code, .. }) if status_code == expected)
        );
    }
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 5);
    for request in &requests {
        assert!(request.starts_with("PUT /v1/devices/endpoint-key "));
        assert!(request.contains(&format!("Bearer {DEVICE_TOKEN}")));
        verify_proof(
            request,
            &origin,
            b"gitvane.relay.endpoint.bind.v1",
            &0x00112233445566778899aabbccddeeff_u128.to_be_bytes(),
        );
    }
}

#[tokio::test]
async fn endpoint_errors_are_typed_on_poll_and_binding() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let codes = [
        ("400 Bad Request", "invalid_endpoint_key"),
        ("400 Bad Request", "invalid_endpoint_proof"),
        ("409 Conflict", "endpoint_key_in_use"),
    ];
    let server = serve(
        listener,
        codes.iter().chain(codes.iter()).map(|(status, code)| scripted(status, code)).collect(),
    );
    let relay = client(&origin);
    let secret = OAuthSecret::new(DEVICE_TOKEN).unwrap();
    for binding in [false, true] {
        for (expected, (_, code)) in codes.iter().enumerate() {
            let error = if binding {
                relay.bind_endpoint_key(&secret, DEVICE_ID, &identity()).await.unwrap_err()
            } else {
                relay.poll(&secret, &identity()).await.unwrap_err()
            };
            assert_eq!(error.code(), format!("gitvane_{code}"));
            assert!(matches!(
                (expected, error),
                (0, Error::GitVaneInvalidEndpointKey)
                    | (1, Error::GitVaneInvalidEndpointProof)
                    | (2, Error::GitVaneEndpointKeyInUse)
            ));
        }
    }
    assert_eq!(server.join().unwrap().len(), 6);
}

struct ProofTransport {
    messages: std::sync::Mutex<std::collections::VecDeque<(Vec<u8>, &'static str)>>,
}

impl providers::transport::HttpTransport for ProofTransport {
    fn send(&self, request: reqwest::Request) -> providers::transport::ResponseFuture<'_> {
        Box::pin(async move {
            let (message, proof) =
                self.messages.lock().unwrap().pop_front().expect("expected request");
            let body: serde_json::Value =
                serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(body["endpoint_proof"], proof);
            verify_message(
                std::str::from_utf8(request.body().unwrap().as_bytes().unwrap()).unwrap(),
                &message,
            );
            let binding = request.method() == reqwest::Method::PUT;
            Ok(providers::transport::HttpResponse {
                status: if binding {
                    reqwest::StatusCode::NO_CONTENT
                } else {
                    reqwest::StatusCode::OK
                },
                headers: reqwest::header::HeaderMap::new(),
                body: if binding {
                    Vec::new()
                } else {
                    serde_json::to_vec(&serde_json::json!({
                        "device_id": DEVICE_ID,
                        "device_token": DEVICE_TOKEN,
                        "origin": "https://evil.example",
                        "relay_origin": "https://evil.example",
                        "verification_uri": "https://evil.example/link"
                    }))
                    .unwrap()
                },
            })
        })
    }
}

const EXPECTED_KEY: [u8; 32] = [
    0xea, 0x4a, 0x6c, 0x63, 0xe2, 0x9c, 0x52, 0x0a, 0xbe, 0xf5, 0x50, 0x7b, 0x13, 0x2e, 0xc5, 0xf9,
    0x95, 0x47, 0x76, 0xae, 0xbe, 0xbe, 0x7b, 0x92, 0x42, 0x1e, 0xea, 0x69, 0x14, 0x46, 0xd2, 0x2c,
];

#[tokio::test]
async fn enrollment_proof_matches_known_bytes_with_canonical_default_origin() {
    let mut message = b"gitvane.relay.endpoint.enroll.v1".to_vec();
    message.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 21]);
    message.extend_from_slice(b"https://relay.example");
    message.extend_from_slice(b"fixture-device-code");
    message.extend_from_slice(&EXPECTED_KEY);
    let transport = Arc::new(ProofTransport {
        messages: std::sync::Mutex::new(
            [(
                message,
                concat!(
                    "e2be6df0b94e571067f766520ba453474ef3b46fe7d6eaf859b3eaa5d666f49fe",
                    "8ea31c9c6c7cabb493fe20a2503e0db201fb1ec86b4a8d30005da8372341703"
                ),
            )]
            .into(),
        ),
    });
    let relay = RelayClient::new(
        transport.clone(),
        RelayOrigin::parse("https://RELAY.example:443/").unwrap(),
    );

    assert!(matches!(
        relay.poll(&OAuthSecret::new("fixture-device-code").unwrap(), &identity()).await.unwrap(),
        RelayPoll::Approved { .. }
    ));
}

#[tokio::test]
async fn binding_proof_matches_known_bytes_with_nondefault_port_despite_response_origin() {
    let mut enrollment = b"gitvane.relay.endpoint.enroll.v1".to_vec();
    enrollment.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 26]);
    enrollment.extend_from_slice(b"https://relay.example:8443");
    enrollment.extend_from_slice(b"fixture-device-code");
    enrollment.extend_from_slice(&EXPECTED_KEY);
    let mut binding = b"gitvane.relay.endpoint.bind.v1".to_vec();
    binding.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 26]);
    binding.extend_from_slice(b"https://relay.example:8443");
    binding.extend_from_slice(&[
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ]);
    binding.extend_from_slice(&EXPECTED_KEY);
    let transport = Arc::new(ProofTransport {
        messages: std::sync::Mutex::new(
            [
                (
                    enrollment,
                    concat!(
                        "9479569bbb0b95bba57373c59776051648ce5cbf96dfef5a78c15c881466b600c",
                        "c4ffccb1ed97b3e429e8bab67db35a0ae89fbfef52320518a7e212169743e03"
                    ),
                ),
                (
                    binding,
                    concat!(
                        "2ce02f2dea33c448c8066932a21e4bdd26febd2d6209d8fbe4e8a3b6fb2ecc6fc",
                        "0e21c79662f8a796908b95b108fa1b3bb61ce75587d900ad14af0e6cfef6a05"
                    ),
                ),
            ]
            .into(),
        ),
    });
    let relay = RelayClient::new(
        transport.clone(),
        RelayOrigin::parse("https://RELAY.example:8443/").unwrap(),
    );

    let RelayPoll::Approved { device_id, token } =
        relay.poll(&OAuthSecret::new("fixture-device-code").unwrap(), &identity()).await.unwrap()
    else {
        panic!("expected approval")
    };
    relay.bind_endpoint_key(&token, &device_id, &identity()).await.unwrap();
}

#[tokio::test]
async fn device_ids_must_be_canonical_on_poll_bind_and_revoke() {
    for id in [
        "{00112233-4455-6677-8899-aabbccddeeff}",
        "urn:uuid:00112233-4455-6677-8899-aabbccddeeff",
        "00112233445566778899aabbccddeeff",
        "00112233-4455-6677-8899-AABBCCDDEEFF",
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let approved =
            serde_json::json!({"device_id": id, "device_token": DEVICE_TOKEN}).to_string();
        let server = serve(listener, vec![scripted("200 OK", &approved)]);
        let relay = client(&origin);
        assert!(matches!(
            relay.poll(&OAuthSecret::new("fixture-device-code").unwrap(), &identity()).await,
            Err(Error::Validation { .. })
        ));
        let token = OAuthSecret::new(DEVICE_TOKEN).unwrap();
        assert!(matches!(
            relay.bind_endpoint_key(&token, id, &identity()).await,
            Err(Error::Validation { .. })
        ));
        assert!(matches!(relay.revoke(&token, id).await, Err(Error::Validation { .. })));
        assert_eq!(server.join().unwrap().len(), 1);
    }
}
