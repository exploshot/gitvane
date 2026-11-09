use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderDeployment, ProviderKind, ProviderOAuthGrant, ProviderProfile, ProviderTokenKind,
};
use url::Url;

use crate::SqlStore;
use crate::engine::{
    PROVIDER_PROFILE_GENERATION, PROVIDER_PROFILES, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::error::{store_err, store_failure};

pub const PROVIDER_PROFILE_ENCODING_VERSION: u8 = 2;
pub const PROVIDER_PROFILE_LEGACY_ENCODING_VERSION: u8 = 1;
pub const PROVIDER_PROFILE_MAX_SCOPES: usize = 16;
pub const PROVIDER_PROFILE_LIMIT: u64 = 16;
pub const PROVIDER_PROFILE_BUDGET_BYTES: usize = 256 * 1024;
const PROFILE_SUBJECT: &str = PROVIDER_PROFILES.name();
const MAX_ORIGIN_BYTES: usize = 512;
const MAX_IDENTITY_BYTES: usize = 1024;
const MAX_LABEL_BYTES: usize = 255;
const CERT_BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const CERT_END: &str = "-----END CERTIFICATE-----";

const VALIDATION_OPERATION: &str = "provider_profile_validation";

#[derive(Debug, Serialize, Deserialize)]
pub struct StoredProviderProfile {
    pub connection_id: String,
    pub encoded: Vec<u8>,
}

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
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile account identity is invalid",
        ));
    }
    let kind = match account.kind {
        ProviderKind::GitHub => "github",
        ProviderKind::GitLab => "gitlab",
    };
    if account.connection_id != format!("{kind}|{api}|{}", account.account_id) {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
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
                VALIDATION_OPERATION,
                PROFILE_SUBJECT,
                "provider OAuth profile does not match its cloud origin, authentication or grant",
            ));
        }
    }
    Ok(())
}

fn validate_grant_record(record: &shared_types::provider::ProviderOAuthGrantRecord) -> Result<()> {
    if record.grant == ProviderOAuthGrant::None {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile records an OAuth grant without a grant kind",
        ));
    }
    validate_label(&record.client_id)?;
    if record.client_id.chars().any(|character| !character.is_ascii_graphic()) {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile OAuth client identifier is invalid",
        ));
    }
    if record.scopes.is_empty() || record.scopes.len() > PROVIDER_PROFILE_MAX_SCOPES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile OAuth scope set is invalid",
        ));
    }
    for scope in &record.scopes {
        validate_label(scope)?;
        if scope.chars().any(|character| !character.is_ascii_graphic()) {
            return Err(store_failure(
                VALIDATION_OPERATION,
                PROFILE_SUBJECT,
                "provider profile OAuth scope is invalid",
            ));
        }
    }
    if record.expires_at.is_some_and(|expiry| expiry <= 0) {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile OAuth expiry is invalid",
        ));
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<()> {
    if label.is_empty() || label.len() > MAX_LABEL_BYTES || label.chars().any(char::is_control) {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile label is invalid",
        ));
    }
    Ok(())
}

fn canonical_origin(raw: &str, proxy: bool) -> Result<String> {
    if raw.is_empty() || raw.len() > MAX_ORIGIN_BYTES || raw.chars().any(char::is_control) {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile origin is invalid",
        ));
    }
    let url = Url::parse(raw).map_err(|_| {
        store_failure(VALIDATION_OPERATION, PROFILE_SUBJECT, "provider profile origin is invalid")
    })?;
    if (url.scheme() != "https" && !(proxy && url.scheme() == "http"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (proxy && url.path() != "/")
    {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile origins must not contain credentials or query data",
        ));
    }
    let host = url.host_str().ok_or_else(|| {
        store_failure(VALIDATION_OPERATION, PROFILE_SUBJECT, "provider profile host is missing")
    })?;
    let port = url.port_or_known_default().ok_or_else(|| {
        store_failure(VALIDATION_OPERATION, PROFILE_SUBJECT, "provider profile port is missing")
    })?;
    let path = url.path().trim_end_matches('/');
    if path.contains('%') || path.split('/').skip(1).any(|part| part.is_empty()) {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile base path is invalid",
        ));
    }
    let canonical = format!("{}://{host}:{port}{path}", url.scheme());
    if !proxy && canonical != raw {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile origin must be canonical",
        ));
    }
    Ok(canonical)
}

fn validate_certificates(mut pem: &str) -> Result<()> {
    if pem.len() > PROVIDER_PROFILE_BUDGET_BYTES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile certificate exceeds its size limit",
        ));
    }
    let mut count = 0;
    while !pem.trim().is_empty() {
        let rest = pem.trim_start().strip_prefix(CERT_BEGIN).ok_or_else(|| {
            store_failure(
                VALIDATION_OPERATION,
                PROFILE_SUBJECT,
                "provider profile trust data must contain only certificates",
            )
        })?;
        let (body, rest) = rest.split_once(CERT_END).ok_or_else(|| {
            store_failure(
                VALIDATION_OPERATION,
                PROFILE_SUBJECT,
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
                VALIDATION_OPERATION,
                PROFILE_SUBJECT,
                "provider profile certificate encoding is invalid",
            ));
        }
        count += 1;
        pem = rest;
    }
    if count == 0 {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile certificate is empty",
        ));
    }
    Ok(())
}

fn encode_profile(profile: &ProviderProfile) -> Result<Vec<u8>> {
    validate_provider_profile(profile)?;
    let body = serde_json::to_vec(profile).map_err(store_err("encode", PROFILE_SUBJECT))?;
    if body.len() + 1 > PROVIDER_PROFILE_BUDGET_BYTES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile exceeds its size limit",
        ));
    }
    let mut value = vec![PROVIDER_PROFILE_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

fn profile_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn admitted_version(snapshot: &Snapshot, key: &RecordKey) -> Result<RecordVersion> {
    let version = snapshot.version(&PROVIDER_PROFILES, key)?;
    let population = snapshot.scan_prefix(&PROVIDER_PROFILES, &RecordKey::new())?.len() as u64;
    if version == RecordVersion::ABSENT && population >= PROVIDER_PROFILE_LIMIT {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile limit reached",
        ));
    }
    Ok(version)
}

pub fn preflight_provider_profile(store: &SqlStore, profile: &ProviderProfile) -> Result<()> {
    encode_profile(profile)?;
    admitted_version(&store.durable().snapshot()?, &profile_key(&profile.account.connection_id))?;
    Ok(())
}

pub fn put_provider_profile(store: &SqlStore, profile: &ProviderProfile) -> Result<()> {
    let encoded = encode_profile(profile)?;
    let connection_id = profile.account.connection_id.clone();
    let key = profile_key(&connection_id);
    let stored = StoredProviderProfile { connection_id, encoded };
    store.durable().commit_optimistic(|snapshot| {
        let version = admitted_version(snapshot, &key)?;
        let mut writes = WriteSet::new();
        if version == RecordVersion::ABSENT {
            let generation = snapshot.version(&PROVIDER_PROFILE_GENERATION, &RecordKey::new())?;
            writes.put_if(&PROVIDER_PROFILE_GENERATION, &RecordKey::new(), generation, &())?;
        }
        writes.put_if(&PROVIDER_PROFILES, &key, version, &stored)?;
        Ok((writes, ()))
    })
}

#[cfg(feature = "test-fixtures")]
pub fn put_raw_provider_profile_for_test(
    store: &SqlStore,
    connection_id: &str,
    encoded: &[u8],
) -> Result<()> {
    let mut writes = WriteSet::new();
    let stored = StoredProviderProfile {
        connection_id: connection_id.to_owned(),
        encoded: encoded.to_vec(),
    };
    writes.put(&PROVIDER_PROFILES, &profile_key(connection_id), &stored)?;
    store.durable_handle().commit(writes)
}

pub fn get_provider_profile(store: &SqlStore, id: &str) -> Result<Option<ProviderProfile>> {
    validate_key(id)?;
    store
        .durable()
        .get(&PROVIDER_PROFILES, &profile_key(id))?
        .map(|record| decode_profile(id, &record.value.encoded))
        .transpose()
}

pub fn list_provider_profiles(store: &SqlStore) -> Result<ProviderProfileLoad> {
    let rows = store.durable().scan(&PROVIDER_PROFILES)?;
    if rows.len() as u64 > PROVIDER_PROFILE_LIMIT {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile table exceeds its row limit",
        ));
    }
    let mut result = ProviderProfileLoad { profiles: Vec::new(), unavailable: Vec::new() };
    for (_, row) in rows {
        let stored = row.value;
        match decode_profile(&stored.connection_id, &stored.encoded) {
            Ok(profile) => result.profiles.push(profile),
            Err(error) => result
                .unavailable
                .push(ProviderProfileFailure { connection_id: stored.connection_id, error }),
        }
    }
    Ok(result)
}

pub fn remove_provider_profile(store: &SqlStore, id: &str) -> Result<()> {
    validate_key(id)?;
    if !store.durable().delete_if_present(&PROVIDER_PROFILES, &profile_key(id))? {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile does not exist",
        ));
    }
    Ok(())
}

pub(crate) fn decode_profile(id: &str, value: &[u8]) -> Result<ProviderProfile> {
    validate_key(id)?;
    let supported = matches!(
        value.first(),
        Some(&PROVIDER_PROFILE_ENCODING_VERSION) | Some(&PROVIDER_PROFILE_LEGACY_ENCODING_VERSION)
    );
    if value.len() > PROVIDER_PROFILE_BUDGET_BYTES || !supported {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile has an unsupported encoding or size",
        ));
    }
    let profile: ProviderProfile = serde_json::from_slice(&value[1..]).map_err(|_| {
        store_failure(VALIDATION_OPERATION, PROFILE_SUBJECT, "provider profile metadata is corrupt")
    })?;
    if value.first() == Some(&PROVIDER_PROFILE_LEGACY_ENCODING_VERSION) && profile.oauth.is_some() {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile version 1 cannot carry an OAuth grant",
        ));
    }
    validate_provider_profile(&profile)?;
    if profile.account.connection_id != id {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile key does not match its identity",
        ));
    }
    Ok(profile)
}

fn validate_key(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > MAX_IDENTITY_BYTES || id.chars().any(char::is_control) {
        return Err(store_failure(
            VALIDATION_OPERATION,
            PROFILE_SUBJECT,
            "provider profile key is invalid",
        ));
    }
    Ok(())
}
