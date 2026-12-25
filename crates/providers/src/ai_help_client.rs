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
const MAX_TEST_TOKENS: u32 = 2_048;

pub const AI_HELP_KEY_ACCOUNT: &str = "ai-help";

pub const KNOWN_LOCAL_ADDRESSES: [&str; 3] =
    ["http://localhost:11434/v1", "http://localhost:1234/v1", "http://localhost:8080/v1"];

pub fn ai_help_key_handle() -> String {
    crate::model_keys::model_key_handle(AI_HELP_KEY_ACCOUNT)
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
        host == LOOPBACK_HOST || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
    })
}

// see NGG-4379
pub fn address_allowed(address: &str) -> bool {
    let Ok(url) = parsed_address(address) else { return false };
    url.username().is_empty()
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

fn status_refusal(status: StatusCode, body: &[u8]) -> Option<AiHelpRefusal> {
    if status.is_success() {
        return None;
    }
    if status.is_redirection() {
        return Some(AiHelpRefusal::RedirectRefused);
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Some(AiHelpRefusal::WrongKey);
    }
    if status == StatusCode::NOT_FOUND {
        return Some(AiHelpRefusal::ModelMissing);
    }
    if status == StatusCode::BAD_REQUEST
        && std::str::from_utf8(body).is_ok_and(|text| text.to_ascii_lowercase().contains("model"))
    {
        return Some(AiHelpRefusal::ModelMissing);
    }
    Some(AiHelpRefusal::FormatNotUnderstood)
}

async fn collect_bounded_body(response: reqwest::Response) -> Result<Vec<u8>> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| refused(AiHelpRefusal::ServiceNotRunning))?;
        if bytes.len().saturating_add(chunk.len()) > MAX_RAW_RESPONSE_BYTES {
            return Err(refused(AiHelpRefusal::AnswerCutOff));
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
    tokio::select! {
        biased;
        changed = cancel.changed() => {
            changed.map_err(|_| refused(AiHelpRefusal::Cancelled))?;
            Err(refused(AiHelpRefusal::Cancelled))
        }
        result = request => result,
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
        if let Some(reason) = status_refusal(status, &body) {
            return Err(refused(reason));
        }
        let parsed: ModelListBody = serde_json::from_slice(&body)
            .map_err(|_| refused(AiHelpRefusal::FormatNotUnderstood))?;
        Ok(parsed.data.into_iter().map(|entry| entry.id).collect())
    })
    .await
}

pub async fn discover_local_service(cancel: &mut watch::Receiver<bool>) -> Option<String> {
    for address in KNOWN_LOCAL_ADDRESSES {
        if list_models(address, None, cancel).await.is_ok() {
            return Some(address.to_owned());
        }
    }
    None
}

fn sanitize_answer(text: &str) -> String {
    text.chars().filter(|character| character == &'\n' || !character.is_control()).collect()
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
            "max_tokens": MAX_TEST_TOKENS,
        });
        let mut builder = client.post(&url).json(&body);
        if let Some(header) = authorization {
            builder = builder.header(reqwest::header::AUTHORIZATION, header);
        }
        let response =
            builder.send().await.map_err(|_| refused(AiHelpRefusal::ServiceNotRunning))?;
        let status = response.status();
        let raw = collect_bounded_body(response).await?;
        if let Some(reason) = status_refusal(status, &raw) {
            return Err(refused(reason));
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
        let text = sanitize_answer(&choice.message.content);
        let cut_off = text.len() > AI_HELP_MAX_ANSWER_BYTES;
        let text =
            if cut_off { text.chars().take(AI_HELP_MAX_ANSWER_BYTES).collect() } else { text };
        Ok((answered_model, text, cut_off))
    })
    .await?;
    Ok(AiHelpAnswer { text, model: answered_model, elapsed: started.elapsed(), cut_off })
}
