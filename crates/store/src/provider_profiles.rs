use crate::error::store_err;
use crate::error::store_failure;

use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderDeployment, ProviderKind, ProviderOAuthGrant, ProviderProfile, ProviderTokenKind,
};
use url::Url;

use crate::sql::durable_records;
use crate::sql::error::write_transaction;
use crate::sql::tables::DURABLE_PROVIDER_PROFILES_TABLE;
use crate::SqlStore;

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
const PUT_OPERATION: &str = "put_provider_profile";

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
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile account identity is invalid",
        ));
    }
    let kind = match account.kind {
        ProviderKind::GitHub => "github",
        ProviderKind::GitLab => "gitlab",
    };
    if account.connection_id != format!("{kind}|{api}|{}", account.account_id) {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile identity does not match its origin and account",
        ));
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
            return Err(store_failure(
                "provider_profile_validation",
                DURABLE_PROVIDER_PROFILES_TABLE,
                "provider OAuth profile does not match its cloud origin, authentication or grant",
            ));
        }
    }
    Ok(())
}

fn validate_grant_record(record: &shared_types::provider::ProviderOAuthGrantRecord) -> Result<()> {
    if record.grant == ProviderOAuthGrant::None {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile records an OAuth grant without a grant kind",
        ));
    }
    validate_label(&record.client_id)?;
    if record.client_id.chars().any(|character| !character.is_ascii_graphic()) {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile OAuth client identifier is invalid",
        ));
    }
    if record.scopes.is_empty() || record.scopes.len() > PROVIDER_PROFILE_MAX_SCOPES {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile OAuth scope set is invalid",
        ));
    }
    for scope in &record.scopes {
        validate_label(scope)?;
        if scope.chars().any(|character| !character.is_ascii_graphic()) {
            return Err(store_failure(
                "provider_profile_validation",
                DURABLE_PROVIDER_PROFILES_TABLE,
                "provider profile OAuth scope is invalid",
            ));
        }
    }
    if record.expires_at.is_some_and(|expiry| expiry <= 0) {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile OAuth expiry is invalid",
        ));
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<()> {
    if label.is_empty() || label.len() > MAX_LABEL_BYTES || label.chars().any(char::is_control) {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile label is invalid",
        ));
    }
    Ok(())
}

fn canonical_origin(raw: &str, proxy: bool) -> Result<String> {
    if raw.is_empty() || raw.len() > MAX_ORIGIN_BYTES || raw.chars().any(char::is_control) {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile origin is invalid",
        ));
    }
    let url = Url::parse(raw).map_err(|_| {
        store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile origin is invalid",
        )
    })?;
    if (url.scheme() != "https" && !(proxy && url.scheme() == "http"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (proxy && url.path() != "/")
    {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile origins must not contain credentials or query data",
        ));
    }
    let host = url.host_str().ok_or_else(|| {
        store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile host is missing",
        )
    })?;
    let port = url.port_or_known_default().ok_or_else(|| {
        store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile port is missing",
        )
    })?;
    let path = url.path().trim_end_matches('/');
    if path.contains('%') || path.split('/').skip(1).any(|part| part.is_empty()) {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile base path is invalid",
        ));
    }
    let canonical = format!("{}://{host}:{port}{path}", url.scheme());
    if !proxy && canonical != raw {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile origin must be canonical",
        ));
    }
    Ok(canonical)
}

fn validate_certificates(mut pem: &str) -> Result<()> {
    if pem.len() > PROVIDER_PROFILE_BUDGET_BYTES {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile certificate exceeds its size limit",
        ));
    }
    let mut count = 0;
    while !pem.trim().is_empty() {
        let rest = pem.trim_start().strip_prefix(CERT_BEGIN).ok_or_else(|| {
            store_failure(
                "provider_profile_validation",
                DURABLE_PROVIDER_PROFILES_TABLE,
                "provider profile trust data must contain only certificates",
            )
        })?;
        let (body, rest) = rest.split_once(CERT_END).ok_or_else(|| {
            store_failure(
                "provider_profile_validation",
                DURABLE_PROVIDER_PROFILES_TABLE,
                "provider profile certificate is incomplete",
            )
        })?;
        if body.trim().is_empty()
            || !body.bytes().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || byte.is_ascii_whitespace()
                    || matches!(byte, b'+' | b'/' | b'=')
            })
        {
            return Err(store_failure(
                "provider_profile_validation",
                DURABLE_PROVIDER_PROFILES_TABLE,
                "provider profile certificate encoding is invalid",
            ));
        }
        count += 1;
        pem = rest;
    }
    if count == 0 {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile certificate is empty",
        ));
    }
    Ok(())
}

fn encode_profile(profile: &ProviderProfile) -> Result<Vec<u8>> {
    validate_provider_profile(profile)?;
    let body = serde_json::to_vec(profile)
        .map_err(store_err("encode", DURABLE_PROVIDER_PROFILES_TABLE))?;
    if body.len() + 1 > PROVIDER_PROFILE_BUDGET_BYTES {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile exceeds its size limit",
        ));
    }
    let mut value = vec![PROVIDER_PROFILE_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

pub fn preflight_provider_profile(store: &SqlStore, profile: &ProviderProfile) -> Result<()> {
    let _encoded = encode_profile(profile)?;
    let id = profile.account.connection_id.clone();
    store.call_blocking(move |connection| {
        let exists =
            durable_records::get(connection, DURABLE_PROVIDER_PROFILES_TABLE, &id)?.is_some();
        let population = durable_records::count(connection, DURABLE_PROVIDER_PROFILES_TABLE)?;
        if !exists && population >= PROVIDER_PROFILE_LIMIT {
            return Err(store_failure(
                "provider_profile_validation",
                DURABLE_PROVIDER_PROFILES_TABLE,
                "provider profile limit reached",
            ));
        }
        Ok(())
    })
}

pub fn put_provider_profile(store: &SqlStore, profile: &ProviderProfile) -> Result<()> {
    let value = encode_profile(profile)?;
    let id = profile.account.connection_id.clone();
    store.call_blocking(move |connection| {
        write_transaction(
            connection,
            PUT_OPERATION,
            DURABLE_PROVIDER_PROFILES_TABLE,
            |connection| {
                let exists =
                    durable_records::get(connection, DURABLE_PROVIDER_PROFILES_TABLE, &id)?
                        .is_some();
                let population =
                    durable_records::count(connection, DURABLE_PROVIDER_PROFILES_TABLE)?;
                if !exists && population >= PROVIDER_PROFILE_LIMIT {
                    return Err(store_failure(
                        "provider_profile_validation",
                        DURABLE_PROVIDER_PROFILES_TABLE,
                        "provider profile limit reached",
                    ));
                }
                durable_records::put(connection, DURABLE_PROVIDER_PROFILES_TABLE, &id, &value)
            },
        )
    })
}

pub fn get_provider_profile(store: &SqlStore, id: &str) -> Result<Option<ProviderProfile>> {
    validate_key(id)?;
    let id = id.to_owned();
    let value = store.call_blocking({
        let id = id.clone();
        move |connection| durable_records::get(connection, DURABLE_PROVIDER_PROFILES_TABLE, &id)
    })?;
    value.map(|value| decode_profile(&id, &value)).transpose()
}

pub fn list_provider_profiles(store: &SqlStore) -> Result<ProviderProfileLoad> {
    let rows = store.call_blocking(|connection| {
        durable_records::list(connection, DURABLE_PROVIDER_PROFILES_TABLE)
    })?;
    if rows.len() as u64 > PROVIDER_PROFILE_LIMIT {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile table exceeds its row limit",
        ));
    }
    let mut result = ProviderProfileLoad { profiles: Vec::new(), unavailable: Vec::new() };
    for row in rows {
        match decode_profile(&row.record_key, &row.payload) {
            Ok(profile) => result.profiles.push(profile),
            Err(error) => result
                .unavailable
                .push(ProviderProfileFailure { connection_id: row.record_key, error }),
        }
    }
    Ok(result)
}

pub fn remove_provider_profile(store: &SqlStore, id: &str) -> Result<()> {
    validate_key(id)?;
    let id = id.to_owned();
    store.call_blocking(move |connection| {
        if !durable_records::remove(connection, DURABLE_PROVIDER_PROFILES_TABLE, &id)? {
            return Err(store_failure(
                "provider_profile_validation",
                DURABLE_PROVIDER_PROFILES_TABLE,
                "provider profile does not exist",
            ));
        }
        Ok(())
    })
}

pub(crate) fn decode_profile(id: &str, value: &[u8]) -> Result<ProviderProfile> {
    validate_key(id)?;
    let supported = matches!(
        value.first(),
        Some(&PROVIDER_PROFILE_ENCODING_VERSION) | Some(&PROVIDER_PROFILE_LEGACY_ENCODING_VERSION)
    );
    if value.len() > PROVIDER_PROFILE_BUDGET_BYTES || !supported {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile has an unsupported encoding or size",
        ));
    }
    let profile: ProviderProfile = serde_json::from_slice(&value[1..]).map_err(|_| {
        store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile metadata is corrupt",
        )
    })?;
    if value.first() == Some(&PROVIDER_PROFILE_LEGACY_ENCODING_VERSION) && profile.oauth.is_some() {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile version 1 cannot carry an OAuth grant",
        ));
    }
    validate_provider_profile(&profile)?;
    if profile.account.connection_id != id {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile key does not match its identity",
        ));
    }
    Ok(profile)
}

fn validate_key(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > MAX_IDENTITY_BYTES || id.chars().any(char::is_control) {
        return Err(store_failure(
            "provider_profile_validation",
            DURABLE_PROVIDER_PROFILES_TABLE,
            "provider profile key is invalid",
        ));
    }
    Ok(())
}
