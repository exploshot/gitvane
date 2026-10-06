use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, HeaderMap, RETRY_AFTER};
use reqwest::{Client, StatusCode, Url, redirect::Policy};
use serde_json::{Value, json};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::{LimitKind, LimitSignal, PositiveTimestamp, ResetTime};

use crate::contract::time::Timestamp;

const MAX_MODEL_BYTES: usize = 256;
const MAX_PROBE_RESPONSE_BYTES: usize = 65_536;
const MAX_LIMIT_EVENT_BYTES: usize = 256;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_PATH: &str = "v1/responses";
const RESPONSE_ROUTE: &str = "/v1/responses";
const PROBE_TOOL: &str = "gitvane_capability_probe";
const PROBE_INPUT: &str = "Call the capability probe tool.";
const COMPLETED_STATUS: &str = "completed";
const JSON_CONTENT_TYPE: &str = "application/json";
const FUNCTION_CALL_TYPE: &str = "function_call";
const REASONING_TYPE: &str = "reasoning";
const MESSAGE_TYPE: &str = "message";
const SUMMARY_TEXT_TYPE: &str = "summary_text";
const REASONING_TEXT_TYPE: &str = "reasoning_text";
const OUTPUT_TEXT_TYPE: &str = "output_text";
const REFUSAL_TYPE: &str = "refusal";
const SPEND_CAP_CODES: [&str; 5] = [
    "billing_hard_limit_reached",
    "spend_cap_reached",
    "enforced_spend_limit_reached",
    "organization_spend_limit_exceeded",
    "project_spend_limit_exceeded",
];
const QUOTA_CODES: [&str; 5] = [
    "insufficient_quota",
    "credit_balance_exhausted",
    "quota_exceeded",
    "resource_exhausted",
    "organization_usage_limit_exceeded",
];
const OPENAI_RESET: &str = "x-ratelimit-reset-requests";
const ANTHROPIC_RESET: &str = "anthropic-ratelimit-requests-reset";
const RETRY_AFTER_SECONDS_MAX: i64 = 86_400;
const MILLIS_PER_SECOND: i64 = 1_000;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;

fn refused(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn valid_model(model: &str) -> bool {
    !model.is_empty() && model.len() <= MAX_MODEL_BYTES && !model.chars().any(char::is_control)
}

fn nonempty_string(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| !text.is_empty())
}

fn valid_optional_completed_status(value: Option<&Value>) -> bool {
    value.is_none_or(|status| status.as_str() == Some(COMPLETED_STATUS))
}

fn valid_text_parts(value: Option<&Value>, part_type: &str, text_key: &str) -> bool {
    value.and_then(Value::as_array).is_some_and(|parts| {
        parts.iter().all(|part| {
            part.as_object().is_some_and(|object| {
                object.get("type").and_then(Value::as_str) == Some(part_type)
                    && object.get(text_key).and_then(Value::as_str).is_some()
            })
        })
    })
}

fn valid_output_item(item: &Value) -> Option<bool> {
    let object = item.as_object()?;
    match object.get("type")?.as_str()? {
        FUNCTION_CALL_TYPE => {
            let valid = nonempty_string(object.get("name"))
                && nonempty_string(object.get("call_id"))
                && object.get("id").is_none_or(|id| nonempty_string(Some(id)))
                && valid_optional_completed_status(object.get("status"))
                && object.get("arguments").and_then(Value::as_str).is_some_and(|arguments| {
                    serde_json::from_str::<Value>(arguments).is_ok_and(|value| value.is_object())
                });
            valid.then_some(object.get("name").and_then(Value::as_str) == Some(PROBE_TOOL))
        }
        REASONING_TYPE => {
            let valid = nonempty_string(object.get("id"))
                && valid_optional_completed_status(object.get("status"))
                && valid_text_parts(object.get("summary"), SUMMARY_TEXT_TYPE, "text")
                && object.get("content").is_none_or(|content| {
                    valid_text_parts(Some(content), REASONING_TEXT_TYPE, "text")
                })
                && object.get("encrypted_content").is_none_or(Value::is_string);
            valid.then_some(false)
        }
        MESSAGE_TYPE => {
            let valid = nonempty_string(object.get("id"))
                && object.get("role").and_then(Value::as_str) == Some("assistant")
                && valid_optional_completed_status(object.get("status"))
                && object.get("content").and_then(Value::as_array).is_some_and(|parts| {
                    parts.iter().all(|part| {
                        part.as_object().is_some_and(|part| {
                            match part.get("type").and_then(Value::as_str) {
                                Some(OUTPUT_TEXT_TYPE) => {
                                    part.get("text").and_then(Value::as_str).is_some()
                                        && part.get("annotations").is_none_or(Value::is_array)
                                }
                                Some(REFUSAL_TYPE) => {
                                    part.get("refusal").and_then(Value::as_str).is_some()
                                }
                                _ => false,
                            }
                        })
                    })
                });
            valid.then_some(false)
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalModelEndpoint {
    origin: Url,
}

impl LocalModelEndpoint {
    pub fn parse(raw: &str) -> Result<Self> {
        let rest = raw
            .strip_prefix("http://")
            .ok_or_else(|| refused(AgentToolingRejection::ModelRejected))?;
        let authority = match rest.strip_suffix('/') {
            Some(authority) => authority,
            None => rest,
        };
        let socket = authority
            .parse::<SocketAddr>()
            .map_err(|_| refused(AgentToolingRejection::ModelRejected))?;
        if !socket.ip().is_loopback() || socket.port() == 0 || authority != socket.to_string() {
            return Err(refused(AgentToolingRejection::ModelRejected));
        }
        let origin = Url::parse(raw).map_err(|_| refused(AgentToolingRejection::ModelRejected))?;
        Ok(Self { origin })
    }

    pub fn as_str(&self) -> &str {
        self.origin.as_str()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCapability {
    pub responses: bool,
    pub tool_calls: bool,
}

pub struct ProbeReply {
    pub status: StatusCode,
    pub body: Vec<u8>,
}

pub type ProbeFuture<'a> = Pin<Box<dyn Future<Output = Result<ProbeReply>> + Send + 'a>>;

pub trait ModelProbeTransport: Send + Sync {
    fn probe<'a>(&'a self, url: Url, model: &'a str) -> ProbeFuture<'a>;
}

pub struct ReqwestModelProbeTransport {
    client: Client,
}

impl ReqwestModelProbeTransport {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(PROBE_TIMEOUT)
            .build()
            .map_err(|_| refused(AgentToolingRejection::ModelUnavailable))?;
        Ok(Self { client })
    }
}

impl ModelProbeTransport for ReqwestModelProbeTransport {
    fn probe<'a>(&'a self, url: Url, model: &'a str) -> ProbeFuture<'a> {
        Box::pin(async move {
            let host =
                url.host_str().ok_or_else(|| refused(AgentToolingRejection::ModelRejected))?;
            let ip = host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .map_err(|_| refused(AgentToolingRejection::ModelRejected))?;
            if url.scheme() != "http"
                || !ip.is_loopback()
                || !valid_model(model)
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || url.path() != RESPONSE_ROUTE
            {
                return Err(refused(AgentToolingRejection::ModelRejected));
            }
            let payload = json!({
                "model": model,
                "input": PROBE_INPUT,
                "tools": [{"type": "function", "name": PROBE_TOOL, "description": "Capability probe", "parameters": {"type": "object", "properties": {}}}],
                "tool_choice": {"type": "function", "name": PROBE_TOOL}
            });
            let body = serde_json::to_vec(&payload)
                .map_err(|_| refused(AgentToolingRejection::ModelUnavailable))?;
            let mut response = self
                .client
                .post(url)
                .header(CONTENT_TYPE, JSON_CONTENT_TYPE)
                .body(body)
                .send()
                .await
                .map_err(|_| refused(AgentToolingRejection::ModelUnavailable))?;
            if response.content_length().is_some_and(|size| size > MAX_PROBE_RESPONSE_BYTES as u64)
            {
                return Err(refused(AgentToolingRejection::ModelUnavailable));
            }
            let status = response.status();
            let mut body = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| refused(AgentToolingRejection::ModelUnavailable))?
            {
                if chunk.len() > MAX_PROBE_RESPONSE_BYTES.saturating_sub(body.len()) {
                    return Err(refused(AgentToolingRejection::ModelUnavailable));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(ProbeReply { status, body })
        })
    }
}

pub async fn probe_local_model(
    endpoint: &LocalModelEndpoint,
    model: &str,
    transport: &dyn ModelProbeTransport,
) -> Result<ModelCapability> {
    if !valid_model(model) {
        return Err(refused(AgentToolingRejection::ModelRejected));
    }
    let url = endpoint
        .origin
        .join(RESPONSE_PATH)
        .map_err(|_| refused(AgentToolingRejection::ModelRejected))?;
    let reply = transport.probe(url, model).await?;
    if !reply.status.is_success() || reply.body.len() > MAX_PROBE_RESPONSE_BYTES {
        return Err(refused(AgentToolingRejection::ModelUnavailable));
    }
    let value: Value = serde_json::from_slice(&reply.body)
        .map_err(|_| refused(AgentToolingRejection::ModelUnavailable))?;
    if value.get("status").and_then(Value::as_str) != Some(COMPLETED_STATUS) {
        return Err(refused(AgentToolingRejection::ModelUnavailable));
    }
    let output = value
        .as_object()
        .and_then(|object| object.get("output"))
        .and_then(Value::as_array)
        .ok_or_else(|| refused(AgentToolingRejection::ModelUnavailable))?;
    let mut has_probe_call = false;
    for item in output {
        match valid_output_item(item) {
            Some(is_probe_call) => has_probe_call |= is_probe_call,
            None => return Err(refused(AgentToolingRejection::ModelUnavailable)),
        }
    }
    if !has_probe_call {
        return Err(refused(AgentToolingRejection::ModelUnavailable));
    }
    Ok(ModelCapability { responses: true, tool_calls: true })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelVendor {
    OpenAi,
    Anthropic,
    Other,
}

#[derive(Debug, Clone, Copy)]
pub struct LimitEvent<'a> {
    pub status: StatusCode,
    pub code: Option<&'a str>,
    pub observed_at_ms: i64,
}

fn openai_duration_reset(raw: &str, observed_at_ms: i64) -> Result<ResetTime> {
    let mut rest = raw;
    let mut total_ms = 0_i64;
    if rest.is_empty() {
        return Err(refused(AgentToolingRejection::ProtocolRejected));
    }
    while !rest.is_empty() {
        let digit_count = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digit_count == 0 {
            return Err(refused(AgentToolingRejection::ProtocolRejected));
        }
        let amount = rest[..digit_count]
            .parse::<i64>()
            .map_err(|_| refused(AgentToolingRejection::ProtocolRejected))?;
        rest = &rest[digit_count..];
        let multiplier = if let Some(suffix) = rest.strip_prefix("ms") {
            rest = suffix;
            1
        } else if let Some(suffix) = rest.strip_prefix('h') {
            rest = suffix;
            SECONDS_PER_HOUR * MILLIS_PER_SECOND
        } else if let Some(suffix) = rest.strip_prefix('m') {
            rest = suffix;
            SECONDS_PER_MINUTE * MILLIS_PER_SECOND
        } else if let Some(suffix) = rest.strip_prefix('s') {
            rest = suffix;
            MILLIS_PER_SECOND
        } else {
            return Err(refused(AgentToolingRejection::ProtocolRejected));
        };
        total_ms = amount
            .checked_mul(multiplier)
            .and_then(|component| total_ms.checked_add(component))
            .ok_or_else(|| refused(AgentToolingRejection::ProtocolRejected))?;
        if total_ms > RETRY_AFTER_SECONDS_MAX * MILLIS_PER_SECOND {
            return Err(refused(AgentToolingRejection::ProtocolRejected));
        }
    }
    let at_ms = observed_at_ms
        .checked_add(total_ms)
        .ok_or_else(|| refused(AgentToolingRejection::ProtocolRejected))?;
    Ok(ResetTime::Estimated { at_ms: PositiveTimestamp::new(at_ms)? })
}

fn stated_reset(seconds: i64) -> Result<ResetTime> {
    if seconds <= 0 {
        return Err(refused(AgentToolingRejection::ProtocolRejected));
    }
    let at_ms = seconds
        .checked_mul(MILLIS_PER_SECOND)
        .ok_or_else(|| refused(AgentToolingRejection::ProtocolRejected))?;
    Ok(ResetTime::Stated { at_ms: PositiveTimestamp::new(at_ms)? })
}

pub fn classify_limit(
    vendor: ModelVendor,
    headers: &HeaderMap,
    event: LimitEvent<'_>,
) -> Result<Option<LimitSignal>> {
    if event.observed_at_ms <= 0
        || event.code.is_some_and(|code| {
            code.len() > MAX_LIMIT_EVENT_BYTES || code.chars().any(char::is_control)
        })
    {
        return Err(refused(AgentToolingRejection::ProtocolRejected));
    }
    let code = event.code;
    let kind = if code.is_some_and(|value| SPEND_CAP_CODES.contains(&value))
        || event.status == StatusCode::PAYMENT_REQUIRED
    {
        LimitKind::SpendCap
    } else if code.is_some_and(|value| QUOTA_CODES.contains(&value)) {
        LimitKind::Quota
    } else if event.status == StatusCode::TOO_MANY_REQUESTS {
        LimitKind::Rate
    } else {
        return Ok(None);
    };
    let reset_header = match vendor {
        ModelVendor::OpenAi => OPENAI_RESET,
        ModelVendor::Anthropic => ANTHROPIC_RESET,
        ModelVendor::Other => "x-ratelimit-reset",
    };
    for name in [reset_header, RETRY_AFTER.as_str()] {
        if headers.get_all(name).iter().count() > 1 {
            return Err(refused(AgentToolingRejection::ProtocolRejected));
        }
    }
    let reset = if kind == LimitKind::SpendCap {
        ResetTime::Absent
    } else if kind == LimitKind::Rate
        && let Some(raw) = headers.get(reset_header)
    {
        let value = raw.to_str().map_err(|_| refused(AgentToolingRejection::ProtocolRejected))?;
        if value.len() > MAX_LIMIT_EVENT_BYTES {
            return Err(refused(AgentToolingRejection::ProtocolRejected));
        }
        match vendor {
            ModelVendor::OpenAi => openai_duration_reset(value, event.observed_at_ms)?,
            ModelVendor::Anthropic => {
                let seconds = Timestamp::parse(value, "model reset")
                    .map_err(|_| refused(AgentToolingRejection::ProtocolRejected))?
                    .epoch_seconds();
                stated_reset(seconds)?
            }
            ModelVendor::Other => {
                let seconds = value
                    .parse::<i64>()
                    .map_err(|_| refused(AgentToolingRejection::ProtocolRejected))?;
                stated_reset(seconds)?
            }
        }
    } else if let Some(raw) = headers.get(RETRY_AFTER) {
        if raw.as_bytes().len() > MAX_LIMIT_EVENT_BYTES {
            return Err(refused(AgentToolingRejection::ProtocolRejected));
        }
        let seconds = raw
            .to_str()
            .ok()
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|value| (0..=RETRY_AFTER_SECONDS_MAX).contains(value))
            .ok_or_else(|| refused(AgentToolingRejection::ProtocolRejected))?;
        let at_ms = seconds
            .checked_mul(MILLIS_PER_SECOND)
            .and_then(|delta| event.observed_at_ms.checked_add(delta))
            .ok_or_else(|| refused(AgentToolingRejection::ProtocolRejected))?;
        ResetTime::Estimated { at_ms: PositiveTimestamp::new(at_ms)? }
    } else {
        ResetTime::Absent
    };
    let source = match vendor {
        ModelVendor::OpenAi => "openai",
        ModelVendor::Anthropic => "anthropic",
        ModelVendor::Other => "other",
    };
    Ok(Some(LimitSignal::new(kind, reset, source.to_owned())?))
}

pub fn limit_may_retry(signal: &LimitSignal) -> bool {
    matches!(signal.kind(), LimitKind::Rate) && !matches!(signal.reset(), ResetTime::Absent)
}
