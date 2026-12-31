use std::error::Error as _;
use std::io::ErrorKind;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::{StatusCode, Url, redirect::Policy};
use serde::Deserialize;
use serde_json::json;
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::ai_help::{
    AI_HELP_MAX_ANSWER_BYTES, AI_HELP_REQUEST_TIMEOUT_SECONDS, AI_HELP_TEST_QUESTION,
};
use tokio::sync::watch;

use crate::model_keys::ModelSecret;

const HTTPS_SCHEME: &str = "https";
const HTTP_SCHEME: &str = "http";
const LOOPBACK_HOST: &str = "localhost";
const MODELS_RESOURCE: &str = "models";
const CHAT_COMPLETIONS_RESOURCE: &str = "chat/completions";
const EMBEDDINGS_RESOURCE: &str = "embeddings";
const MAX_EMBEDDINGS_RESPONSE_BYTES: usize = 16 * 1_024 * 1_024;
pub const MAX_EMBEDDING_DIMENSIONS: usize = 8192;
const MAX_ANSWER_RESPONSE_BYTES: usize = 64 * 1_024;
const MAX_MODEL_LIST_BYTES: usize = 8 * 1_024 * 1_024;
const MAX_LISTED_MODELS: usize = 2_000;
const MAX_MODEL_NAME_BYTES: usize = 256;
const MAX_ADDRESS_BYTES: usize = 512;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(AI_HELP_REQUEST_TIMEOUT_SECONDS);
const USER_ROLE: &str = "user";
const LENGTH_FINISH_REASON: &str = "length";
const BEARER_PREFIX: &[u8] = b"Bearer ";
const MAX_ANSWER_TOKENS: u32 = 2_048;

fn refused(reason: AiHelpRefusal) -> Error {
    Error::AiHelp { reason }
}

fn normalized_address(address: &str) -> &str {
    address.trim_end_matches('/')
}

fn parsed_address(address: &str) -> Result<Url> {
    if address.len() > MAX_ADDRESS_BYTES {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    Url::parse(normalized_address(address)).map_err(|_| refused(AiHelpRefusal::AddressNotAllowed))
}

fn host_is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        host.trim_end_matches('.') == LOOPBACK_HOST
            || host.parse::<IpAddr>().is_ok_and(|address| match address {
                IpAddr::V4(ip) => ip.is_loopback(),
                IpAddr::V6(ip) => {
                    ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
                }
            })
    })
}

pub fn address_allowed(address: &str) -> bool {
    let Ok(url) = parsed_address(address) else { return false };
    url.host_str().is_some()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && match url.scheme() {
            HTTPS_SCHEME => true,
            HTTP_SCHEME => host_is_loopback(&url),
            _ => false,
        }
}

pub fn is_loopback_address(address: &str) -> Result<bool> {
    Ok(host_is_loopback(&parsed_address(address)?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiHelpAnswer {
    pub text: String,
    pub model: Option<String>,
    pub elapsed: Duration,
    pub cut_off: bool,
}

#[derive(Deserialize)]
struct ModelListEntry {
    #[serde(rename = "id")]
    id: String,
}

#[derive(Deserialize)]
struct ModelListBody {
    data: Vec<ModelListEntry>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatMessage,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChatMessage {
    content: Option<String>,
}

#[derive(Deserialize)]
struct ChatCompletionBody {
    choices: Vec<ChatChoice>,
    model: Option<String>,
}

fn authorization_header(key: Option<&ModelSecret>) -> Result<Option<reqwest::header::HeaderValue>> {
    key.map(|secret| secret.header(BEARER_PREFIX).map_err(|_| refused(AiHelpRefusal::WrongKey)))
        .transpose()
}

const MODEL_NOT_FOUND_CODE: &str = "model_not_found";
const MAX_SERVICE_MESSAGE_BYTES: usize = 512;
const MAX_SERVICE_CODE_BYTES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ServiceMessage {
    Quoted,
    CodeOnly,
}

fn is_error_code(code: &str) -> bool {
    code.len() <= MAX_SERVICE_CODE_BYTES
        && code.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn status_error(
    status: StatusCode,
    body: &[u8],
    key: Option<&ModelSecret>,
    service_message: ServiceMessage,
) -> Option<Error> {
    if status.is_success() {
        return None;
    }
    if status.is_redirection() {
        return Some(refused(AiHelpRefusal::RedirectRefused));
    }
    if status == StatusCode::UNAUTHORIZED && key.is_none() {
        return Some(refused(AiHelpRefusal::KeyRequired));
    }
    if key.is_some() && matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Some(refused(AiHelpRefusal::WrongKey));
    }
    let parsed = serde_json::from_slice::<serde_json::Value>(body);
    let error = parsed.as_ref().ok().and_then(|value| value.get("error"));
    if status == StatusCode::NOT_FOUND
        && error.is_some_and(|error| {
            error.get("code").and_then(serde_json::Value::as_str) == Some(MODEL_NOT_FOUND_CODE)
        })
    {
        return Some(refused(AiHelpRefusal::ModelMissing));
    }
    let http = status.as_u16();
    if service_message == ServiceMessage::CodeOnly {
        let code = error
            .and_then(|error| error.get("code"))
            .and_then(serde_json::Value::as_str)
            .filter(|code| is_error_code(code));
        let reason = match code {
            Some(code) => format!("service HTTP {http}: {}", clean_line(code, key)),
            None => format!("service HTTP {http}"),
        };
        return Some(Error::Validation { reason });
    }
    let raw = String::from_utf8_lossy(body);
    let message =
        match error.and_then(|error| error.get("message")).and_then(serde_json::Value::as_str) {
            Some(message) => message,
            None => raw.as_ref(),
        };
    let cleaned = clean_line(message, key);
    let message = truncate_bytes(&cleaned, MAX_SERVICE_MESSAGE_BYTES);
    Some(Error::Validation { reason: format!("service HTTP {http}: {message}") })
}

async fn collect_bounded_body(
    response: reqwest::Response,
    limit: usize,
    too_large: AiHelpRefusal,
) -> Result<Vec<u8>> {
    let success = response.status().is_success();
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| refused(AiHelpRefusal::AnswerInterrupted))?;
        let remaining = limit - bytes.len();
        if chunk.len() > remaining {
            if success {
                return Err(refused(too_large));
            }
            bytes.extend_from_slice(&chunk[..remaining]);
            return Ok(bytes);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn run_cancellable<T>(
    cancel: &mut watch::Receiver<bool>,
    request: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    if *cancel.borrow() {
        return Err(refused(AiHelpRefusal::Cancelled));
    }
    tokio::pin!(request);
    let mut listening = true;
    loop {
        tokio::select! {
            biased;
            changed = cancel.changed(), if listening => {
                match changed {
                    Ok(()) if *cancel.borrow_and_update() => return Err(refused(AiHelpRefusal::Cancelled)),
                    Ok(()) => {},
                    Err(_) => listening = false,
                }
            }
            result = &mut request => return result,
        }
    }
}

async fn with_bounds<T>(
    cancel: &mut watch::Receiver<bool>,
    request: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    match tokio::time::timeout(REQUEST_TIMEOUT, run_cancellable(cancel, request)).await {
        Ok(outcome) => outcome,
        Err(_) => Err(refused(AiHelpRefusal::TimedOut)),
    }
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .https_only(false)
        .build()
        .map_err(|_| refused(AiHelpRefusal::ServiceUnreachable))
}

fn nobody_listens(error: &reqwest::Error) -> bool {
    std::iter::successors(error.source(), |&cause| cause.source())
        .filter_map(|error| error.downcast_ref::<std::io::Error>())
        .any(|error| {
            matches!(error.kind(), ErrorKind::ConnectionRefused | ErrorKind::AddrNotAvailable)
        })
}

fn send_refusal(error: &reqwest::Error) -> AiHelpRefusal {
    if !error.is_connect() {
        AiHelpRefusal::AnswerInterrupted
    } else if nobody_listens(error) {
        AiHelpRefusal::ServiceNotRunning
    } else {
        AiHelpRefusal::ServiceUnreachable
    }
}

pub async fn list_models(
    address: &str,
    key: Option<&ModelSecret>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Vec<String>> {
    if !address_allowed(address) {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    with_bounds(cancel, async {
        let client = client()?;
        let authorization = authorization_header(key)?;
        let url = format!("{}/{MODELS_RESOURCE}", normalized_address(address));
        let mut builder = client.get(&url);
        if let Some(header) = authorization {
            builder = builder.header(reqwest::header::AUTHORIZATION, header);
        }
        let response = builder.send().await.map_err(|error| refused(send_refusal(&error)))?;
        let status = response.status();
        let body =
            collect_bounded_body(response, MAX_MODEL_LIST_BYTES, AiHelpRefusal::ModelListTooLarge)
                .await?;
        if let Some(error) = status_error(status, &body, key, ServiceMessage::Quoted) {
            return Err(error);
        }
        let parsed: ModelListBody = serde_json::from_slice(&body)
            .map_err(|_| refused(AiHelpRefusal::FormatNotUnderstood))?;
        if parsed.data.len() > MAX_LISTED_MODELS {
            return Err(refused(AiHelpRefusal::ModelListTooLarge));
        }
        Ok(parsed
            .data
            .into_iter()
            .filter(|entry| entry.id.len() <= MAX_MODEL_NAME_BYTES)
            .map(|entry| clean_line(&entry.id, key))
            .collect())
    })
    .await
}

#[derive(Deserialize)]
struct EmbeddingsBody {
    data: Vec<EmbeddingEntry>,
}

#[derive(Deserialize)]
struct EmbeddingEntry {
    index: usize,
    embedding: Vec<f32>,
}

fn ordered_vectors(mut body: EmbeddingsBody, inputs: usize) -> Result<Vec<Vec<f32>>> {
    body.data.sort_by_key(|entry| entry.index);
    let dimensions = body.data.first().map(|entry| entry.embedding.len());
    let fits = body.data.len() == inputs
        && body.data.iter().enumerate().all(|(position, entry)| {
            entry.index == position
                && Some(entry.embedding.len()) == dimensions
                && !entry.embedding.is_empty()
                && entry.embedding.len() <= MAX_EMBEDDING_DIMENSIONS
                && entry.embedding.iter().all(|value| value.is_finite())
        });
    if !fits {
        return Err(refused(AiHelpRefusal::FormatNotUnderstood));
    }
    Ok(body.data.into_iter().map(|entry| entry.embedding).collect())
}

pub async fn embed(
    address: &str,
    key: Option<&ModelSecret>,
    model: &str,
    inputs: &[String],
    cancel: &mut watch::Receiver<bool>,
) -> Result<Vec<Vec<f32>>> {
    if !address_allowed(address) {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    with_bounds(cancel, async {
        let client = client()?;
        let authorization = authorization_header(key)?;
        let url = format!("{}/{EMBEDDINGS_RESOURCE}", normalized_address(address));
        let mut builder = client.post(&url).json(&json!({"model": model, "input": inputs}));
        if let Some(header) = authorization {
            builder = builder.header(reqwest::header::AUTHORIZATION, header);
        }
        let response = builder.send().await.map_err(|error| refused(send_refusal(&error)))?;
        let status = response.status();
        let body = collect_bounded_body(
            response,
            MAX_EMBEDDINGS_RESPONSE_BYTES,
            AiHelpRefusal::AnswerCutOff,
        )
        .await?;
        if let Some(error) = status_error(status, &body, key, ServiceMessage::CodeOnly) {
            return Err(error);
        }
        let parsed = serde_json::from_slice(&body)
            .map_err(|_| refused(AiHelpRefusal::FormatNotUnderstood))?;
        ordered_vectors(parsed, inputs.len())
    })
    .await
}

pub fn may_cost_money(address: &str) -> Result<bool> {
    let url = parsed_address(address)?;
    if host_is_loopback(&url) {
        return Ok(false);
    }
    let host = url.host_str().ok_or_else(|| refused(AiHelpRefusal::AddressNotAllowed))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Ok(!match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => match ip.to_ipv4_mapped() {
            Some(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
            None => ip.is_unique_local() || ip.is_unicast_link_local(),
        },
        Err(_) => host.ends_with(".local") || !host.contains('.'),
    })
}

fn truncate_bytes(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn sanitize_answer(text: &str) -> String {
    text.chars()
        .filter(|character| {
            (*character == '\n' || !character.is_control())
                && !matches!(*character, '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{180e}'
                | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}')
        })
        .collect()
}

fn clean_text(text: &str, key: Option<&ModelSecret>) -> String {
    let text = sanitize_answer(text);
    match key {
        Some(key) => text.replace(String::from_utf8_lossy(key.as_bytes()).as_ref(), "[redacted]"),
        None => text,
    }
}

fn clean_line(text: &str, key: Option<&ModelSecret>) -> String {
    clean_text(text, key).replace(['\n', '\u{2028}', '\u{2029}'], " ")
}

pub async fn ask_question(
    address: &str,
    key: Option<&ModelSecret>,
    model: &str,
    question: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<AiHelpAnswer> {
    if !address_allowed(address) {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    let started = Instant::now();
    let (answered_model, text, cut_off) = with_bounds(cancel, async {
        let client = client()?;
        let authorization = authorization_header(key)?;
        let url = format!("{}/{CHAT_COMPLETIONS_RESOURCE}", normalized_address(address));
        let body = json!({
            "model": model,
            "messages": [{"role": USER_ROLE, "content": question}],
            "max_tokens": MAX_ANSWER_TOKENS,
        });
        let mut builder = client.post(&url).json(&body);
        if let Some(header) = authorization {
            builder = builder.header(reqwest::header::AUTHORIZATION, header);
        }
        let response = builder.send().await.map_err(|error| refused(send_refusal(&error)))?;
        let status = response.status();
        let raw =
            collect_bounded_body(response, MAX_ANSWER_RESPONSE_BYTES, AiHelpRefusal::AnswerCutOff)
                .await?;
        let service_message = if question == AI_HELP_TEST_QUESTION {
            ServiceMessage::Quoted
        } else {
            ServiceMessage::CodeOnly
        };
        if let Some(error) = status_error(status, &raw, key, service_message) {
            return Err(error);
        }
        let parsed: ChatCompletionBody = serde_json::from_slice(&raw)
            .map_err(|_| refused(AiHelpRefusal::FormatNotUnderstood))?;
        let choice = parsed
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| refused(AiHelpRefusal::FormatNotUnderstood))?;
        if choice.finish_reason.as_deref() == Some(LENGTH_FINISH_REASON) {
            return Err(refused(AiHelpRefusal::AnswerCutOff));
        }
        let content = choice
            .message
            .content
            .filter(|content| !content.trim().is_empty())
            .ok_or_else(|| refused(AiHelpRefusal::EmptyAnswer))?;
        let answered_model = parsed
            .model
            .map(|served| truncate_bytes(&clean_line(&served, key), MAX_MODEL_NAME_BYTES))
            .filter(|served| !served.trim().is_empty());
        let text = clean_text(&content, key);
        let cut_off = text.len() > AI_HELP_MAX_ANSWER_BYTES;
        let text = if cut_off { truncate_bytes(&text, AI_HELP_MAX_ANSWER_BYTES) } else { text };
        Ok((answered_model, text, cut_off))
    })
    .await?;
    Ok(AiHelpAnswer { text, model: answered_model, elapsed: started.elapsed(), cut_off })
}
