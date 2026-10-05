use std::sync::Mutex;

use providers::model_tooling::{
    LimitEvent, LocalModelEndpoint, ModelProbeTransport, ModelVendor, ProbeFuture, ProbeReply,
    classify_limit, limit_may_retry, probe_local_model,
};
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use shared_types::{LimitKind, ResetTime};

const NOW_MS: i64 = 1_700_000_000_000;
const EXPECTED_ENDPOINT_CASES: usize = 18;
const EXPECTED_REFUSAL_CASES: usize = 14;
const EXPECTED_LIMIT_CASES: usize = 5;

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
    assert!(cases.len() > 0);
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
    ];
    assert_eq!(cases.len(), EXPECTED_REFUSAL_CASES);
    assert!(cases.len() > 0);
    for (status, body) in cases {
        let fake = FakeTransport::new(status, body);
        let error =
            probe_local_model(&endpoint, "local-model", &fake).await.expect_err("unavailable");
        assert_eq!(error.code(), "agent_tooling_model_unavailable");
    }
}

#[tokio::test]
async fn oversized_probe_reply_is_refused() {
    let endpoint = LocalModelEndpoint::parse("http://127.0.0.1:11434").expect("endpoint");
    let body = " ".repeat(65_537);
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
            vec![("x-ratelimit-reset-requests", "1700000100")],
            LimitKind::Rate,
            ResetTime::Stated { at_ms: 1_700_000_100_000 },
            true,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            None,
            vec![("retry-after", "5")],
            LimitKind::Rate,
            ResetTime::Estimated { at_ms: NOW_MS + 5_000 },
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
    ];
    assert_eq!(cases.len(), EXPECTED_LIMIT_CASES);
    assert!(cases.len() > 0);
    for (status, code, pairs, kind, reset, retryable) in cases {
        let signal = classify_limit(ModelVendor::OpenAi, &headers(&pairs), event(status, code))
            .expect("classify")
            .expect("signal");
        assert_eq!(signal.kind, kind);
        assert_eq!(signal.reset, reset);
        assert_eq!(limit_may_retry(&signal), retryable);
    }
    let anthropic = classify_limit(
        ModelVendor::Anthropic,
        &headers(&[("anthropic-ratelimit-requests-reset", "2023-11-14T22:15:00Z")]),
        event(StatusCode::TOO_MANY_REQUESTS, None),
    )
    .expect("classify anthropic")
    .expect("anthropic signal");
    assert_eq!(anthropic.reset, ResetTime::Stated { at_ms: 1_700_000_100_000 });
    let openai = classify_limit(
        ModelVendor::OpenAi,
        &headers(&[("x-ratelimit-reset-requests", "1m5s")]),
        event(StatusCode::TOO_MANY_REQUESTS, None),
    )
    .expect("classify openai")
    .expect("openai signal");
    assert_eq!(openai.reset, ResetTime::Estimated { at_ms: NOW_MS + 65_000 });
}

#[test]
fn malformed_limit_header_is_rejected_and_non_limit_is_absent() {
    let invalid = headers(&[("retry-after", "999999")]);
    let error =
        classify_limit(ModelVendor::Other, &invalid, event(StatusCode::TOO_MANY_REQUESTS, None))
            .expect_err("invalid reset");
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
