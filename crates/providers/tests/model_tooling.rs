use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

use providers::model_tooling::{
    LimitEvent, LocalModelEndpoint, ModelProbeTransport, ModelVendor, ProbeFuture, ProbeReply,
    ReqwestModelProbeTransport, classify_limit, limit_may_retry, probe_local_model,
};
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use shared_errors::{AgentToolingRejection, Error};
use shared_types::{LimitKind, PositiveTimestamp, ResetTime};

const NOW_MS: i64 = 1_700_000_000_000;
const ANTHROPIC_RESET_MS: i64 = 1_700_000_100_000;
const EXPECTED_ENDPOINT_CASES: usize = 18;
const EXPECTED_REFUSAL_CASES: usize = 18;
const EXPECTED_LIMIT_CASES: usize = 10;
const EXPECTED_MALFORMED_OUTPUT_CASES: usize = 5;
const LOOPBACK_BIND: &str = "127.0.0.1:0";
const PROBE_MODEL: &str = "local-model";
const PROBE_TOOL_NAME: &str = "gitvane_capability_probe";
const OTHER_TOOL_NAME: &str = "other_tool";
const COMPLETED_STATUS: &str = "completed";
const PARTIAL_STATUSES: [&str; 2] = ["in_progress", "incomplete"];
const VALID_RESPONSE: &str = r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"}]}"#;
const MAX_PROBE_RESPONSE_BYTES: usize = 65_536;
const HTTP_READ_BUFFER_BYTES: usize = 4_096;
const HTTP_SEPARATOR: &[u8] = b"\r\n\r\n";
const LOOPBACK_TEST_TIMEOUT: Duration = Duration::from_secs(2);
const STREAM_HOLD_TIMEOUT: Duration = Duration::from_secs(5);

fn estimated_reset(at_ms: i64) -> ResetTime {
    ResetTime::Estimated { at_ms: PositiveTimestamp::new(at_ms).expect("positive estimated reset") }
}

fn stated_reset(at_ms: i64) -> ResetTime {
    ResetTime::Stated { at_ms: PositiveTimestamp::new(at_ms).expect("positive stated reset") }
}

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

fn event(status: StatusCode, code: Option<&str>) -> LimitEvent<'_> {
    LimitEvent { status, code, observed_at_ms: NOW_MS }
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
async fn capability_probe_requires_a_responses_function_call() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    let transport = FakeTransport::new(
        StatusCode::OK,
        r#"{"status":"completed","output":[{"type":"function_call","call_id":"probe-call","name":"gitvane_capability_probe","arguments":"{}"}]}"#,
    );
    let capability =
        probe_local_model(&endpoint, "local-model", &transport).await.expect("capability");
    assert!(capability.responses);
    assert!(capability.tool_calls);
    let calls = transport.calls.lock().expect("calls lock");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0], "http://127.0.0.1:11434/v1/responses|local-model");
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
async fn completed_message_and_probe_call_are_accepted() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    let body = json!({
        "status": COMPLETED_STATUS,
        "output": [
            {"type": "message", "id": "message-1", "role": "assistant", "status": COMPLETED_STATUS, "content": [{"type": "output_text", "text": "Ready", "annotations": []}]},
            {"type": "function_call", "call_id": "probe-call", "name": PROBE_TOOL_NAME, "status": COMPLETED_STATUS, "arguments": "{}"}
        ]
    });
    let transport = FakeTransport::new(StatusCode::OK, &body.to_string());
    let capability =
        probe_local_model(&endpoint, PROBE_MODEL, &transport).await.expect("capability");
    assert!(capability.responses && capability.tool_calls);
}

#[tokio::test]
async fn partial_output_item_status_is_model_unavailable() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    assert!(!PARTIAL_STATUSES.is_empty());
    for status in PARTIAL_STATUSES {
        let items = [
            json!({"type": "function_call", "call_id": "probe-call", "name": PROBE_TOOL_NAME, "status": status, "arguments": "{}"}),
            json!({"type": "function_call", "call_id": "other-call", "name": OTHER_TOOL_NAME, "status": status, "arguments": "{}"}),
            json!({"type": "reasoning", "id": "reasoning-1", "status": status, "summary": []}),
            json!({"type": "message", "id": "message-1", "role": "assistant", "status": status, "content": []}),
        ];
        assert!(!items.is_empty());
        for item in items {
            let body = json!({
                "status": COMPLETED_STATUS,
                "output": [
                    {"type": "function_call", "call_id": "probe-call", "name": PROBE_TOOL_NAME, "arguments": "{}"},
                    item
                ]
            });
            let transport = FakeTransport::new(StatusCode::OK, &body.to_string());
            let error = probe_local_model(&endpoint, PROBE_MODEL, &transport)
                .await
                .expect_err("partial output item refused");
            assert!(matches!(
                error,
                Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }
            ));
        }
    }
}

#[tokio::test]
async fn malformed_known_output_item_is_model_unavailable() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    let cases = [
        json!({"type": "reasoning", "id": "reasoning-1", "summary": [{"type": "summary_text"}]}),
        json!({"type": "reasoning", "id": "reasoning-1", "summary": "not an array"}),
        json!({"type": "message", "id": "message-1", "role": "assistant", "content": [{"type": "output_text"}]}),
        json!({"type": "message", "id": "message-1", "role": "user", "content": []}),
        json!({"type": "message", "id": "message-1", "role": "assistant", "status": "unknown", "content": []}),
    ];
    assert_eq!(cases.len(), EXPECTED_MALFORMED_OUTPUT_CASES);
    assert!(!cases.is_empty());
    for malformed in cases {
        let body = json!({
            "status": "completed",
            "output": [
                {"type": "function_call", "call_id": "probe-call", "name": PROBE_TOOL_NAME, "arguments": "{}"},
                malformed
            ]
        });
        let transport = FakeTransport::new(StatusCode::OK, &body.to_string());
        let error = probe_local_model(&endpoint, PROBE_MODEL, &transport)
            .await
            .expect_err("malformed output refused");
        assert!(matches!(
            error,
            Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }
        ));
    }
}

#[tokio::test]
async fn completed_output_without_probe_call_is_model_unavailable() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    let body = json!({
        "status": "completed",
        "output": [{"type": "reasoning", "id": "reasoning-1", "summary": []}]
    });
    let transport = FakeTransport::new(StatusCode::OK, &body.to_string());
    let error = probe_local_model(&endpoint, PROBE_MODEL, &transport)
        .await
        .expect_err("probe call required");
    assert!(matches!(
        error,
        Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }
    ));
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
async fn loopback_probe_sends_explicit_json_body() {
    let (listener, endpoint) = loopback_listener();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("probe connection");
        let (headers, body) = read_http_request(&mut stream);
        assert!(headers.starts_with("POST /v1/responses HTTP/1.1\r\n"));
        assert!(
            headers.lines().any(|line| line.eq_ignore_ascii_case("content-type: application/json"))
        );
        assert_eq!(
            body,
            json!({
                "model": PROBE_MODEL,
                "input": "Call the capability probe tool.",
                "tools": [{"type": "function", "name": PROBE_TOOL_NAME, "description": "Capability probe", "parameters": {"type": "object", "properties": {}}}],
                "tool_choice": {"type": "function", "name": PROBE_TOOL_NAME}
            })
        );
        send_response(&mut stream, "200 OK", "Content-Type: application/json\r\n", VALID_RESPONSE);
    });
    let transport = ReqwestModelProbeTransport::new().expect("transport");
    let capability = tokio::time::timeout(
        LOOPBACK_TEST_TIMEOUT,
        probe_local_model(&endpoint, PROBE_MODEL, &transport),
    )
    .await
    .expect("probe timeout")
    .expect("capability");
    assert!(capability.responses && capability.tool_calls);
    server.join().expect("server thread");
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

#[tokio::test]
async fn oversized_probe_reply_is_refused() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    let body = " ".repeat(MAX_PROBE_RESPONSE_BYTES + 1);
    let fake = FakeTransport::new(StatusCode::OK, &body);
    let error =
        probe_local_model(&endpoint, "local-model", &fake).await.expect_err("oversized reply");
    assert_eq!(error.code(), "agent_tooling_model_unavailable");
}

#[test]
fn limit_reset_provenance_and_spend_cap_are_distinct() {
    let cases = [
        (
            StatusCode::TOO_MANY_REQUESTS,
            None,
            vec![("x-ratelimit-reset-requests", "1s")],
            LimitKind::Rate,
            estimated_reset(NOW_MS + 1_000),
            true,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            None,
            vec![("retry-after", "5")],
            LimitKind::Rate,
            estimated_reset(NOW_MS + 5_000),
            true,
        ),
        (StatusCode::TOO_MANY_REQUESTS, None, vec![], LimitKind::Rate, ResetTime::Absent, false),
        (
            StatusCode::PAYMENT_REQUIRED,
            Some("insufficient_quota"),
            vec![("retry-after", "5")],
            LimitKind::SpendCap,
            ResetTime::Absent,
            false,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            Some("quota_exceeded"),
            vec![],
            LimitKind::Quota,
            ResetTime::Absent,
            false,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            Some("insufficient_quota"),
            vec![("retry-after", "5")],
            LimitKind::Quota,
            estimated_reset(NOW_MS + 5_000),
            false,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            Some("credit_balance_exhausted"),
            vec![],
            LimitKind::Quota,
            ResetTime::Absent,
            false,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            Some("organization_spend_limit_exceeded"),
            vec![],
            LimitKind::SpendCap,
            ResetTime::Absent,
            false,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            Some("project_spend_limit_exceeded"),
            vec![],
            LimitKind::SpendCap,
            ResetTime::Absent,
            false,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            Some("organization_usage_limit_exceeded"),
            vec![],
            LimitKind::Quota,
            ResetTime::Absent,
            false,
        ),
    ];
    assert_eq!(cases.len(), EXPECTED_LIMIT_CASES);
    for (status, code, pairs, kind, reset, retryable) in cases {
        let signal = classify_limit(ModelVendor::OpenAi, &headers(&pairs), event(status, code))
            .expect("classify")
            .expect("signal");
        assert_eq!(signal.kind(), kind);
        assert_eq!(signal.reset(), reset);
        assert_eq!(limit_may_retry(&signal), retryable);
    }
    let anthropic = classify_limit(
        ModelVendor::Anthropic,
        &headers(&[("anthropic-ratelimit-requests-reset", "2023-11-14T22:15:00Z")]),
        event(StatusCode::TOO_MANY_REQUESTS, None),
    )
    .expect("classify anthropic")
    .expect("anthropic signal");
    assert_eq!(anthropic.reset(), stated_reset(ANTHROPIC_RESET_MS));
    let anthropic_spend_cap = classify_limit(
        ModelVendor::Anthropic,
        &headers(&[("retry-after", "5")]),
        event(StatusCode::TOO_MANY_REQUESTS, Some("enforced_spend_limit_reached")),
    )
    .expect("classify anthropic spend cap")
    .expect("anthropic spend cap signal");
    assert_eq!(anthropic_spend_cap.kind(), LimitKind::SpendCap);
    assert_eq!(anthropic_spend_cap.reset(), ResetTime::Absent);
    assert!(!limit_may_retry(&anthropic_spend_cap));
    let openai = classify_limit(
        ModelVendor::OpenAi,
        &headers(&[("x-ratelimit-reset-requests", "1m5s")]),
        event(StatusCode::TOO_MANY_REQUESTS, None),
    )
    .expect("classify openai")
    .expect("openai signal");
    assert_eq!(openai.reset(), estimated_reset(NOW_MS + 65_000));
    let duration_cases = [("6m0s", 360_000), ("20ms", 20)];
    let mut classified = 0;
    for (value, delta_ms) in duration_cases {
        classified += 1;
        let openai = classify_limit(
            ModelVendor::OpenAi,
            &headers(&[("x-ratelimit-reset-requests", value)]),
            event(StatusCode::TOO_MANY_REQUESTS, None),
        )
        .expect("classify OpenAI duration")
        .expect("OpenAI duration signal");
        assert_eq!(openai.reset(), estimated_reset(NOW_MS + delta_ms));
    }
    assert_eq!(classified, duration_cases.len());
}

#[test]
fn malformed_limit_header_is_rejected_and_non_limit_is_absent() {
    let invalid = headers(&[("retry-after", "999999")]);
    let error =
        classify_limit(ModelVendor::Other, &invalid, event(StatusCode::TOO_MANY_REQUESTS, None))
            .expect_err("invalid reset");
    assert_eq!(error.code(), "agent_tooling_protocol_rejected");
    let bare_openai = headers(&[("x-ratelimit-reset-requests", "1")]);
    let error = classify_limit(
        ModelVendor::OpenAi,
        &bare_openai,
        event(StatusCode::TOO_MANY_REQUESTS, None),
    )
    .expect_err("bare OpenAI reset is undocumented");
    assert_eq!(error.code(), "agent_tooling_protocol_rejected");
    let epoch_openai = headers(&[("x-ratelimit-reset-requests", "1700000100")]);
    let error = classify_limit(
        ModelVendor::OpenAi,
        &epoch_openai,
        event(StatusCode::TOO_MANY_REQUESTS, None),
    )
    .expect_err("OpenAI reset is not an epoch timestamp");
    assert_eq!(error.code(), "agent_tooling_protocol_rejected");
    let mut repeated = HeaderMap::new();
    repeated.append("retry-after", HeaderValue::from_static("1"));
    repeated.append("retry-after", HeaderValue::from_static("2"));
    assert!(
        classify_limit(ModelVendor::Other, &repeated, event(StatusCode::TOO_MANY_REQUESTS, None))
            .is_err()
    );
    assert!(
        classify_limit(ModelVendor::Other, &HeaderMap::new(), event(StatusCode::OK, None))
            .expect("non-limit")
            .is_none()
    );
}

#[test]
fn quota_retry_after_is_preserved_as_estimated_reset() {
    let cases = [ModelVendor::OpenAi, ModelVendor::Anthropic];
    assert_eq!(cases.len(), 2);
    for vendor in cases {
        let signal = classify_limit(
            vendor,
            &headers(&[("retry-after", "5")]),
            event(StatusCode::BAD_REQUEST, Some("insufficient_quota")),
        )
        .expect("classification")
        .expect("quota");
        assert_eq!(signal.kind(), LimitKind::Quota);
        assert_eq!(signal.reset(), estimated_reset(NOW_MS + 5_000));
    }
}
