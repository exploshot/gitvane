use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agents::{
    LaneLaunch, LocalModelEndpoint, ModelLaneRunner, ModelRunFuture, ModelVendor,
    validate_api_model_endpoint,
};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Client, StatusCode, Url, redirect::Policy};
use serde_json::{Value, json};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::account_registry::ACCOUNT_KEYCHAIN_SCHEME;
use shared_types::agent_tooling::ModelField;

use crate::model_tooling::{LimitEvent, classify_limit};

pub use agents::ModelRunOutcome;

const MODEL_KEYCHAIN_SERVICE: &str = "com.gitvane.model.credentials.v1";
const RESPONSE_PATH: &str = "v1/responses";
const MESSAGES_PATH: &str = "v1/messages";
const ANTHROPIC_KEY_HEADER: &str = "x-api-key";
const ANTHROPIC_VERSION_HEADER: &str = "anthropic-version";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const ANTHROPIC_MAX_TOKENS: u32 = 4_096;
const ANTHROPIC_TEXT_TYPE: &str = "text";
const ANTHROPIC_END_TURN: &str = "end_turn";
const USER_ROLE: &str = "user";
const CONTENT_TYPE_JSON: &str = "application/json";
const BEARER_PREFIX: &[u8] = b"Bearer ";
const MAX_MODEL_RESPONSE_BYTES: usize = 1_048_576;
const MAX_MODEL_OUTPUT_BYTES: usize = 262_144;
const MAX_MODEL_SECRET_BYTES: usize = 4_096;
const MODEL_TIMEOUT: Duration = Duration::from_secs(120);
const COMPLETED_STATUS: &str = "completed";
const MESSAGE_TYPE: &str = "message";
const OUTPUT_TEXT_TYPE: &str = "output_text";
const ASSISTANT_ROLE: &str = "assistant";

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

pub struct ModelSecret(Vec<u8>);

impl ModelSecret {
    pub fn new(bytes: Vec<u8>) -> Result<Self> {
        let secret = Self(bytes);
        if secret.0.is_empty()
            || secret.0.len() > MAX_MODEL_SECRET_BYTES
            || !secret.0.iter().all(u8::is_ascii_graphic)
        {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        Ok(secret)
    }

    pub(crate) fn header(&self, prefix: &[u8]) -> Result<HeaderValue> {
        let mut value = Vec::with_capacity(prefix.len() + self.0.len());
        value.extend_from_slice(prefix);
        value.extend_from_slice(&self.0);
        let parsed = HeaderValue::from_bytes(&value);
        value.fill(0);
        let mut header = parsed.map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
        header.set_sensitive(true);
        Ok(header)
    }
}

impl std::fmt::Debug for ModelSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl Drop for ModelSecret {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}

pub trait ModelKeychain: Send + Sync {
    fn read(&self, handle: &str) -> Result<ModelSecret>;
}

pub struct OsModelKeychain;

impl ModelKeychain for OsModelKeychain {
    fn read(&self, handle: &str) -> Result<ModelSecret> {
        let prefix = format!("{ACCOUNT_KEYCHAIN_SCHEME}:");
        let account = handle
            .strip_prefix(&prefix)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
        let entry = keyring::Entry::new(MODEL_KEYCHAIN_SERVICE, account)
            .map_err(|_| rejected(AgentToolingRejection::ModelUnavailable))?;
        let bytes =
            entry.get_secret().map_err(|_| rejected(AgentToolingRejection::ModelUnavailable))?;
        ModelSecret::new(bytes)
    }
}

pub struct ModelHttpReply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub latency_ms: u64,
}

pub type ModelHttpFuture<'a> = Pin<Box<dyn Future<Output = Result<ModelHttpReply>> + Send + 'a>>;

pub trait ModelHttpTransport: Send + Sync {
    fn send<'a>(&'a self, url: Url, body: Vec<u8>, headers: HeaderMap) -> ModelHttpFuture<'a>;
}

pub struct ReqwestModelHttpTransport {
    client: Client,
}

impl ReqwestModelHttpTransport {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(MODEL_TIMEOUT)
            .build()
            .map_err(|_| rejected(AgentToolingRejection::ModelUnavailable))?;
        Ok(Self { client })
    }
}

fn transport_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        rejected(AgentToolingRejection::TimedOut)
    } else {
        rejected(AgentToolingRejection::ModelUnavailable)
    }
}

impl ModelHttpTransport for ReqwestModelHttpTransport {
    fn send<'a>(&'a self, url: Url, body: Vec<u8>, headers: HeaderMap) -> ModelHttpFuture<'a> {
        Box::pin(async move {
            let started = Instant::now();
            let request = self.client.post(url).headers(headers).body(body);
            let mut response = request.send().await.map_err(transport_error)?;
            if response
                .content_length()
                .is_some_and(|length| length > MAX_MODEL_RESPONSE_BYTES as u64)
            {
                return Err(rejected(AgentToolingRejection::ProtocolRejected));
            }
            let status = response.status();
            let headers = response.headers().clone();
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
                if chunk.len() > MAX_MODEL_RESPONSE_BYTES.saturating_sub(body.len()) {
                    return Err(rejected(AgentToolingRejection::ProtocolRejected));
                }
                body.extend_from_slice(&chunk);
            }
            let latency_ms = u64::try_from(started.elapsed().as_millis())
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
            Ok(ModelHttpReply { status, headers, body, latency_ms })
        })
    }
}

fn checked_api_endpoint(raw: &str) -> Result<Url> {
    validate_api_model_endpoint(raw)?;
    Url::parse(raw).map_err(|_| rejected(AgentToolingRejection::ModelRejected))
}

fn parse_response(reply: ModelHttpReply, requested_model: &str) -> Result<ModelRunOutcome> {
    if reply.body.len() > MAX_MODEL_RESPONSE_BYTES || !reply.status.is_success() {
        return Err(rejected(AgentToolingRejection::ModelUnavailable));
    }
    let value: Value = serde_json::from_slice(&reply.body)
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    if value.get("status").and_then(Value::as_str) != Some(COMPLETED_STATUS)
        || value.get("model").and_then(Value::as_str) != Some(requested_model)
    {
        return Err(rejected(AgentToolingRejection::ProtocolRejected));
    }
    let output = value
        .get("output")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
    let mut text = String::new();
    for item in output {
        if item.get("type").and_then(Value::as_str) != Some(MESSAGE_TYPE)
            || item.get("role").and_then(Value::as_str) != Some(ASSISTANT_ROLE)
        {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        let content = item
            .get("content")
            .and_then(Value::as_array)
            .filter(|parts| !parts.is_empty())
            .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
        for part in content {
            if part.get("type").and_then(Value::as_str) != Some(OUTPUT_TEXT_TYPE) {
                return Err(rejected(AgentToolingRejection::ProtocolRejected));
            }
            let part_text = part
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
            if part_text.len() > MAX_MODEL_OUTPUT_BYTES.saturating_sub(text.len()) {
                return Err(rejected(AgentToolingRejection::ProtocolRejected));
            }
            text.push_str(part_text);
        }
    }
    if text.is_empty() {
        return Err(rejected(AgentToolingRejection::ProtocolRejected));
    }
    Ok(ModelRunOutcome::Completed {
        model: requested_model.to_owned(),
        text,
        latency_ms: reply.latency_ms,
    })
}

fn parse_anthropic_response(
    reply: ModelHttpReply,
    requested_model: &str,
) -> Result<ModelRunOutcome> {
    if !reply.status.is_success() {
        return Err(rejected(AgentToolingRejection::ModelUnavailable));
    }
    let value: Value = serde_json::from_slice(&reply.body)
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    if value.get("type").and_then(Value::as_str) != Some(MESSAGE_TYPE)
        || value.get("role").and_then(Value::as_str) != Some(ASSISTANT_ROLE)
        || value.get("model").and_then(Value::as_str) != Some(requested_model)
        || value.get("stop_reason").and_then(Value::as_str) != Some(ANTHROPIC_END_TURN)
    {
        return Err(rejected(AgentToolingRejection::ProtocolRejected));
    }
    let parts = value
        .get("content")
        .and_then(Value::as_array)
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
    let mut text = String::new();
    for part in parts {
        if part.get("type").and_then(Value::as_str) != Some(ANTHROPIC_TEXT_TYPE) {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        let content = part
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
        if content.len() > MAX_MODEL_OUTPUT_BYTES.saturating_sub(text.len()) {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        text.push_str(content);
    }
    if text.is_empty() {
        return Err(rejected(AgentToolingRejection::ProtocolRejected));
    }
    Ok(ModelRunOutcome::Completed {
        model: requested_model.to_owned(),
        text,
        latency_ms: reply.latency_ms,
    })
}

fn error_code(value: &Value, vendor: ModelVendor) -> Option<&str> {
    let error = value.get("error")?;
    match vendor {
        ModelVendor::Anthropic => error
            .get("details")
            .and_then(|details| details.get("error_code"))
            .and_then(Value::as_str)
            .or_else(|| error.get("type").and_then(Value::as_str)),
        ModelVendor::OpenAi | ModelVendor::Other => error.get("code").and_then(Value::as_str),
    }
}

async fn send_model(
    origin: Url,
    model: &ModelField,
    input: &str,
    secret: Option<&ModelSecret>,
    vendor: ModelVendor,
    observed_at_ms: i64,
    transport: &dyn ModelHttpTransport,
) -> Result<ModelRunOutcome> {
    let anthropic = vendor == ModelVendor::Anthropic;
    let path = if anthropic { MESSAGES_PATH } else { RESPONSE_PATH };
    let url = origin.join(path).map_err(|_| rejected(AgentToolingRejection::ModelRejected))?;
    let payload = if anthropic {
        json!({"model": model.as_str(), "max_tokens": ANTHROPIC_MAX_TOKENS,
            "messages": [{"role": USER_ROLE, "content": input}]})
    } else {
        json!({"model": model.as_str(), "input": input})
    };
    let body = serde_json::to_vec(&payload)
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(CONTENT_TYPE_JSON));
    if let Some(secret) = secret {
        if anthropic {
            headers.insert(ANTHROPIC_KEY_HEADER, secret.header(b"")?);
            headers.insert(ANTHROPIC_VERSION_HEADER, HeaderValue::from_static(ANTHROPIC_VERSION));
        } else {
            headers.insert(AUTHORIZATION, secret.header(BEARER_PREFIX)?);
        }
    }
    let reply = transport.send(url, body, headers).await?;
    if reply.body.len() > MAX_MODEL_RESPONSE_BYTES {
        return Err(rejected(AgentToolingRejection::ProtocolRejected));
    }
    if !reply.status.is_success() {
        if reply.status == StatusCode::TOO_MANY_REQUESTS {
            let rate = classify_limit(
                vendor,
                &reply.headers,
                LimitEvent { status: reply.status, code: None, observed_at_ms },
            )?
            .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
            let code = serde_json::from_slice::<Value>(&reply.body)
                .ok()
                .and_then(|value| error_code(&value, vendor).map(str::to_owned));
            let classified = match code {
                Some(code) => classify_limit(
                    vendor,
                    &reply.headers,
                    LimitEvent { status: reply.status, code: Some(&code), observed_at_ms },
                )?
                .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?,
                None => rate,
            };
            return Ok(ModelRunOutcome::Limited(classified));
        }
        let code = if reply.body.is_empty() {
            None
        } else {
            let value: Value = serde_json::from_slice(&reply.body)
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
            error_code(&value, vendor).map(str::to_owned)
        };
        if let Some(signal) = classify_limit(
            vendor,
            &reply.headers,
            LimitEvent { status: reply.status, code: code.as_deref(), observed_at_ms },
        )? {
            return Ok(ModelRunOutcome::Limited(signal));
        }
    }
    if anthropic {
        parse_anthropic_response(reply, model.as_str())
    } else {
        parse_response(reply, model.as_str())
    }
}

#[derive(Clone, Copy)]
pub struct ApiKeyModelLane<'a> {
    pub endpoint: &'a str,
    pub handle: &'a str,
    pub vendor: ModelVendor,
}

pub async fn run_api_key_model(
    lane: ApiKeyModelLane<'_>,
    model: &ModelField,
    input: &str,
    observed_at_ms: i64,
    keychain: &dyn ModelKeychain,
    transport: &dyn ModelHttpTransport,
) -> Result<ModelRunOutcome> {
    let origin = checked_api_endpoint(lane.endpoint)?;
    let secret = keychain.read(lane.handle)?;
    send_model(origin, model, input, Some(&secret), lane.vendor, observed_at_ms, transport).await
}

pub async fn run_local_model(
    endpoint: &LocalModelEndpoint,
    model: &ModelField,
    input: &str,
    observed_at_ms: i64,
    transport: &dyn ModelHttpTransport,
) -> Result<ModelRunOutcome> {
    let origin = Url::parse(endpoint.as_str())
        .map_err(|_| rejected(AgentToolingRejection::ModelRejected))?;
    send_model(origin, model, input, None, ModelVendor::Other, observed_at_ms, transport).await
}

pub struct ProviderModelLaneRunner {
    keychain: Arc<dyn ModelKeychain>,
    transport: Arc<dyn ModelHttpTransport>,
}

impl ProviderModelLaneRunner {
    pub fn new(keychain: Arc<dyn ModelKeychain>, transport: Arc<dyn ModelHttpTransport>) -> Self {
        Self { keychain, transport }
    }
}

impl ModelLaneRunner for ProviderModelLaneRunner {
    fn run<'a>(&'a self, launch: &'a LaneLaunch, observed_at_ms: i64) -> ModelRunFuture<'a> {
        Box::pin(async move {
            match launch {
                LaneLaunch::Subscription(_) => {
                    Err(rejected(AgentToolingRejection::ProtocolRejected))
                }
                LaneLaunch::ApiKey { endpoint, handle, model, input, vendor } => {
                    run_api_key_model(
                        ApiKeyModelLane { endpoint, handle, vendor: *vendor },
                        model,
                        input,
                        observed_at_ms,
                        self.keychain.as_ref(),
                        self.transport.as_ref(),
                    )
                    .await
                }
                LaneLaunch::Local { endpoint, model, input } => {
                    run_local_model(endpoint, model, input, observed_at_ms, self.transport.as_ref())
                        .await
                }
            }
        })
    }
}
