use std::fmt::Display;

use redb::{Database, ReadableTable, ReadableTableMetadata, TableHandle};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderDeployment, ProviderKind, ProviderOAuthGrant, ProviderProfile, ProviderTokenKind,
};
use url::Url;

use crate::schema::PROVIDER_PROFILES_TABLE;

pub const PROVIDER_PROFILE_ENCODING_VERSION: u8 = 2;
pub const PROVIDER_PROFILE_LEGACY_ENCODING_VERSION: u8 = 1;
pub const PROVIDER_PROFILE_MAX_SCOPES: usize = 16;
pub const PROVIDER_PROFILE_LIMIT: u64 = 16;
pub const PROVIDER_PROFILE_BUDGET_BYTES: usize = 256 * 1024;
const MAX_ORIGIN_BYTES: usize = 512;
const MAX_IDENTITY_BYTES: usize = 1024;
const MAX_LABEL_BYTES: usize = 255;
const CERT_BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const CERT_END: &str = "-----END CERTIFICATE-----";

pub struct ProviderProfileFailure {
    pub connection_id: String,
    pub error: Error,
}

pub struct ProviderProfileLoad {
    pub profiles: Vec<ProviderProfile>,
    pub unavailable: Vec<ProviderProfileFailure>,
}

pub fn validate_provider_profile(profile: &ProviderProfile) -> Result<()> {
    let account = &profile.account;
    let api = canonical_origin(&account.api_origin, false)?;
    canonical_origin(&account.web_origin, false)?;
    if let Some(proxy) = &profile.proxy {
        canonical_origin(proxy, true)?;
    }
    if account.account_id.is_empty()
        || account.account_id.len() > MAX_LABEL_BYTES
        || !account.account_id.bytes().all(|byte| byte.is_ascii_digit())
        || account.account_id.parse::<u64>().is_err()
    {
        return Err(invalid("provider profile account identity is invalid"));
    }
    let kind = match account.kind {
        ProviderKind::GitHub => "github",
        ProviderKind::GitLab => "gitlab",
    };
    if account.connection_id != format!("{kind}|{api}|{}", account.account_id) {
        return Err(invalid("provider profile identity does not match its origin and account"));
    }
    validate_label(&account.login)?;
    if let Some(version) = &account.server_version {
        validate_label(version)?;
    }
    if let Some(pem) = &profile.trusted_root_pem {
        validate_certificates(pem)?;
    }
    if let Some(record) = &profile.oauth {
        validate_grant_record(record)?;
        let (expected_api, expected_web, grant) = match account.kind {
            ProviderKind::GitHub => (
                "https://api.github.com:443",
                "https://github.com:443",
                ProviderOAuthGrant::DeviceCode,
            ),
            ProviderKind::GitLab => (
                "https://gitlab.com:443/api/v4",
                "https://gitlab.com:443",
                ProviderOAuthGrant::AuthorizationCodePkce,
            ),
        };
        if profile.token_kind != ProviderTokenKind::OAuth
            || account.deployment != ProviderDeployment::Cloud
            || api != canonical_origin(expected_api, false)?
            || canonical_origin(&account.web_origin, false)?
                != canonical_origin(expected_web, false)?
            || record.grant != grant
        {
            return Err(invalid(
                "provider OAuth profile does not match its cloud origin, authentication or grant",
            ));
        }
    }
    Ok(())
}

fn validate_grant_record(record: &shared_types::provider::ProviderOAuthGrantRecord) -> Result<()> {
    if record.grant == ProviderOAuthGrant::None {
        return Err(invalid("provider profile records an OAuth grant without a grant kind"));
    }
    validate_label(&record.client_id)?;
    if record.client_id.chars().any(|character| !character.is_ascii_graphic()) {
        return Err(invalid("provider profile OAuth client identifier is invalid"));
    }
    if record.scopes.is_empty() || record.scopes.len() > PROVIDER_PROFILE_MAX_SCOPES {
        return Err(invalid("provider profile OAuth scope set is invalid"));
    }
    for scope in &record.scopes {
        validate_label(scope)?;
        if scope.chars().any(|character| !character.is_ascii_graphic()) {
            return Err(invalid("provider profile OAuth scope is invalid"));
        }
    }
    if record.expires_at.is_some_and(|expiry| expiry <= 0) {
        return Err(invalid("provider profile OAuth expiry is invalid"));
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<()> {
    if label.is_empty() || label.len() > MAX_LABEL_BYTES || label.chars().any(char::is_control) {
        return Err(invalid("provider profile label is invalid"));
    }
    Ok(())
}

fn canonical_origin(raw: &str, proxy: bool) -> Result<String> {
    if raw.is_empty() || raw.len() > MAX_ORIGIN_BYTES || raw.chars().any(char::is_control) {
        return Err(invalid("provider profile origin is invalid"));
    }
    let url = Url::parse(raw).map_err(|_| invalid("provider profile origin is invalid"))?;
    if (url.scheme() != "https" && !(proxy && url.scheme() == "http"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (proxy && url.path() != "/")
    {
        return Err(invalid("provider profile origins must not contain credentials or query data"));
    }
    let host = url.host_str().ok_or_else(|| invalid("provider profile host is missing"))?;
    let port =
        url.port_or_known_default().ok_or_else(|| invalid("provider profile port is missing"))?;
    let path = url.path().trim_end_matches('/');
    if path.contains('%') || path.split('/').skip(1).any(|part| part.is_empty()) {
        return Err(invalid("provider profile base path is invalid"));
    }
    let canonical = format!("{}://{host}:{port}{path}", url.scheme());
    if !proxy && canonical != raw {
        return Err(invalid("provider profile origin must be canonical"));
    }
    Ok(canonical)
}

fn validate_certificates(mut pem: &str) -> Result<()> {
    if pem.len() > PROVIDER_PROFILE_BUDGET_BYTES {
        return Err(invalid("provider profile certificate exceeds its size limit"));
    }
    let mut count = 0;
    while !pem.trim().is_empty() {
        let rest = pem
            .trim_start()
            .strip_prefix(CERT_BEGIN)
            .ok_or_else(|| invalid("provider profile trust data must contain only certificates"))?;
        let (body, rest) = rest
            .split_once(CERT_END)
            .ok_or_else(|| invalid("provider profile certificate is incomplete"))?;
        if body.trim().is_empty()
            || !body.bytes().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || byte.is_ascii_whitespace()
                    || matches!(byte, b'+' | b'/' | b'=')
            })
        {
            return Err(invalid("provider profile certificate encoding is invalid"));
        }
        count += 1;
        pem = rest;
    }
    if count == 0 {
        return Err(invalid("provider profile certificate is empty"));
    }
    Ok(())
}

fn encode_profile(profile: &ProviderProfile) -> Result<Vec<u8>> {
    validate_provider_profile(profile)?;
    let body = serde_json::to_vec(profile).map_err(profile_error("encode"))?;
    if body.len() + 1 > PROVIDER_PROFILE_BUDGET_BYTES {
        return Err(invalid("provider profile exceeds its size limit"));
    }
    let mut value = vec![PROVIDER_PROFILE_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

pub fn preflight_provider_profile(database: &Database, profile: &ProviderProfile) -> Result<()> {
    let _encoded = encode_profile(profile)?;
    let transaction = database.begin_read().map_err(profile_error("begin_read"))?;
    let table =
        transaction.open_table(PROVIDER_PROFILES_TABLE).map_err(profile_error("open_table"))?;
    if table.get(profile.account.connection_id.as_str()).map_err(profile_error("get"))?.is_none()
        && table.len().map_err(profile_error("len"))? >= PROVIDER_PROFILE_LIMIT
    {
        return Err(invalid("provider profile limit reached"));
    }
    Ok(())
}

pub fn put_provider_profile(database: &Database, profile: &ProviderProfile) -> Result<()> {
    let value = encode_profile(profile)?;
    let transaction = database.begin_write().map_err(profile_error("begin_write"))?;
    {
        let mut table =
            transaction.open_table(PROVIDER_PROFILES_TABLE).map_err(profile_error("open_table"))?;
        if table
            .get(profile.account.connection_id.as_str())
            .map_err(profile_error("get"))?
            .is_none()
            && table.len().map_err(profile_error("len"))? >= PROVIDER_PROFILE_LIMIT
        {
            return Err(invalid("provider profile limit reached"));
        }
        table
            .insert(profile.account.connection_id.as_str(), value.as_slice())
            .map_err(profile_error("insert"))?;
    }
    transaction.commit().map_err(profile_error("commit"))
}

pub fn get_provider_profile(database: &Database, id: &str) -> Result<Option<ProviderProfile>> {
    validate_key(id)?;
    let transaction = database.begin_read().map_err(profile_error("begin_read"))?;
    let table =
        transaction.open_table(PROVIDER_PROFILES_TABLE).map_err(profile_error("open_table"))?;
    let profile = table
        .get(id)
        .map_err(profile_error("get"))?
        .map(|value| decode_profile(id, value.value()))
        .transpose();
    profile
}

pub fn list_provider_profiles(database: &Database) -> Result<ProviderProfileLoad> {
    let transaction = database.begin_read().map_err(profile_error("begin_read"))?;
    let table =
        transaction.open_table(PROVIDER_PROFILES_TABLE).map_err(profile_error("open_table"))?;
    if table.len().map_err(profile_error("len"))? > PROVIDER_PROFILE_LIMIT {
        return Err(invalid("provider profile table exceeds its row limit"));
    }
    let mut result = ProviderProfileLoad { profiles: Vec::new(), unavailable: Vec::new() };
    for entry in table.iter().map_err(profile_error("iter"))? {
        let (id, value) = entry.map_err(profile_error("read"))?;
        match decode_profile(id.value(), value.value()) {
            Ok(profile) => result.profiles.push(profile),
            Err(error) => result
                .unavailable
                .push(ProviderProfileFailure { connection_id: id.value().to_owned(), error }),
        }
    }
    Ok(result)
}

pub fn remove_provider_profile(database: &Database, id: &str) -> Result<()> {
    validate_key(id)?;
    let transaction = database.begin_write().map_err(profile_error("begin_write"))?;
    {
        let mut table =
            transaction.open_table(PROVIDER_PROFILES_TABLE).map_err(profile_error("open_table"))?;
        if table.remove(id).map_err(profile_error("remove"))?.is_none() {
            return Err(invalid("provider profile does not exist"));
        }
    }
    transaction.commit().map_err(profile_error("commit"))
}

fn decode_profile(id: &str, value: &[u8]) -> Result<ProviderProfile> {
    validate_key(id)?;
    let supported = matches!(
        value.first(),
        Some(&PROVIDER_PROFILE_ENCODING_VERSION) | Some(&PROVIDER_PROFILE_LEGACY_ENCODING_VERSION)
    );
    if value.len() > PROVIDER_PROFILE_BUDGET_BYTES || !supported {
        return Err(invalid("provider profile has an unsupported encoding or size"));
    }
    let profile: ProviderProfile = serde_json::from_slice(&value[1..])
        .map_err(|_| invalid("provider profile metadata is corrupt"))?;
    if value.first() == Some(&PROVIDER_PROFILE_LEGACY_ENCODING_VERSION) && profile.oauth.is_some() {
        return Err(invalid("provider profile version 1 cannot carry an OAuth grant"));
    }
    validate_provider_profile(&profile)?;
    if profile.account.connection_id != id {
        return Err(invalid("provider profile key does not match its identity"));
    }
    Ok(profile)
}

fn validate_key(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > MAX_IDENTITY_BYTES || id.chars().any(char::is_control) {
        return Err(invalid("provider profile key is invalid"));
    }
    Ok(())
}

fn invalid(detail: &str) -> Error {
    Error::Store {
        operation: "provider_profile_validation",
        table: PROVIDER_PROFILES_TABLE.name().to_owned(),
        detail: detail.to_owned(),
    }
}

fn profile_error<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: PROVIDER_PROFILES_TABLE.name().to_owned(),
        detail: error.to_string(),
    }
}
