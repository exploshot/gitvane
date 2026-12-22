use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

use providers::model_tooling::{
    LocalModelEndpoint, ModelProbeTransport, ProbeFuture, ProbeReply, ReqwestModelProbeTransport,
    probe_local_model,
};
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use shared_errors::{AgentToolingRejection, Error};

const EXPECTED_ENDPOINT_CASES: usize = 18;
const EXPECTED_REFUSAL_CASES: usize = 18;
const LOOPBACK_BIND: &str = "127.0.0.1:0";
const PROBE_MODEL: &str = "local-model";
const PROBE_TOOL_NAME: &str = "gitvane_capability_probe";
const OTHER_TOOL_NAME: &str = "other_tool";
const COMPLETED_STATUS: &str = "completed";
const MAX_PROBE_RESPONSE_BYTES: usize = 65_536;
const HTTP_READ_BUFFER_BYTES: usize = 4_096;
const HTTP_SEPARATOR: &[u8] = b"\r\n\r\n";
const LOOPBACK_TEST_TIMEOUT: Duration = Duration::from_secs(2);
const STREAM_HOLD_TIMEOUT: Duration = Duration::from_secs(5);

struct FakeTransport {
    reply: Mutex<Option<ProbeReply>>,
    calls: Mutex<Vec<String>>,
}

impl FakeTransport {
    fn new(status: StatusCode, body: &str) -> Self {
        Self {
            reply: Mutex::new(Some(ProbeReply { status, body: body.as_bytes().to_vec() })),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl ModelProbeTransport for FakeTransport {
    fn probe<'a>(&'a self, url: reqwest::Url, model: &'a str) -> ProbeFuture<'a> {
        Box::pin(async move {
            self.calls.lock().expect("calls lock").push(format!("{url}|{model}"));
            self.reply.lock().expect("reply lock").take().ok_or_else(|| {
                shared_errors::Error::Validation { reason: "fake transport exhausted".to_owned() }
            })
        })
    }
}

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.insert(
            HeaderName::from_bytes(name.as_bytes()).expect("header name"),
            HeaderValue::from_str(value).expect("header value"),
        );
    }
    headers
}

fn loopback_listener() -> (TcpListener, LocalModelEndpoint) {
    let listener = TcpListener::bind(LOOPBACK_BIND).expect("loopback listener");
    let endpoint = LocalModelEndpoint::parse(&format!(
        "http://{}",
        listener.local_addr().expect("listener address")
    ))
    .expect("endpoint");
    (listener, endpoint)
}

fn read_http_request(stream: &mut TcpStream) -> (String, Value) {
    stream.set_read_timeout(Some(LOOPBACK_TEST_TIMEOUT)).expect("read timeout");
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; HTTP_READ_BUFFER_BYTES];
    let header_end = loop {
        if let Some(offset) =
            bytes.windows(HTTP_SEPARATOR.len()).position(|part| part == HTTP_SEPARATOR)
        {
            break offset;
        }
        let count = stream.read(&mut buffer).expect("request bytes");
        assert!(count > 0, "request ended before headers");
        bytes.extend_from_slice(&buffer[..count]);
    };
    let header = String::from_utf8(bytes[..header_end].to_vec()).expect("request headers");
    let content_length = header
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().expect("content length"))
        })
        .expect("content length header");
    let body_start = header_end + HTTP_SEPARATOR.len();
    while bytes.len() - body_start < content_length {
        let count = stream.read(&mut buffer).expect("request body");
        assert!(count > 0, "request body ended early");
        bytes.extend_from_slice(&buffer[..count]);
    }
    let body = serde_json::from_slice(&bytes[body_start..body_start + content_length])
        .expect("request JSON");
    (header, body)
}

fn send_response(stream: &mut TcpStream, status: &str, extra_headers: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).expect("response write");
}

#[test]
fn local_model_endpoint_accepts_only_loopback_ip_literals_with_ports() {
    let cases = [
        ("http://127.0.0.1:11434", true),
        ("http://[::1]:1234", true),
        ("http://localhost:11434", false),
        ("http://example.com:11434", false),
        ("http://127.0.0.1", false),
        ("http://127.0.0.1:0", false),
        ("http://0.0.0.0:11434", false),
        ("http://[::ffff:127.0.0.1]:11434", false),
        ("http://[::1%25lo0]:11434", false),
        ("http://[fe80::1%25lo0]:11434", false),
        ("http://%31%32%37.0.0.1:11434", false),
        ("http://127.0.0.%31:11434", false),
        ("http://user@127.0.0.1:11434", false),
        ("http://127.0.0.1:11434/v1", false),
        ("http://127.0.0.1:11434/../v1", false),
        ("http://127.0.0.1:11434?x=1", false),
        ("http://127.0.0.1:11434#x", false),
        ("https://127.0.0.1:11434", false),
    ];
    assert_eq!(cases.len(), EXPECTED_ENDPOINT_CASES);
    for (raw, accepted) in cases {
        assert_eq!(LocalModelEndpoint::parse(raw).is_ok(), accepted, "{raw}");
    }
}

#[tokio::test]
async fn completed_reasoning_and_probe_call_are_accepted() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    let body = json!({
        "status": COMPLETED_STATUS,
        "output": [
            {"type": "reasoning", "id": "reasoning-1", "status": COMPLETED_STATUS, "summary": [{"type": "summary_text", "text": "Checked capability"}]},
            {"type": "function_call", "call_id": "other-call", "name": OTHER_TOOL_NAME, "status": COMPLETED_STATUS, "arguments": "{}"},
            {"type": "function_call", "call_id": "probe-call", "name": PROBE_TOOL_NAME, "status": COMPLETED_STATUS, "arguments": "{}"}
        ]
    });
    let transport = FakeTransport::new(StatusCode::OK, &body.to_string());
    let capability =
        probe_local_model(&endpoint, PROBE_MODEL, &transport).await.expect("capability");
    assert!(capability.responses && capability.tool_calls);
}

#[tokio::test]
async fn absent_or_invalid_responses_tool_turn_is_model_unavailable() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    let cases = [
        (StatusCode::NOT_FOUND, "{}"),
        (StatusCode::OK, "{}"),
        (StatusCode::OK, r#"{"output":[]}"#),
        (StatusCode::OK, r#"{"output":[{"type":"message"}]}"#),
        (StatusCode::OK, "not json"),
        (
            StatusCode::OK,
            r#"{"output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"failed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"incomplete","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","name":"gitvane_capability_probe","arguments":"{}"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"","name":"gitvane_capability_probe","arguments":"{}"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","arguments":"{}"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"not json"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"null"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"},{"type":"function_call","name":"gitvane_capability_probe","arguments":"{}"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"not json"},{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"}]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"},null]}"#,
        ),
        (
            StatusCode::OK,
            r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"},{"type":"unknown"}]}"#,
        ),
    ];
    assert_eq!(cases.len(), EXPECTED_REFUSAL_CASES);
    for (status, body) in cases {
        let fake = FakeTransport::new(status, body);
        let error =
            probe_local_model(&endpoint, "local-model", &fake).await.expect_err("unavailable");
        assert!(matches!(
            error,
            Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }
        ));
    }
}

#[tokio::test]
async fn loopback_probe_refuses_redirect_without_following_it() {
    let (listener, endpoint) = loopback_listener();
    let (redirect_listener, _) = loopback_listener();
    redirect_listener.set_nonblocking(true).expect("redirect listener mode");
    let redirect_address = redirect_listener.local_addr().expect("redirect address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("probe connection");
        read_http_request(&mut stream);
        send_response(
            &mut stream,
            "302 Found",
            &format!("Location: http://{redirect_address}/leak\r\n"),
            "",
        );
    });
    let transport = ReqwestModelProbeTransport::new().expect("transport");
    let error = tokio::time::timeout(
        LOOPBACK_TEST_TIMEOUT,
        probe_local_model(&endpoint, PROBE_MODEL, &transport),
    )
    .await
    .expect("probe timeout")
    .expect_err("redirect refused");
    assert_eq!(error.code(), "agent_tooling_model_unavailable");
    server.join().expect("server thread");
    let redirect_error = redirect_listener.accept().expect_err("redirect must not connect");
    assert_eq!(redirect_error.kind(), std::io::ErrorKind::WouldBlock);
}

#[tokio::test]
async fn loopback_probe_stops_reading_oversized_chunked_stream() {
    let (listener, endpoint) = loopback_listener();
    let (release_tx, release_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("probe connection");
        read_http_request(&mut stream);
        let oversized = vec![b' '; MAX_PROBE_RESPONSE_BYTES + 1];
        let header = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n{:x}\r\n",
            oversized.len()
        );
        stream.write_all(header.as_bytes()).expect("response headers");
        stream.write_all(&oversized).expect("oversized chunk");
        stream.write_all(b"\r\n").expect("chunk suffix");
        release_rx.recv_timeout(STREAM_HOLD_TIMEOUT).expect("stream release");
    });
    let transport = ReqwestModelProbeTransport::new().expect("transport");
    let error = tokio::time::timeout(
        LOOPBACK_TEST_TIMEOUT,
        probe_local_model(&endpoint, PROBE_MODEL, &transport),
    )
    .await
    .expect("bounded probe timeout")
    .expect_err("oversized stream refused");
    assert_eq!(error.code(), "agent_tooling_model_unavailable");
    release_tx.send(()).expect("release stream");
    server.join().expect("server thread");
}
