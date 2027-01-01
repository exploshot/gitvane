use serde::{Deserialize, Serialize};
use shared_errors::AccountRegistryRejection as Rejection;
pub use shared_errors::account_registry::AccountToolKind;

pub const ACCOUNT_REGISTRY_SCHEMA_VERSION: u16 = 2;
pub const DEFAULT_ACCOUNT_CONCURRENCY_CAP: usize = 1;
const LEGACY_ACCOUNT_REGISTRY_SCHEMA_VERSION: u16 = 1;
pub const ACCOUNT_REGISTRY_DIR_PREFIX: &str = "account-";
pub const ACCOUNT_KEYCHAIN_SCHEME: &str = "keychain";
pub const ACCOUNT_ENDPOINT_SCHEME_PREFIX: &str = "https://";
pub const ANTHROPIC_SERVICE_URL: &str = "https://api.anthropic.com/v1";
pub const OPENAI_SERVICE_URL: &str = "https://api.openai.com/v1";
pub const OPENROUTER_SERVICE_URL: &str = "https://openrouter.ai/api/v1";
pub const OPENROUTER_DEFAULT_MODEL: &str = "openai/gpt-5.1-codex-mini";
pub const GEMINI_SERVICE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const ACCOUNT_ID_BYTES: usize = 36;
pub const MICRO_USD_PER_CENT: u64 = 10_000;
pub const UNITS_PER_TOKEN: u64 = 10;
const USD_UNIT: &str = "usd";
const TOKEN_UNIT: &str = "tokens";
const DEFAULT_RUN_LIMIT_USD_CENTS: u64 = 100;
const DEFAULT_RUN_LIMIT_TOKENS: u64 = 300_000;
const MAX_RUN_LIMIT_USD_CENTS: u64 = 100_000;
const MAX_RUN_LIMIT_TOKENS: u64 = 100_000_000;
const CENTS_PER_USD: u64 = 100;
const CENT_DIGITS: usize = 2;
const DECIMAL_POINT: char = '.';
pub const MAX_ACCOUNTS: usize = 64;
pub const MAX_FALLBACKS: usize = 16;
pub const MAX_TOOL_SELECTIONS: usize = 8;
pub const MAX_REPOSITORY_OVERRIDES: usize = 512;
// The store's persisted record envelope adds one encoding-
// version byte on top of this JSON payload; see ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES.
pub const MAX_ENCODED_REGISTRY_BYTES: usize = 256 * 1024 - 1;
pub const MAX_LABEL_BYTES: usize = 128;
pub const MIN_KEYCHAIN_HANDLE_BYTES: usize = 1;
pub const MAX_KEYCHAIN_HANDLE_BYTES: usize = 256;
pub const MAX_ENDPOINT_URL_BYTES: usize = 512;
pub const MAX_ENDPOINT_MODEL_BYTES: usize = 128;
pub const MAX_REMOTE_URL_BYTES: usize = 512;
pub const MAX_HOST_BYTES: usize = 253;
pub const MAX_PATH_SEGMENT_BYTES: usize = 100;
pub const MAX_PATH_SEGMENTS: usize = 16;
pub const MIN_PATH_SEGMENTS: usize = 2;
pub const REMOTE_KEY_SEPARATOR: char = '/';

const UUID_GROUP_BYTES: [usize; 5] = [8, 4, 4, 4, 12];
const UUID_SEPARATOR: char = '-';
const SCHEME_SEPARATOR: &str = "://";
const HTTPS_SCHEME: &str = "https";
const SSH_SCHEME: &str = "ssh";
const USERINFO_SEPARATOR: char = '@';
const PORT_SEPARATOR: char = ':';
const GIT_SUFFIX: &str = ".git";
const SSH_OVER_HTTPS_HOSTS: [(&str, &str); 2] =
    [("ssh.github.com", "github.com"), ("altssh.gitlab.com", "gitlab.com")];
const HOST_LABEL_SEPARATOR: &str = ".";
const HOST_REPEATED_SEPARATOR: &str = "..";
const HOST_DASH: &str = "-";
const HOST_EXTRA_BYTES: &[u8] = b".-";
const SEGMENT_EXTRA_BYTES: &[u8] = b"._-";
const DOT_SEGMENT: &str = ".";
const DOT_DOT_SEGMENT: &str = "..";
const FORBIDDEN_URL_BYTES: &[u8] = b"?#\\%";
const ENDPOINT_FORBIDDEN_BYTES: &[u8] = b"?#\\@";

const OPENAI_DOMAIN: &str = ".openai.com";

const FIELD_ACCOUNT_ID: &str = "accounts.id";
const FIELD_ACCOUNT_LABEL: &str = "accounts.label";
const FIELD_KEYCHAIN_HANDLE: &str = "accounts.credential.handle";
const FIELD_ENDPOINT_URL: &str = "accounts.credential.url";
const FIELD_ENDPOINT_MODEL: &str = "accounts.credential.model";
const FIELD_KEY_ACCOUNT_USE: &str = "accounts.keyAccountUse";
const FIELD_RUN_LIMIT: &str = "accounts.runLimit";
const FIELD_ACCOUNTS: &str = "accounts";
const FIELD_CONCURRENCY_CAP: &str = "accounts.concurrencyCap";
const FIELD_GLOBAL_SELECTIONS: &str = "globalSelections";
const FIELD_REPOSITORY_OVERRIDES: &str = "repositoryOverrides";
const FIELD_FALLBACKS: &str = "fallbacks";

type Result<T> = std::result::Result<T, Rejection>;

fn is_lowercase_hex(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'a'..=b'f')
}

fn is_canonical_uuid(value: &str) -> bool {
    if value.len() != ACCOUNT_ID_BYTES {
        return false;
    }
    let mut groups = value.split(UUID_SEPARATOR);
    for expected in UUID_GROUP_BYTES {
        let Some(group) = groups.next() else { return false };
        if group.len() != expected || !group.bytes().all(is_lowercase_hex) {
            return false;
        }
    }
    groups.next().is_none()
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountId(String);

impl AccountId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn directory_name(&self) -> String {
        format!("{ACCOUNT_REGISTRY_DIR_PREFIX}{}", self.0)
    }
}

impl TryFrom<String> for AccountId {
    type Error = Rejection;

    fn try_from(value: String) -> Result<Self> {
        if !is_canonical_uuid(&value) {
            return Err(Rejection::InvalidAccountId { field: FIELD_ACCOUNT_ID });
        }
        Ok(Self(value))
    }
}

impl From<AccountId> for String {
    fn from(account: AccountId) -> Self {
        account.0
    }
}

impl std::fmt::Display for AccountId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LoginEmail {
    Known(String),
    Absent,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "lane", rename_all = "snake_case")]
pub enum AccountCredentialReference {
    SubscriptionProfile,
    ApiKey { handle: String },
    Endpoint { url: String },
    OpenAiCompatible { handle: String, url: String, model: String },
}

impl AccountCredentialReference {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::SubscriptionProfile => Ok(()),
            Self::ApiKey { handle } => validate_keychain_handle(handle),
            Self::Endpoint { url } => validate_endpoint_url(url),
            Self::OpenAiCompatible { handle, url, model } => {
                validate_keychain_handle(handle)?;
                validate_service_url(url)?;
                validate_endpoint_model(model)
            }
        }
    }

    pub fn key_handle(&self) -> Option<&str> {
        match self {
            Self::ApiKey { handle } | Self::OpenAiCompatible { handle, .. } => Some(handle),
            Self::SubscriptionProfile | Self::Endpoint { .. } => None,
        }
    }

    pub fn endpoint_model(&self) -> Option<&str> {
        match self {
            Self::OpenAiCompatible { model, .. } => Some(model),
            Self::SubscriptionProfile | Self::ApiKey { .. } | Self::Endpoint { .. } => None,
        }
    }

    pub fn service_url(&self, tool: AccountToolKind) -> Option<&str> {
        match (self, tool) {
            (Self::ApiKey { .. }, AccountToolKind::ClaudeCode) => Some(ANTHROPIC_SERVICE_URL),
            (Self::ApiKey { .. }, AccountToolKind::Codex) => Some(OPENAI_SERVICE_URL),
            (Self::OpenAiCompatible { url, .. }, _) => Some(url),
            (Self::ApiKey { .. }, AccountToolKind::Antigravity) => Some(GEMINI_SERVICE_URL),
            (Self::SubscriptionProfile | Self::Endpoint { .. }, _) => None,
        }
    }
}

fn validate_keychain_handle(handle: &str) -> Result<()> {
    if handle.len() > MAX_KEYCHAIN_HANDLE_BYTES {
        return Err(Rejection::ValueTooLarge { field: FIELD_KEYCHAIN_HANDLE });
    }
    let Some((scheme, reference)) = handle.split_once(PORT_SEPARATOR) else {
        return Err(Rejection::InvalidCredentialReference { field: FIELD_KEYCHAIN_HANDLE });
    };
    if scheme != ACCOUNT_KEYCHAIN_SCHEME
        || reference.len() < MIN_KEYCHAIN_HANDLE_BYTES
        || !reference.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(Rejection::InvalidCredentialReference { field: FIELD_KEYCHAIN_HANDLE });
    }
    Ok(())
}

fn validate_endpoint_url(url: &str) -> Result<()> {
    if url.len() > MAX_ENDPOINT_URL_BYTES {
        return Err(Rejection::ValueTooLarge { field: FIELD_ENDPOINT_URL });
    }
    let forbidden = url
        .bytes()
        .any(|byte| !byte.is_ascii_graphic() || ENDPOINT_FORBIDDEN_BYTES.contains(&byte));
    let authority = if let Some(authority) = url.strip_prefix(ACCOUNT_ENDPOINT_SCHEME_PREFIX) {
        authority
    } else if let Some(authority) = url.strip_prefix("http://") {
        let socket = authority
            .trim_end_matches('/')
            .parse::<std::net::SocketAddr>()
            .map_err(|_| Rejection::InvalidCredentialReference { field: FIELD_ENDPOINT_URL })?;
        if !socket.ip().is_loopback()
            || socket.port() == 0
            || authority.trim_end_matches('/') != socket.to_string()
            || authority.matches('/').count() > 1
        {
            return Err(Rejection::InvalidCredentialReference { field: FIELD_ENDPOINT_URL });
        }
        authority
    } else {
        return Err(Rejection::InvalidCredentialReference { field: FIELD_ENDPOINT_URL });
    };
    if forbidden || authority.is_empty() {
        return Err(Rejection::InvalidCredentialReference { field: FIELD_ENDPOINT_URL });
    }
    Ok(())
}

pub fn validate_service_url(url: &str) -> Result<()> {
    let refused = || Rejection::InvalidCredentialReference { field: FIELD_ENDPOINT_URL };
    if url.len() > MAX_ENDPOINT_URL_BYTES {
        return Err(Rejection::ValueTooLarge { field: FIELD_ENDPOINT_URL });
    }
    let address = url.strip_prefix(ACCOUNT_ENDPOINT_SCHEME_PREFIX).ok_or_else(refused)?;
    let mut parts = address.split(REMOTE_KEY_SEPARATOR);
    let authority = parts.next().ok_or_else(refused)?;
    let host = normalized_host(authority).map_err(|_| refused())?;
    let registered_name = host
        .rsplit_once(HOST_LABEL_SEPARATOR)
        .is_some_and(|(_, top)| top.starts_with(|first: char| first.is_ascii_lowercase()));
    if host != authority || !registered_name {
        return Err(refused());
    }
    parts.try_for_each(validate_path_segment).map_err(|_| refused())
}

fn validate_endpoint_model(model: &str) -> Result<()> {
    if model.len() > MAX_ENDPOINT_MODEL_BYTES {
        return Err(Rejection::ValueTooLarge { field: FIELD_ENDPOINT_MODEL });
    }
    if model.is_empty() || !model.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(Rejection::InvalidCredentialReference { field: FIELD_ENDPOINT_MODEL });
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<()> {
    if label.len() > MAX_LABEL_BYTES {
        return Err(Rejection::ValueTooLarge { field: FIELD_ACCOUNT_LABEL });
    }
    if label.trim().is_empty() || label.chars().any(char::is_control) {
        return Err(Rejection::InvalidLabel { field: FIELD_ACCOUNT_LABEL });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RunSpendingLimit {
    UsdCents(u64),
    Tokens(u64),
}

impl RunSpendingLimit {
    fn default_for(service_url: &str) -> Self {
        if service_url == OPENROUTER_SERVICE_URL {
            Self::UsdCents(DEFAULT_RUN_LIMIT_USD_CENTS)
        } else {
            Self::Tokens(DEFAULT_RUN_LIMIT_TOKENS)
        }
    }

    pub fn with_amount(self, amount: u64) -> Result<Self> {
        let (limit, max) = match self {
            Self::UsdCents(_) => (Self::UsdCents(amount), MAX_RUN_LIMIT_USD_CENTS),
            Self::Tokens(_) => (Self::Tokens(amount), MAX_RUN_LIMIT_TOKENS),
        };
        if amount == 0 || amount > max {
            return Err(self.invalid());
        }
        Ok(limit)
    }

    pub fn amount(self) -> u64 {
        match self {
            Self::UsdCents(amount) | Self::Tokens(amount) => amount,
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::UsdCents(_) => USD_UNIT,
            Self::Tokens(_) => TOKEN_UNIT,
        }
    }

    pub fn units(self) -> u64 {
        match self {
            Self::UsdCents(cents) => cents.saturating_mul(MICRO_USD_PER_CENT),
            Self::Tokens(tokens) => tokens.saturating_mul(UNITS_PER_TOKEN),
        }
    }

    pub fn amount_text(self) -> String {
        match self {
            Self::UsdCents(cents) => {
                format!("{}{DECIMAL_POINT}{:02}", cents / CENTS_PER_USD, cents % CENTS_PER_USD)
            }
            Self::Tokens(tokens) => tokens.to_string(),
        }
    }

    pub fn parse_amount(self, text: &str) -> Result<Self> {
        let text = text.trim();
        let (whole, fraction) = match (self, text.split_once(DECIMAL_POINT)) {
            (Self::UsdCents(_), Some((whole, fraction))) => (whole, fraction),
            _ => (text, ""),
        };
        let digits = |value: &str| value.bytes().all(|byte| byte.is_ascii_digit());
        if !digits(whole) || !digits(fraction) || fraction.len() > CENT_DIGITS {
            return Err(self.invalid());
        }
        let encoded = match self {
            Self::UsdCents(_) => format!("{whole}{fraction:0<CENT_DIGITS$}"),
            Self::Tokens(_) => whole.to_owned(),
        };
        self.with_amount(encoded.parse().map_err(|_| self.invalid())?)
    }

    fn invalid(self) -> Rejection {
        let max = match self {
            Self::UsdCents(_) => Self::UsdCents(MAX_RUN_LIMIT_USD_CENTS),
            Self::Tokens(_) => Self::Tokens(MAX_RUN_LIMIT_TOKENS),
        };
        Rejection::InvalidRunLimit { max: max.to_string() }
    }
}

impl std::fmt::Display for RunSpendingLimit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UsdCents(_) => write!(formatter, "${}", self.amount_text()),
            Self::Tokens(_) => write!(formatter, "{} tokens", self.amount_text()),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyAccountUse {
    #[default]
    Unasked,
    OnlyWhenChosen,
    WhenNeeded,
    First,
}

impl KeyAccountUse {
    fn is_unasked(&self) -> bool {
        matches!(self, Self::Unasked)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountProfile {
    pub id: AccountId,
    pub tool: AccountToolKind,
    pub label: String,
    pub credential: AccountCredentialReference,
    pub enabled: bool,
    pub concurrency_cap: usize,
    #[serde(default, skip_serializing_if = "KeyAccountUse::is_unasked")]
    pub key_account_use: KeyAccountUse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_limit: Option<u64>,
    pub created_at_unix_seconds: i64,
    pub updated_at_unix_seconds: i64,
}

impl AccountProfile {
    pub fn validate(&self) -> Result<()> {
        validate_label(&self.label)?;
        self.credential.validate()?;
        if matches!(self.credential, AccountCredentialReference::OpenAiCompatible { .. })
            && self.tool != AccountToolKind::Codex
        {
            return Err(Rejection::ToolMismatch { field: FIELD_ENDPOINT_URL });
        }
        if matches!(self.key_account_use, KeyAccountUse::WhenNeeded | KeyAccountUse::First)
            && !self.paid_by_key()
        {
            return Err(Rejection::InvalidCredentialReference { field: FIELD_KEY_ACCOUNT_USE });
        }
        let antigravity = self.tool == AccountToolKind::Antigravity;
        let personal =
            antigravity && self.credential == AccountCredentialReference::SubscriptionProfile;
        if antigravity
            && !personal
            && !matches!(self.credential, AccountCredentialReference::ApiKey { .. })
        {
            return Err(Rejection::InvalidCredentialReference { field: FIELD_KEYCHAIN_HANDLE });
        }
        if self.run_limit.is_some() {
            self.run_spending_limit()?
                .ok_or(Rejection::InvalidCredentialReference { field: FIELD_RUN_LIMIT })?;
        }
        if self.concurrency_cap < DEFAULT_ACCOUNT_CONCURRENCY_CAP
            || (personal && self.concurrency_cap != DEFAULT_ACCOUNT_CONCURRENCY_CAP)
        {
            return Err(Rejection::InvalidConcurrencyCap { field: FIELD_CONCURRENCY_CAP });
        }
        if self.created_at_unix_seconds <= 0
            || self.updated_at_unix_seconds < self.created_at_unix_seconds
        {
            return Err(Rejection::TimestampsOutOfOrder { account: self.id.as_str().to_owned() });
        }
        Ok(())
    }

    pub fn directory_name(&self) -> String {
        self.id.directory_name()
    }

    pub fn paid_by_key(&self) -> bool {
        self.credential.key_handle().is_some()
    }

    pub fn needs_choice(&self) -> bool {
        self.paid_by_key()
            && matches!(
                self.key_account_use,
                KeyAccountUse::Unasked | KeyAccountUse::OnlyWhenChosen
            )
    }

    pub fn run_spending_limit(&self) -> Result<Option<RunSpendingLimit>> {
        let Some(url) = self.credential.service_url(self.tool) else { return Ok(None) };
        let limit = RunSpendingLimit::default_for(url);
        match self.run_limit {
            Some(amount) => limit.with_amount(amount).map(Some),
            None => Ok(Some(limit)),
        }
    }

    pub fn uses_openai_key(&self) -> bool {
        self.credential
            .service_url(self.tool)
            .and_then(|url| url.strip_prefix(ACCOUNT_ENDPOINT_SCHEME_PREFIX)?.split('/').next())
            .is_some_and(|host| host.ends_with(OPENAI_DOMAIN))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountSelection {
    pub default_account: AccountId,
    pub fallbacks: Vec<AccountId>,
}

impl AccountSelection {
    pub fn ordered_accounts(&self) -> impl Iterator<Item = &AccountId> {
        std::iter::once(&self.default_account).chain(self.fallbacks.iter())
    }

    pub fn validate(&self) -> Result<()> {
        if self.fallbacks.len() > MAX_FALLBACKS {
            return Err(Rejection::TooManyEntries {
                field: FIELD_FALLBACKS,
                count: self.fallbacks.len(),
                max: MAX_FALLBACKS,
            });
        }
        for (index, fallback) in self.fallbacks.iter().enumerate() {
            if *fallback == self.default_account {
                return Err(Rejection::DefaultAccountRepeatedInFallbacks {
                    field: FIELD_FALLBACKS,
                });
            }
            if self.fallbacks[..index].iter().any(|earlier| earlier == fallback) {
                return Err(Rejection::DuplicateEntry { field: FIELD_FALLBACKS });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolAccountSelection {
    pub tool: AccountToolKind,
    pub selection: AccountSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireRemoteRepositoryKey")]
pub struct RemoteRepositoryKey {
    host: String,
    owner: String,
    repo: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireRemoteRepositoryKey {
    host: String,
    owner: String,
    repo: String,
}

impl TryFrom<WireRemoteRepositoryKey> for RemoteRepositoryKey {
    type Error = Rejection;

    fn try_from(wire: WireRemoteRepositoryKey) -> Result<Self> {
        let host = normalized_host(&wire.host)?;
        let owner_segments: Vec<&str> = wire.owner.split(REMOTE_KEY_SEPARATOR).collect();
        if owner_segments.len() + 1 > MAX_PATH_SEGMENTS {
            return Err(Rejection::RemoteUrlMissingRepository);
        }
        for segment in &owner_segments {
            validate_path_segment(segment)?;
        }
        validate_path_segment(&wire.repo)?;
        if host != wire.host
            || normalized_segment(&wire.owner) != wire.owner
            || normalized_segment(&wire.repo) != wire.repo
        {
            return Err(Rejection::RemoteUrlInvalidSegment);
        }
        Ok(Self { host, owner: wire.owner, repo: wire.repo })
    }
}

impl RemoteRepositoryKey {
    pub fn parse(remote_url: &str) -> Result<Self> {
        let trimmed = remote_url.trim();
        if trimmed.len() > MAX_REMOTE_URL_BYTES {
            return Err(Rejection::RemoteUrlTooLarge);
        }
        if trimmed.is_empty()
            || trimmed
                .bytes()
                .any(|byte| !byte.is_ascii_graphic() || FORBIDDEN_URL_BYTES.contains(&byte))
        {
            return Err(Rejection::RemoteUrlInvalidSegment);
        }
        let (authority, path) = split_authority_and_path(trimmed)?;
        let host = canonical_forge_host(&normalized_host(authority)?).to_owned();
        let (owner, repo) = split_owner_and_repo(path)?;
        Ok(Self { host, owner, repo })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    pub fn as_key(&self) -> String {
        let separator = REMOTE_KEY_SEPARATOR;
        format!("{}{separator}{}{separator}{}", self.host, self.owner, self.repo)
    }
}

impl std::fmt::Display for RemoteRepositoryKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.as_key())
    }
}

fn split_authority_and_path(value: &str) -> Result<(&str, &str)> {
    match value.split_once(SCHEME_SEPARATOR) {
        Some((scheme, rest)) => {
            if scheme != HTTPS_SCHEME && scheme != SSH_SCHEME {
                return Err(Rejection::RemoteUrlUnsupportedScheme);
            }
            rest.split_once(REMOTE_KEY_SEPARATOR).ok_or(Rejection::RemoteUrlMissingRepository)
        }
        None => value.split_once(PORT_SEPARATOR).ok_or(Rejection::RemoteUrlUnsupportedScheme),
    }
}

pub fn canonical_forge_host(host: &str) -> &str {
    match SSH_OVER_HTTPS_HOSTS.iter().find(|(alias, _)| host.eq_ignore_ascii_case(alias)) {
        Some((_, canonical)) => canonical,
        None => host,
    }
}

fn normalized_host(authority: &str) -> Result<String> {
    let without_userinfo = match authority.rsplit_once(USERINFO_SEPARATOR) {
        Some((userinfo, host)) => {
            if userinfo.contains(USERINFO_SEPARATOR) {
                return Err(Rejection::RemoteUrlMissingHost);
            }
            host
        }
        None => authority,
    };
    let without_port = match without_userinfo.split_once(PORT_SEPARATOR) {
        Some((host, port)) => {
            if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(Rejection::RemoteUrlMissingHost);
            }
            host
        }
        None => without_userinfo,
    };
    let host = without_port.to_ascii_lowercase();
    let shaped = host.bytes().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || HOST_EXTRA_BYTES.contains(&byte)
    });
    let edges_rejected = host.starts_with(HOST_LABEL_SEPARATOR)
        || host.ends_with(HOST_LABEL_SEPARATOR)
        || host.starts_with(HOST_DASH)
        || host.ends_with(HOST_DASH)
        || host.contains(HOST_REPEATED_SEPARATOR);
    if host.is_empty() || host.len() > MAX_HOST_BYTES || !shaped || edges_rejected {
        return Err(Rejection::RemoteUrlMissingHost);
    }
    Ok(host)
}

fn validate_path_segment(segment: &str) -> Result<()> {
    let shaped = segment
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || SEGMENT_EXTRA_BYTES.contains(&byte));
    if segment.is_empty()
        || segment.len() > MAX_PATH_SEGMENT_BYTES
        || segment == DOT_SEGMENT
        || segment == DOT_DOT_SEGMENT
        || !shaped
    {
        return Err(Rejection::RemoteUrlInvalidSegment);
    }
    Ok(())
}

fn strip_git_suffix(value: &str) -> &str {
    let split_at = value.len().saturating_sub(GIT_SUFFIX.len());
    if value.is_char_boundary(split_at) && value[split_at..].eq_ignore_ascii_case(GIT_SUFFIX) {
        &value[..split_at]
    } else {
        value
    }
}

fn split_owner_and_repo(path: &str) -> Result<(String, String)> {
    let trimmed = path.trim_matches(REMOTE_KEY_SEPARATOR);
    let stripped = strip_git_suffix(trimmed);
    let segments: Vec<&str> = stripped.split(REMOTE_KEY_SEPARATOR).collect();
    if segments.len() < MIN_PATH_SEGMENTS || segments.len() > MAX_PATH_SEGMENTS {
        return Err(Rejection::RemoteUrlMissingRepository);
    }
    for segment in &segments {
        validate_path_segment(segment)?;
    }
    let Some((repo, owner_segments)) = segments.split_last() else {
        return Err(Rejection::RemoteUrlMissingRepository);
    };
    let owner = owner_segments.join(&REMOTE_KEY_SEPARATOR.to_string());
    Ok((normalized_segment(&owner), normalized_segment(repo)))
}

fn normalized_segment(segment: &str) -> String {
    segment.to_ascii_lowercase()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryAccountOverride {
    pub repository: RemoteRepositoryKey,
    pub tool: AccountToolKind,
    pub selection: AccountSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireAccountRegistry")]
pub struct AccountRegistry {
    schema_version: u16,
    accounts: Vec<AccountProfile>,
    global_selections: Vec<ToolAccountSelection>,
    repository_overrides: Vec<RepositoryAccountOverride>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAccountRegistry {
    schema_version: u16,
    accounts: Vec<WireAccountProfile>,
    global_selections: Vec<ToolAccountSelection>,
    repository_overrides: Vec<RepositoryAccountOverride>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAccountProfile {
    id: AccountId,
    tool: AccountToolKind,
    label: String,
    credential: AccountCredentialReference,
    enabled: bool,
    concurrency_cap: Option<usize>,
    #[serde(default)]
    automatic_use: bool,
    #[serde(default)]
    key_account_use: KeyAccountUse,
    #[serde(default)]
    run_limit: Option<u64>,
    created_at_unix_seconds: i64,
    updated_at_unix_seconds: i64,
}

impl WireAccountProfile {
    fn into_profile(self, schema_version: u16) -> Result<AccountProfile> {
        let concurrency_cap = match (schema_version, self.concurrency_cap) {
            (LEGACY_ACCOUNT_REGISTRY_SCHEMA_VERSION, None) => DEFAULT_ACCOUNT_CONCURRENCY_CAP,
            (ACCOUNT_REGISTRY_SCHEMA_VERSION, Some(cap)) => cap,
            _ => return Err(Rejection::InvalidConcurrencyCap { field: FIELD_CONCURRENCY_CAP }),
        };
        let key_account_use = if self.key_account_use.is_unasked() && self.automatic_use {
            KeyAccountUse::WhenNeeded
        } else {
            self.key_account_use
        };
        Ok(AccountProfile {
            id: self.id,
            tool: self.tool,
            label: self.label,
            credential: self.credential,
            enabled: self.enabled,
            concurrency_cap,
            key_account_use,
            run_limit: self.run_limit,
            created_at_unix_seconds: self.created_at_unix_seconds,
            updated_at_unix_seconds: self.updated_at_unix_seconds,
        })
    }
}

impl TryFrom<WireAccountRegistry> for AccountRegistry {
    type Error = Rejection;

    fn try_from(wire: WireAccountRegistry) -> Result<Self> {
        if wire.schema_version != LEGACY_ACCOUNT_REGISTRY_SCHEMA_VERSION
            && wire.schema_version != ACCOUNT_REGISTRY_SCHEMA_VERSION
        {
            return Err(Rejection::UnsupportedSchemaVersion {
                found: wire.schema_version,
                expected: ACCOUNT_REGISTRY_SCHEMA_VERSION,
            });
        }
        let accounts = wire
            .accounts
            .into_iter()
            .map(|account| account.into_profile(wire.schema_version))
            .collect::<Result<Vec<_>>>()?;
        let registry = Self {
            schema_version: ACCOUNT_REGISTRY_SCHEMA_VERSION,
            accounts,
            global_selections: wire.global_selections,
            repository_overrides: wire.repository_overrides,
        };
        registry.validate()?;
        Ok(registry)
    }
}

impl Default for AccountRegistry {
    fn default() -> Self {
        Self::empty()
    }
}

impl AccountRegistry {
    pub fn empty() -> Self {
        Self {
            schema_version: ACCOUNT_REGISTRY_SCHEMA_VERSION,
            accounts: Vec::new(),
            global_selections: Vec::new(),
            repository_overrides: Vec::new(),
        }
    }

    pub fn new(
        accounts: Vec<AccountProfile>,
        global_selections: Vec<ToolAccountSelection>,
        repository_overrides: Vec<RepositoryAccountOverride>,
    ) -> Result<Self> {
        let registry = Self {
            schema_version: ACCOUNT_REGISTRY_SCHEMA_VERSION,
            accounts,
            global_selections,
            repository_overrides,
        };
        registry.validate()?;
        Ok(registry)
    }

    pub fn schema_version(&self) -> u16 {
        self.schema_version
    }

    pub fn accounts(&self) -> &[AccountProfile] {
        &self.accounts
    }

    pub fn global_selections(&self) -> &[ToolAccountSelection] {
        &self.global_selections
    }

    pub fn repository_overrides(&self) -> &[RepositoryAccountOverride] {
        &self.repository_overrides
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != ACCOUNT_REGISTRY_SCHEMA_VERSION {
            return Err(Rejection::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: ACCOUNT_REGISTRY_SCHEMA_VERSION,
            });
        }
        validate_accounts(&self.accounts)?;
        validate_global_selections(&self.accounts, &self.global_selections)?;
        validate_repository_overrides(&self.accounts, &self.repository_overrides)?;
        validate_encoded_budget(self)
    }

    pub fn effective_selection(
        &self,
        tool: AccountToolKind,
        repository: Option<&RemoteRepositoryKey>,
    ) -> Option<&AccountSelection> {
        let override_selection = repository.and_then(|key| {
            self.repository_overrides
                .iter()
                .find(|entry| entry.tool == tool && &entry.repository == key)
                .map(|entry| &entry.selection)
        });
        match override_selection {
            Some(selection) => Some(selection),
            None => self
                .global_selections
                .iter()
                .find(|entry| entry.tool == tool)
                .map(|entry| &entry.selection),
        }
    }

    pub fn resolve(
        &self,
        tool: AccountToolKind,
        repository: Option<&RemoteRepositoryKey>,
    ) -> Result<Vec<&AccountProfile>> {
        let Some(selection) = self.effective_selection(tool, repository) else {
            return Ok(Vec::new());
        };
        let mut resolved = Vec::new();
        for account_id in selection.ordered_accounts() {
            let profile = find_account(&self.accounts, account_id, FIELD_ACCOUNTS)?;
            if profile.enabled {
                resolved.push(profile);
            }
        }
        Ok(resolved)
    }
}

fn find_account<'registry>(
    accounts: &'registry [AccountProfile],
    account_id: &AccountId,
    field: &'static str,
) -> Result<&'registry AccountProfile> {
    accounts
        .iter()
        .find(|account| &account.id == account_id)
        .ok_or_else(|| Rejection::UnknownAccount { field, account: account_id.as_str().to_owned() })
}

fn validate_accounts(accounts: &[AccountProfile]) -> Result<()> {
    if accounts.len() > MAX_ACCOUNTS {
        return Err(Rejection::TooManyEntries {
            field: FIELD_ACCOUNTS,
            count: accounts.len(),
            max: MAX_ACCOUNTS,
        });
    }
    for (index, account) in accounts.iter().enumerate() {
        account.validate()?;
        if accounts[..index].iter().any(|earlier| earlier.id == account.id) {
            return Err(Rejection::DuplicateEntry { field: FIELD_ACCOUNTS });
        }
    }
    Ok(())
}

fn validate_selection(
    accounts: &[AccountProfile],
    tool: AccountToolKind,
    selection: &AccountSelection,
    field: &'static str,
) -> Result<()> {
    selection.validate()?;
    for account_id in selection.ordered_accounts() {
        if find_account(accounts, account_id, field)?.tool != tool {
            return Err(Rejection::ToolMismatch { field });
        }
    }
    Ok(())
}

fn validate_global_selections(
    accounts: &[AccountProfile],
    selections: &[ToolAccountSelection],
) -> Result<()> {
    if selections.len() > MAX_TOOL_SELECTIONS {
        return Err(Rejection::TooManyEntries {
            field: FIELD_GLOBAL_SELECTIONS,
            count: selections.len(),
            max: MAX_TOOL_SELECTIONS,
        });
    }
    for (index, entry) in selections.iter().enumerate() {
        validate_selection(accounts, entry.tool, &entry.selection, FIELD_GLOBAL_SELECTIONS)?;
        if selections[..index].iter().any(|earlier| earlier.tool == entry.tool) {
            return Err(Rejection::DuplicateEntry { field: FIELD_GLOBAL_SELECTIONS });
        }
    }
    Ok(())
}

// Static per-field caps alone admit a registry whose encoding
// exceeds the store's persisted budget; this closes that gap directly.
fn validate_encoded_budget(registry: &AccountRegistry) -> Result<()> {
    let encoded = serde_json::to_vec(registry).map_err(|_| Rejection::EncodingUnavailable)?;
    if encoded.len() > MAX_ENCODED_REGISTRY_BYTES {
        return Err(Rejection::EncodedTooLarge {
            encoded_bytes: encoded.len(),
            max: MAX_ENCODED_REGISTRY_BYTES,
        });
    }
    Ok(())
}

fn validate_repository_overrides(
    accounts: &[AccountProfile],
    overrides: &[RepositoryAccountOverride],
) -> Result<()> {
    if overrides.len() > MAX_REPOSITORY_OVERRIDES {
        return Err(Rejection::TooManyEntries {
            field: FIELD_REPOSITORY_OVERRIDES,
            count: overrides.len(),
            max: MAX_REPOSITORY_OVERRIDES,
        });
    }
    for (index, entry) in overrides.iter().enumerate() {
        validate_selection(accounts, entry.tool, &entry.selection, FIELD_REPOSITORY_OVERRIDES)?;
        if overrides[..index]
            .iter()
            .any(|earlier| earlier.tool == entry.tool && earlier.repository == entry.repository)
        {
            return Err(Rejection::DuplicateEntry { field: FIELD_REPOSITORY_OVERRIDES });
        }
    }
    Ok(())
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
