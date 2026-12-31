use reqwest::header::{AUTHORIZATION, HeaderName, HeaderValue};
use reqwest::{StatusCode, Url};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shared_errors::{AgentToolingRejection, Error, MicroVmSessionId, ModelKeyRefusal, Result};
use shared_types::account_registry::{
    ACCOUNT_KEYCHAIN_SCHEME, AccountCredentialReference, AccountToolKind, OPENROUTER_SERVICE_URL,
};
use shared_types::agent_runtime::AgentRunId;

use crate::egress::{
    ANTHROPIC_KEY_HEADER, AllowedHost, BEARER_PREFIX, CredentialAttachment, EgressBody,
    EgressMethod, EgressPolicy, EgressRefusal, EgressRequest, EgressService, GOOGLE_KEY_HEADER,
    HttpTransport, Resolver,
};

pub(crate) const MODEL_KEYCHAIN_SERVICE: &str = "dev.gitvane.model.credentials.v1";
pub const MAX_MODEL_SECRET_BYTES: usize = 4_096;
const MAX_KEY_CHECK_BYTES: usize = 8 * 1024 * 1024;
const MODELS_RESOURCE: &str = "models";
const KEY_RESOURCE: &str = "key";
const COUNT_TOKENS_RESOURCE: &str = "messages/count_tokens";
const MODEL_ID_FIELD: &str = "id";
const TOOLS_PARAMETER: &str = "tools";
const CHECK_MESSAGE: &str = "ping";
const NO_CREDIT: f64 = 0.0;
const FREE: f64 = 0.0;
const REJECTED_REQUEST_STATUS: u16 = 400;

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
            return Err(Error::ModelKeyInvalid);
        }
        Ok(secret)
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.0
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

fn keychain_account(handle: &str) -> Result<&str> {
    handle
        .strip_prefix(ACCOUNT_KEYCHAIN_SCHEME)
        .and_then(|rest| rest.strip_prefix(':'))
        .filter(|account| !account.is_empty())
        .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))
}

pub fn model_key_handle(account_id: &str) -> String {
    format!("{ACCOUNT_KEYCHAIN_SCHEME}:{account_id}")
}

pub fn store_model_key(handle: &str, secret: &ModelSecret) -> Result<()> {
    crate::credential_store::write(
        MODEL_KEYCHAIN_SERVICE,
        keychain_account(handle)?,
        secret.as_bytes(),
    )
}

pub fn delete_model_key(handle: &str) -> Result<()> {
    crate::credential_store::delete(MODEL_KEYCHAIN_SERVICE, keychain_account(handle)?)
}

pub fn model_key_stored(handle: &str) -> Result<bool> {
    Ok(crate::credential_store::read(MODEL_KEYCHAIN_SERVICE, keychain_account(handle)?)?
        .is_some_and(|secret| !secret.is_empty()))
}

impl ModelKeychain for OsModelKeychain {
    fn read(&self, handle: &str) -> Result<ModelSecret> {
        let bytes =
            crate::credential_store::read(MODEL_KEYCHAIN_SERVICE, keychain_account(handle)?)?
                .ok_or(Error::ModelKeyMissing)?;
        ModelSecret::new(bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConfiguredModel {
    NotChecked,
    Found,
    Missing,
    WithoutTools,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelKeyCheck {
    pub models: usize,
    pub configured_model: ConfiguredModel,
    pub credit_remaining: Option<f64>,
}

impl std::fmt::Display for ModelKeyCheck {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Key accepted, {} models", self.models)?;
        match self.credit_remaining {
            Some(credit) => write!(formatter, ", ${credit:.2} left for this key")?,
            None => formatter.write_str(", the service does not report the remaining credit")?,
        }
        formatter.write_str(match self.configured_model {
            ConfiguredModel::NotChecked | ConfiguredModel::Found => "",
            ConfiguredModel::Missing => {
                ", but the service does not offer the model of this account"
            }
            ConfiguredModel::WithoutTools => ", but the model of this account cannot use tools",
        })
    }
}

#[derive(Deserialize)]
struct ModelList<M> {
    data: Vec<M>,
}

#[derive(Deserialize)]
struct GeminiModels {
    models: Vec<IgnoredAny>,
}

pub struct ModelPrice {
    pub(crate) input: f64,
    pub(crate) output: f64,
    pub(crate) request: f64,
    pub(crate) image: f64,
    pub(crate) longest_reply_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct PricedModel {
    pricing: ListedPrice,
    top_provider: Option<ReplyLimit>,
}

#[derive(Deserialize)]
struct ReplyLimit {
    max_completion_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct ListedPrice {
    prompt: String,
    completion: String,
    request: Option<String>,
    image: Option<String>,
    input_cache_write: Option<String>,
    internal_reasoning: Option<String>,
}

fn usd(text: &str) -> Result<f64> {
    match text.parse::<f64>() {
        Ok(price) if price.is_finite() && price >= FREE => Ok(price),
        Ok(_) | Err(_) => Err(refusal(ModelKeyRefusal::PriceUnknown)),
    }
}

impl PricedModel {
    fn price(&self) -> Result<ModelPrice> {
        let optional = |price: &Option<String>| price.as_deref().map_or(Ok(FREE), usd);
        let listed = &self.pricing;
        Ok(ModelPrice {
            input: usd(&listed.prompt)?.max(optional(&listed.input_cache_write)?),
            output: usd(&listed.completion)?.max(optional(&listed.internal_reasoning)?),
            request: optional(&listed.request)?,
            image: optional(&listed.image)?,
            longest_reply_tokens: self
                .top_provider
                .as_ref()
                .and_then(|provider| provider.max_completion_tokens),
        })
    }
}

#[derive(Deserialize)]
struct ListedModel {
    id: String,
    supported_parameters: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct KeyReply {
    data: KeyLimits,
}

#[derive(Deserialize)]
struct KeyLimits {
    limit_remaining: Option<f64>,
}

struct CheckedKey {
    secret: ModelSecret,
    host: String,
    tool: AccountToolKind,
}

impl CredentialAttachment for CheckedKey {
    fn admit(
        &self,
        _host: &str,
        _account_id: &str,
        _url: &Url,
        _headers: &[(String, String)],
    ) -> std::result::Result<(), EgressRefusal> {
        Ok(())
    }

    fn authorization(
        &self,
        host: &str,
        _account_id: &str,
        _url: &Url,
    ) -> Result<Option<(HeaderName, HeaderValue)>> {
        if host != self.host {
            return Ok(None);
        }
        let (name, prefix) = match self.tool {
            AccountToolKind::ClaudeCode => {
                (HeaderName::from_static(ANTHROPIC_KEY_HEADER), &b""[..])
            }
            AccountToolKind::Codex => (AUTHORIZATION, BEARER_PREFIX),
            AccountToolKind::Antigravity => (HeaderName::from_static(GOOGLE_KEY_HEADER), &b""[..]),
        };
        Ok(Some((name, self.secret.header(prefix)?)))
    }
}

struct KeyCheckClient<'a, R: ?Sized, T: ?Sized> {
    base: &'a str,
    key: CheckedKey,
    egress: EgressService,
    resolver: &'a R,
    transport: &'a T,
}

fn status_refusal(status: u16) -> Option<ModelKeyRefusal> {
    match StatusCode::from_u16(status) {
        Ok(code) if code.is_success() => None,
        Ok(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => Some(ModelKeyRefusal::InvalidKey),
        Ok(StatusCode::PAYMENT_REQUIRED) => Some(ModelKeyRefusal::NoCredit),
        Ok(StatusCode::TOO_MANY_REQUESTS) => Some(ModelKeyRefusal::RateLimited),
        Ok(code) if code.is_server_error() => Some(ModelKeyRefusal::Unreachable),
        Ok(_) | Err(_) => Some(ModelKeyRefusal::Refused { status }),
    }
}

fn refusal(reason: ModelKeyRefusal) -> Error {
    Error::ModelKeyRefused { reason }
}

async fn collect(body: EgressBody) -> Result<Vec<u8>> {
    let mut receiver = match body {
        EgressBody::Complete(bytes) => return Ok(bytes),
        EgressBody::Streaming(receiver) | EgressBody::Chunked(receiver) => receiver,
        EgressBody::Tunnel { .. } => {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
    };
    let mut bytes = Vec::new();
    while let Some(item) = receiver.recv().await {
        let Some(chunk) = item? else { return Ok(bytes) };
        if chunk.len() > MAX_KEY_CHECK_BYTES - bytes.len() {
            return Err(rejected(AgentToolingRejection::LimitExceeded));
        }
        bytes.extend_from_slice(&chunk);
    }
    Err(rejected(AgentToolingRejection::ProtocolRejected))
}

impl<R: Resolver + ?Sized, T: HttpTransport + ?Sized> KeyCheckClient<'_, R, T> {
    async fn send(&self, method: EgressMethod, resource: &str, body: &[u8]) -> Result<Vec<u8>> {
        let request = EgressRequest {
            url: format!("{}/{resource}", self.base),
            method,
            account_id: String::new(),
            headers: Vec::new(),
        };
        let session = MicroVmSessionId::try_from(AgentRunId::generate()?.to_hex())?;
        let unreachable = |_| refusal(ModelKeyRefusal::Unreachable);
        let response = self
            .egress
            .execute(session, request, body, self.resolver, self.transport, &self.key)
            .await?
            .response
            .map_err(unreachable)?;
        match status_refusal(response.status) {
            Some(reason) => Err(refusal(reason)),
            None => collect(response.body).await.map_err(unreachable),
        }
    }

    async fn read<D: DeserializeOwned>(&self, resource: &str) -> Result<D> {
        serde_json::from_slice(&self.send(EgressMethod::Get, resource, b"").await?)
            .map_err(|_| refusal(ModelKeyRefusal::NotCompatible))
    }

    async fn check_gemini(&self) -> Result<ModelKeyCheck> {
        match self.read::<GeminiModels>(MODELS_RESOURCE).await {
            Err(Error::ModelKeyRefused {
                reason: ModelKeyRefusal::Refused { status: REJECTED_REQUEST_STATUS },
            }) => Err(refusal(ModelKeyRefusal::InvalidKey)),
            listed => Ok(ModelKeyCheck {
                models: listed?.models.len(),
                configured_model: ConfiguredModel::NotChecked,
                credit_remaining: None,
            }),
        }
    }

    async fn check(&self, configured: Option<&str>) -> Result<ModelKeyCheck> {
        if self.key.tool == AccountToolKind::Antigravity {
            return self.check_gemini().await;
        }
        let credit_remaining = if self.base == OPENROUTER_SERVICE_URL {
            self.read::<KeyReply>(KEY_RESOURCE).await?.data.limit_remaining
        } else {
            None
        };
        if credit_remaining.is_some_and(|credit| credit <= NO_CREDIT) {
            return Err(refusal(ModelKeyRefusal::NoCredit));
        }
        let listed = self.read::<ModelList<ListedModel>>(MODELS_RESOURCE).await?.data;
        if self.key.tool == AccountToolKind::ClaudeCode
            && let Some(model) = listed.first()
        {
            self.check_credit(&model.id).await?;
        }
        Ok(ModelKeyCheck {
            models: listed.len(),
            configured_model: configured
                .map_or(ConfiguredModel::NotChecked, |model| configured_model(&listed, model)),
            credit_remaining,
        })
    }

    async fn check_credit(&self, model: &str) -> Result<()> {
        let body = json!({
            "model": model,
            "messages": [{"role": "user", "content": CHECK_MESSAGE}],
        })
        .to_string();
        match self.send(EgressMethod::Post, COUNT_TOKENS_RESOURCE, body.as_bytes()).await {
            Err(Error::ModelKeyRefused {
                reason:
                    ModelKeyRefusal::NoCredit
                    | ModelKeyRefusal::Refused { status: REJECTED_REQUEST_STATUS },
            }) => Err(refusal(ModelKeyRefusal::NoCredit)),
            Err(Error::ModelKeyRefused { reason: ModelKeyRefusal::Refused { .. } }) => Ok(()),
            counted => counted.map(|_| ()),
        }
    }
}

fn configured_model(listed: &[ListedModel], configured: &str) -> ConfiguredModel {
    match listed.iter().find(|model| model.id == configured) {
        None => ConfiguredModel::Missing,
        Some(ListedModel { supported_parameters: Some(parameters), .. })
            if !parameters.iter().any(|parameter| parameter == TOOLS_PARAMETER) =>
        {
            ConfiguredModel::WithoutTools
        }
        Some(_) => ConfiguredModel::Found,
    }
}

fn key_client<'a, R: Resolver + ?Sized, T: HttpTransport + ?Sized>(
    credential: &'a AccountCredentialReference,
    tool: AccountToolKind,
    secret: ModelSecret,
    resolver: &'a R,
    transport: &'a T,
) -> Result<KeyCheckClient<'a, R, T>> {
    let unavailable = || rejected(AgentToolingRejection::ModelUnavailable);
    let base = credential.service_url(tool).ok_or_else(unavailable)?;
    let host =
        Url::parse(base).map_err(|_| unavailable())?.host_str().ok_or_else(unavailable)?.to_owned();
    let policy = EgressPolicy::new(vec![AllowedHost::new(
        &host,
        vec![EgressMethod::Get, EgressMethod::Post],
    )?]);
    Ok(KeyCheckClient {
        base,
        key: CheckedKey { secret, host, tool },
        egress: EgressService::new(policy),
        resolver,
        transport,
    })
}

pub async fn check_model_key(
    credential: &AccountCredentialReference,
    tool: AccountToolKind,
    secret: ModelSecret,
    resolver: &(impl Resolver + ?Sized),
    transport: &(impl HttpTransport + ?Sized),
) -> Result<ModelKeyCheck> {
    key_client(credential, tool, secret, resolver, transport)?
        .check(credential.endpoint_model())
        .await
}

pub async fn model_price(
    credential: &AccountCredentialReference,
    tool: AccountToolKind,
    model: &str,
    keychain: &dyn ModelKeychain,
    resolver: &(impl Resolver + ?Sized),
    transport: &(impl HttpTransport + ?Sized),
) -> Result<ModelPrice> {
    let unknown = || refusal(ModelKeyRefusal::PriceUnknown);
    let secret = keychain.read(credential.key_handle().ok_or_else(unknown)?)?;
    let listed = key_client(credential, tool, secret, resolver, transport)?
        .read::<ModelList<Value>>(MODELS_RESOURCE)
        .await?
        .data
        .into_iter()
        .find(|listed| listed.get(MODEL_ID_FIELD).and_then(Value::as_str) == Some(model))
        .ok_or_else(unknown)?;
    serde_json::from_value::<PricedModel>(listed).map_err(|_| unknown())?.price()
}
