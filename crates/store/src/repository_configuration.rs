use shared_errors::{Error, RepositoryConfigurationRejection as Rejection, Result};
use shared_types::repository_configuration::{
    ConfigurationScope, McpPolicy, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
    RepositoryConfiguration, SCOPE_KEY_SEPARATOR,
};

use crate::SqlStore;
use crate::durable_blob;
use crate::engine::{REPOSITORY_CONFIGURATION, RecordKey};
use crate::error::{store_err, store_failure};

const SUBJECT: &str = REPOSITORY_CONFIGURATION.name();

const REPOSITORY_CONFIGURATION_LEGACY_ENCODING_VERSION: u8 = 1;
const REPOSITORY_CONFIGURATION_ENCODING_VERSION: u8 = 2;
const REPOSITORY_CONFIGURATION_LEGACY_SCHEMA_VERSION: u64 = 1;
const REPOSITORY_CONFIGURATION_CURRENT_SCHEMA_VERSION: u64 =
    REPOSITORY_CONFIGURATION_SCHEMA_VERSION as u64;
pub(crate) const REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES: usize = 640 * 1024;
const MAX_REPOSITORY_IDENTITY_BYTES: usize = 256;

const CORRUPT_RECORD: &str = "repository configuration record is corrupt";
const UNSUPPORTED_ENCODING: &str = "repository configuration record has an unsupported encoding";
const KEY_MISMATCH: &str = "repository configuration record key does not match its scope";
const IDENTITY_INVALID: &str = "repository identity is not a valid store key";
const VALIDATION_OPERATION: &str = "repository_configuration_validation";
const ENCODE_OPERATION: &str = "repository_configuration_encode";

fn validate_identity(repository_identity: &str) -> Result<()> {
    if repository_identity.is_empty()
        || repository_identity.len() > MAX_REPOSITORY_IDENTITY_BYTES
        || repository_identity.bytes().any(|byte| !byte.is_ascii_graphic())
    {
        return Err(store_failure(VALIDATION_OPERATION, SUBJECT, IDENTITY_INVALID));
    }
    Ok(())
}

fn record_key(repository_identity: &str, scope: &ConfigurationScope) -> Result<String> {
    validate_identity(repository_identity)?;
    scope.validate().map_err(refusal)?;
    let separator = SCOPE_KEY_SEPARATOR;
    let scope_key = scope.scope_key();
    Ok(format!("{repository_identity}{separator}{scope_key}"))
}

pub fn repository_configuration(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<Option<RepositoryConfiguration>> {
    let name = record_key(repository_identity, &ConfigurationScope::Repository)?;
    let key = RecordKey::new().text(repository_identity).text(&name);
    let budget = REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES;
    let snapshot = store.durable().snapshot()?;
    durable_blob::get(&snapshot, &REPOSITORY_CONFIGURATION, &key, budget)?
        .map(|payload| decode(repository_identity, &name, &payload))
        .transpose()
}

pub fn update_repository_configuration(
    store: &SqlStore,
    repository_identity: &str,
    change: impl Fn(RepositoryConfiguration) -> Result<RepositoryConfiguration>,
) -> Result<()> {
    let name = record_key(repository_identity, &ConfigurationScope::Repository)?;
    let key = RecordKey::new().text(repository_identity).text(&name);
    let budget = REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES;
    store.durable().update(|snapshot, writes| {
        let current = match durable_blob::get(snapshot, &REPOSITORY_CONFIGURATION, &key, budget)? {
            Some(payload) => decode(repository_identity, &name, &payload)?,
            None => RepositoryConfiguration::new(
                ConfigurationScope::Repository,
                Vec::new(),
                Vec::new(),
                McpPolicy::default(),
            )
            .map_err(refusal)?,
        };
        let next = change(current)?;
        if record_key(repository_identity, next.scope())? != name {
            return Err(store_failure(VALIDATION_OPERATION, SUBJECT, KEY_MISMATCH));
        }
        let mut payload = vec![REPOSITORY_CONFIGURATION_ENCODING_VERSION];
        serde_json::to_writer(&mut payload, &next).map_err(store_err(ENCODE_OPERATION, SUBJECT))?;
        durable_blob::put(writes, &REPOSITORY_CONFIGURATION, &key, &name, &payload, budget)
    })
}

pub(crate) fn decode(
    repository_identity: &str,
    key: &str,
    value: &[u8],
) -> Result<RepositoryConfiguration> {
    let version = value.first().copied();
    if value.len() > REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES
        || !matches!(
            version,
            Some(
                REPOSITORY_CONFIGURATION_LEGACY_ENCODING_VERSION
                    | REPOSITORY_CONFIGURATION_ENCODING_VERSION
            )
        )
    {
        return Err(store_failure(VALIDATION_OPERATION, SUBJECT, UNSUPPORTED_ENCODING));
    }
    let payload: serde_json::Value = serde_json::from_slice(&value[1..])
        .map_err(|_| store_failure(VALIDATION_OPERATION, SUBJECT, CORRUPT_RECORD))?;
    let schema_version = payload.get("schemaVersion").and_then(serde_json::Value::as_u64);
    if !matches!(
        (version, schema_version),
        (
            Some(REPOSITORY_CONFIGURATION_LEGACY_ENCODING_VERSION),
            Some(
                REPOSITORY_CONFIGURATION_LEGACY_SCHEMA_VERSION
                    | REPOSITORY_CONFIGURATION_CURRENT_SCHEMA_VERSION
            )
        ) | (
            Some(REPOSITORY_CONFIGURATION_ENCODING_VERSION),
            Some(REPOSITORY_CONFIGURATION_CURRENT_SCHEMA_VERSION)
        )
    ) {
        return Err(store_failure(VALIDATION_OPERATION, SUBJECT, UNSUPPORTED_ENCODING));
    }
    let configuration: RepositoryConfiguration = serde_json::from_value(payload)
        .map_err(|_| store_failure(VALIDATION_OPERATION, SUBJECT, CORRUPT_RECORD))?;
    configuration.validate().map_err(refusal)?;
    if record_key(repository_identity, configuration.scope())? != key {
        return Err(store_failure(VALIDATION_OPERATION, SUBJECT, KEY_MISMATCH));
    }
    Ok(configuration)
}

fn refusal(reason: Rejection) -> Error {
    Error::RepositoryConfiguration { reason }
}
