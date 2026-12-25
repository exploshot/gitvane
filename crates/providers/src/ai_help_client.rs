use std::net::IpAddr;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::{StatusCode, Url, redirect::Policy};
use serde::Deserialize;
use serde_json::json;
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::ai_help::{AI_HELP_MAX_ANSWER_BYTES, AI_HELP_REQUEST_TIMEOUT_SECONDS};
use tokio::sync::watch;

use crate::model_keys::ModelSecret;

const HTTPS_SCHEME: &str = "https";
const HTTP_SCHEME: &str = "http";
const LOOPBACK_HOST: &str = "localhost";
const MODELS_RESOURCE: &str = "models";
const CHAT_COMPLETIONS_RESOURCE: &str = "chat/completions";
const MAX_RAW_RESPONSE_BYTES: usize = 64 * 1_024;
const MAX_ADDRESS_BYTES: usize = 512;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(AI_HELP_REQUEST_TIMEOUT_SECONDS);
const USER_ROLE: &str = "user";
const LENGTH_FINISH_REASON: &str = "length";
const BEARER_PREFIX: &[u8] = b"Bearer ";
const MAX_ANSWER_TOKENS: u32 = 2_048;

pub fn ai_help_key_handle(address: &str) -> Result<String> {
    if !address_allowed(address) {
        return Err(refused(AiHelpRefusal::AddressNotAllowed));
    }
    let digest = blake3::hash(address.as_bytes());
    Ok(crate::model_keys::model_key_handle(&format!("ai-help-address-{digest}")))
}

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

// see NGG-4379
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
    pub model: String,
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
    content: String,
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

fn status_error(status: StatusCode, body: &[u8], key: Option<&ModelSecret>) -> Option<Error> {
    if status.is_success() {
        return None;
    }
    if status.is_redirection() {
        return Some(refused(AiHelpRefusal::RedirectRefused));
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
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
    let raw = String::from_utf8_lossy(body);
    let message =
        match error.and_then(|error| error.get("message")).and_then(serde_json::Value::as_str) {
            Some(message) => message,
            None => raw.as_ref(),
        };
    let cleaned = clean_text(message, key);
    let message = truncate_bytes(&cleaned, MAX_SERVICE_MESSAGE_BYTES);
    Some(Error::Validation { reason: format!("service HTTP {}: {message}", status.as_u16()) })
}

async fn collect_bounded_body(response: reqwest::Response) -> Result<Vec<u8>> {
    let success = response.status().is_success();
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| refused(AiHelpRefusal::ServiceNotRunning))?;
        let remaining = MAX_RAW_RESPONSE_BYTES - bytes.len();
        if chunk.len() > remaining {
            if success {
                return Err(refused(AiHelpRefusal::AnswerCutOff));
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
        .map_err(|_| refused(AiHelpRefusal::ServiceNotRunning))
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
        let response =
            builder.send().await.map_err(|_| refused(AiHelpRefusal::ServiceNotRunning))?;
        let status = response.status();
        let body = collect_bounded_body(response).await?;
        if let Some(error) = status_error(status, &body, key) {
            return Err(error);
        }
        let parsed: ModelListBody = serde_json::from_slice(&body)
            .map_err(|_| refused(AiHelpRefusal::FormatNotUnderstood))?;
        Ok(parsed.data.into_iter().map(|entry| clean_text(&entry.id, key)).collect())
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
        let response =
            builder.send().await.map_err(|_| refused(AiHelpRefusal::ServiceNotRunning))?;
        let status = response.status();
        let raw = collect_bounded_body(response).await?;
        if let Some(error) = status_error(status, &raw, key) {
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
        let answered_model = match parsed.model {
            Some(served) if !served.is_empty() => served,
            _ => model.to_owned(),
        };
        let text = clean_text(&choice.message.content, key);
        let cut_off = text.len() > AI_HELP_MAX_ANSWER_BYTES;
        let text = if cut_off { truncate_bytes(&text, AI_HELP_MAX_ANSWER_BYTES) } else { text };
        Ok((clean_text(&answered_model, key), text, cut_off))
    })
    .await?;
    Ok(AiHelpAnswer { text, model: answered_model, elapsed: started.elapsed(), cut_off })
}
