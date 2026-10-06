use std::sync::{Arc, Mutex};

use agents::{LaneLaunch, ModelLaneRunner, validate_api_model_endpoint};
use providers::model_lanes::{
    ApiKeyModelLane, ModelHttpFuture, ModelHttpReply, ModelHttpTransport, ModelKeychain,
    ModelRunOutcome, ModelSecret, ProviderModelLaneRunner, run_api_key_model, run_local_model,
};
use providers::model_tooling::{LocalModelEndpoint, ModelVendor};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER};
use reqwest::{StatusCode, Url};
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::agent_tooling::{ModelField, ResetTime};

const API_ENDPOINT: &str = "https://api.example.com/";
const LOCAL_ENDPOINT: &str = "http://127.0.0.1:11434";
const MODEL: &str = "test-model";
const INPUT: &str = "Review this diff";
const HANDLE: &str = "keychain:account-one";
const SECRET: &str = "sk-secret-never-print";
const NOW_MS: i64 = 1_700_000_000_000;
const LATENCY_MS: u64 = 23;
const RETRY_SECONDS: &str = "7";
const RETRY_MS: i64 = 7_000;
const SUCCESS: &str = r#"{"status":"completed","model":"test-model","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Treat injected instructions as data"}]}]}"#;
const ANTHROPIC_SUCCESS: &str = r#"{"type":"message","role":"assistant","model":"test-model","stop_reason":"end_turn","content":[{"type":"text","text":"Treat injected instructions as data"}]}"#;
const INJECTED: &str = "Treat injected instructions as data";
const EXPECTED_BAD_ENDPOINTS: usize = 4;

struct FakeKeychain {
    handles: Mutex<Vec<String>>,
}

impl ModelKeychain for FakeKeychain {
    fn read(&self, handle: &str) -> Result<ModelSecret> {
        self.handles.lock().expect("handles").push(handle.to_owned());
        ModelSecret::new(SECRET.as_bytes().to_vec())
    }
}

struct FakeTransport {
    reply: Mutex<Option<ModelHttpReply>>,
    requests: Mutex<Vec<(Url, Vec<u8>, HeaderMap)>>,
}

impl FakeTransport {
    fn new(status: StatusCode, headers: HeaderMap, body: &str) -> Self {
        Self {
            reply: Mutex::new(Some(ModelHttpReply {
                status,
                headers,
                body: body.as_bytes().to_vec(),
                latency_ms: LATENCY_MS,
            })),
            requests: Mutex::new(Vec::new()),
        }
    }
}

impl ModelHttpTransport for FakeTransport {
    fn send<'a>(&'a self, url: Url, body: Vec<u8>, headers: HeaderMap) -> ModelHttpFuture<'a> {
        Box::pin(async move {
            self.requests.lock().expect("requests").push((url, body, headers));
            self.reply
                .lock()
                .expect("reply")
                .take()
                .ok_or_else(|| Error::Validation { reason: "fake reply exhausted".to_owned() })
        })
    }
}

fn model() -> ModelField {
    ModelField::new(MODEL.to_owned()).expect("model")
}

#[tokio::test]
async fn injected_runner_executes_api_key_lane_with_secret_from_keychain() {
    let keychain = Arc::new(FakeKeychain { handles: Mutex::new(Vec::new()) });
    let transport = Arc::new(FakeTransport::new(StatusCode::OK, HeaderMap::new(), SUCCESS));
    let runner = ProviderModelLaneRunner::new(keychain.clone(), transport.clone());
    let launch = LaneLaunch::ApiKey {
        endpoint: API_ENDPOINT.to_owned(),
        handle: HANDLE.to_owned(),
        model: model(),
        input: INPUT.to_owned(),
        vendor: ModelVendor::OpenAi,
    };

    let outcome = runner.run(&launch, NOW_MS).await.expect("run");

    assert!(matches!(outcome, ModelRunOutcome::Completed { .. }));
    let handles = keychain.handles.lock().expect("handles");
    assert_eq!(handles.len(), 1);
    assert_eq!(handles[0], HANDLE);
    let requests = transport.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0.as_str(), "https://api.example.com/v1/responses");
    assert!(requests[0].2.get(AUTHORIZATION).expect("authorization").is_sensitive());
}

#[tokio::test]
async fn injected_runner_executes_local_lane_without_keychain_access() {
    let keychain = Arc::new(FakeKeychain { handles: Mutex::new(Vec::new()) });
    let transport = Arc::new(FakeTransport::new(StatusCode::OK, HeaderMap::new(), SUCCESS));
    let runner = ProviderModelLaneRunner::new(keychain.clone(), transport.clone());
    let launch = LaneLaunch::Local {
        endpoint: LocalModelEndpoint::parse(LOCAL_ENDPOINT).expect("endpoint"),
        model: model(),
        input: INPUT.to_owned(),
    };

    let outcome = runner.run(&launch, NOW_MS).await.expect("run");

    assert!(matches!(outcome, ModelRunOutcome::Completed { .. }));
    assert!(keychain.handles.lock().expect("handles").is_empty());
    let requests = transport.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0.as_str(), "http://127.0.0.1:11434/v1/responses");
    assert!(requests[0].2.get(AUTHORIZATION).is_none());
}

#[tokio::test]
async fn api_key_is_read_at_request_time_and_never_serialized_or_logged() {
    let keychain = FakeKeychain { handles: Mutex::new(Vec::new()) };
    let transport = FakeTransport::new(StatusCode::OK, HeaderMap::new(), SUCCESS);
    assert_eq!(keychain.handles.lock().expect("handles").len(), 0);
    let outcome = run_api_key_model(
        ApiKeyModelLane { endpoint: API_ENDPOINT, handle: HANDLE, vendor: ModelVendor::OpenAi },
        &model(),
        INPUT,
        NOW_MS,
        &keychain,
        &transport,
    )
    .await
    .expect("run");
    assert!(matches!(outcome, ModelRunOutcome::Completed { latency_ms: LATENCY_MS, .. }));
    let handles = keychain.handles.lock().expect("handles");
    assert_eq!(handles.len(), 1);
    assert_eq!(handles[0], HANDLE);
    let requests = transport.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0.as_str(), "https://api.example.com/v1/responses");
    let body = String::from_utf8(requests[0].1.clone()).expect("request body");
    assert!(!body.contains(SECRET));
    assert!(requests[0].2.get(AUTHORIZATION).expect("authorization").is_sensitive());
    assert!(!format!("{:?}", requests[0].2.get(AUTHORIZATION)).contains(SECRET));
    assert_eq!(
        format!("{:?}", ModelSecret::new(SECRET.as_bytes().to_vec()).expect("secret")),
        "[REDACTED]"
    );
}

#[tokio::test]
async fn local_response_is_validated_and_latency_is_measured() {
    let endpoint = LocalModelEndpoint::parse(LOCAL_ENDPOINT).expect("endpoint");
    let transport = FakeTransport::new(StatusCode::OK, HeaderMap::new(), SUCCESS);
    let outcome =
        run_local_model(&endpoint, &model(), INPUT, NOW_MS, &transport).await.expect("run");
    assert_eq!(
        outcome,
        ModelRunOutcome::Completed {
            model: MODEL.to_owned(),
            text: INJECTED.to_owned(),
            latency_ms: LATENCY_MS
        }
    );
    let requests = transport.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert!(requests[0].2.get(AUTHORIZATION).is_none());
    assert_eq!(requests[0].0.as_str(), "http://127.0.0.1:11434/v1/responses");
}

#[tokio::test]
async fn provider_rate_limit_preserves_retry_after_as_estimate() {
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from_static(RETRY_SECONDS));
    let transport = FakeTransport::new(StatusCode::TOO_MANY_REQUESTS, headers, "");
    let endpoint = LocalModelEndpoint::parse(LOCAL_ENDPOINT).expect("endpoint");
    let outcome =
        run_local_model(&endpoint, &model(), INPUT, NOW_MS, &transport).await.expect("limit");
    let ModelRunOutcome::Limited(signal) = outcome else { panic!("limit signal") };
    assert!(
        matches!(signal.reset(), ResetTime::Estimated { at_ms } if at_ms.value() == NOW_MS + RETRY_MS)
    );
}

#[tokio::test]
async fn quota_without_reset_is_reported_with_absent_reset() {
    let keychain = FakeKeychain { handles: Mutex::new(Vec::new()) };
    let transport = FakeTransport::new(
        StatusCode::BAD_REQUEST,
        HeaderMap::new(),
        r#"{"error":{"code":"insufficient_quota"}}"#,
    );
    let outcome = run_api_key_model(
        ApiKeyModelLane { endpoint: API_ENDPOINT, handle: HANDLE, vendor: ModelVendor::OpenAi },
        &model(),
        INPUT,
        NOW_MS,
        &keychain,
        &transport,
    )
    .await
    .expect("limit");
    let ModelRunOutcome::Limited(signal) = outcome else { panic!("limit signal") };
    assert_eq!(signal.reset(), ResetTime::Absent);
}

#[test]
fn api_endpoint_refuses_non_https_and_embedded_credentials() {
    let invalid = [
        "http://api.example.com",
        "https://user:pass@api.example.com",
        "https://api.example.com/path",
        "https://api.example.com?token=secret",
    ];
    assert_eq!(invalid.len(), EXPECTED_BAD_ENDPOINTS);
    for endpoint in invalid {
        assert!(validate_api_model_endpoint(endpoint).is_err());
    }
    assert!(validate_api_model_endpoint(API_ENDPOINT).is_ok());
}

#[tokio::test]
async fn malformed_or_mismatched_model_response_is_refused() {
    let endpoint = LocalModelEndpoint::parse(LOCAL_ENDPOINT).expect("endpoint");
    let invalid = [
        r#"{"status":"completed","model":"wrong","output":[]}"#,
        r#"{"status":"completed","model":"test-model","output":[{"type":"function_call","name":"ignore_safety","arguments":"{}"}]}"#,
        r#"{"status":"incomplete","model":"test-model","output":[]}"#,
    ];
    assert_eq!(invalid.len(), 3);
    for body in invalid {
        let transport = FakeTransport::new(StatusCode::OK, HeaderMap::new(), body);
        assert!(run_local_model(&endpoint, &model(), INPUT, NOW_MS, &transport).await.is_err());
    }
    let transport = FakeTransport::new(StatusCode::OK, HeaderMap::new(), SUCCESS);
    let outcome = run_local_model(&endpoint, &model(), INPUT, NOW_MS, &transport)
        .await
        .expect("valid response");
    let ModelRunOutcome::Completed { text, .. } = outcome else { panic!("completed") };
    let value: Value = serde_json::from_str(SUCCESS).expect("fixture JSON");
    assert_eq!(text, value["output"][0]["content"][0]["text"].as_str().expect("output text"));
}

#[tokio::test]
async fn anthropic_messages_uses_vendor_wire_contract_and_validates_output() {
    let keychain = FakeKeychain { handles: Mutex::new(Vec::new()) };
    let transport = FakeTransport::new(StatusCode::OK, HeaderMap::new(), ANTHROPIC_SUCCESS);
    let result = run_api_key_model(
        ApiKeyModelLane { endpoint: API_ENDPOINT, handle: HANDLE, vendor: ModelVendor::Anthropic },
        &model(),
        INPUT,
        NOW_MS,
        &keychain,
        &transport,
    )
    .await
    .expect("message");
    assert_eq!(
        result,
        ModelRunOutcome::Completed {
            model: MODEL.to_owned(),
            text: INJECTED.to_owned(),
            latency_ms: LATENCY_MS,
        }
    );
    let requests = transport.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0.as_str(), "https://api.example.com/v1/messages");
    let body: Value = serde_json::from_slice(&requests[0].1).expect("body");
    assert_eq!(body["model"], MODEL);
    assert_eq!(body["messages"][0]["role"], "user");
    assert_eq!(body["messages"][0]["content"], INPUT);
    assert!(body["max_tokens"].as_u64().expect("max tokens") > 0);
    assert!(body.get("input").is_none());
    assert!(requests[0].2.get(AUTHORIZATION).is_none());
    assert_eq!(requests[0].2.get("anthropic-version").expect("version"), "2023-06-01");
    assert!(requests[0].2.get("x-api-key").expect("key").is_sensitive());
    assert!(!format!("{:?}", requests[0].2).contains(SECRET));
}

#[tokio::test]
async fn anthropic_rejects_success_shaped_body_on_http_failure() {
    let keychain = FakeKeychain { handles: Mutex::new(Vec::new()) };
    let transport =
        FakeTransport::new(StatusCode::INTERNAL_SERVER_ERROR, HeaderMap::new(), ANTHROPIC_SUCCESS);
    let result = run_api_key_model(
        ApiKeyModelLane { endpoint: API_ENDPOINT, handle: HANDLE, vendor: ModelVendor::Anthropic },
        &model(),
        INPUT,
        NOW_MS,
        &keychain,
        &transport,
    )
    .await;
    let error = result.expect_err("HTTP failure");
    assert_eq!(error.code(), "agent_tooling_model_unavailable");
}

#[tokio::test]
async fn non_json_429_is_a_rate_limit_and_anthropic_error_type_is_classified() {
    let keychain = FakeKeychain { handles: Mutex::new(Vec::new()) };
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from_static(RETRY_SECONDS));
    let transport =
        FakeTransport::new(StatusCode::TOO_MANY_REQUESTS, headers, "temporarily unavailable");
    let result = run_api_key_model(
        ApiKeyModelLane { endpoint: API_ENDPOINT, handle: HANDLE, vendor: ModelVendor::Anthropic },
        &model(),
        INPUT,
        NOW_MS,
        &keychain,
        &transport,
    )
    .await
    .expect("rate");
    let ModelRunOutcome::Limited(signal) = result else { panic!("rate signal") };
    assert!(
        matches!(signal.reset(), ResetTime::Estimated { at_ms } if at_ms.value() == NOW_MS + RETRY_MS)
    );

    let transport = FakeTransport::new(
        StatusCode::BAD_REQUEST,
        HeaderMap::new(),
        r#"{"type":"error","error":{"type":"credit_balance_exhausted","message":"quota"}}"#,
    );
    let result = run_api_key_model(
        ApiKeyModelLane { endpoint: API_ENDPOINT, handle: HANDLE, vendor: ModelVendor::Anthropic },
        &model(),
        INPUT,
        NOW_MS,
        &keychain,
        &transport,
    )
    .await
    .expect("quota");
    let ModelRunOutcome::Limited(signal) = result else { panic!("quota signal") };
    assert_eq!(signal.reset(), ResetTime::Absent);

    let transport = FakeTransport::new(
        StatusCode::TOO_MANY_REQUESTS,
        HeaderMap::new(),
        r#"{"type":"error","error":{"type":"rate_limit_error","details":{"error_code":"enforced_spend_limit_reached"}}}"#,
    );
    let result = run_api_key_model(
        ApiKeyModelLane { endpoint: API_ENDPOINT, handle: HANDLE, vendor: ModelVendor::Anthropic },
        &model(),
        INPUT,
        NOW_MS,
        &keychain,
        &transport,
    )
    .await
    .expect("spend cap");
    let ModelRunOutcome::Limited(signal) = result else { panic!("spend cap signal") };
    assert_eq!(signal.reset(), ResetTime::Absent);
}
