use shared_errors::{Error, RepositoryConfigurationRejection as Rejection, Result};
use shared_types::repository_configuration::{
    ConfigurationScope, REPOSITORY_CONFIGURATION_SCHEMA_VERSION, RepositoryConfiguration,
    SCOPE_KEY_SEPARATOR,
};

use crate::error::store_failure;
use crate::sql::tables::DURABLE_REPOSITORY_CONFIGURATION_TABLE;

const REPOSITORY_CONFIGURATION_LEGACY_ENCODING_VERSION: u8 = 1;
const REPOSITORY_CONFIGURATION_ENCODING_VERSION: u8 = 2;
const REPOSITORY_CONFIGURATION_LEGACY_SCHEMA_VERSION: u64 = 1;
const REPOSITORY_CONFIGURATION_CURRENT_SCHEMA_VERSION: u64 =
    REPOSITORY_CONFIGURATION_SCHEMA_VERSION as u64;
const REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES: usize = 640 * 1024;
const MAX_REPOSITORY_IDENTITY_BYTES: usize = 256;

const CORRUPT_RECORD: &str = "repository configuration record is corrupt";
const UNSUPPORTED_ENCODING: &str = "repository configuration record has an unsupported encoding";
const KEY_MISMATCH: &str = "repository configuration record key does not match its scope";
const IDENTITY_INVALID: &str = "repository identity is not a valid store key";
const VALIDATION_OPERATION: &str = "repository_configuration_validation";

fn validate_identity(repository_identity: &str) -> Result<()> {
    if repository_identity.is_empty()
        || repository_identity.len() > MAX_REPOSITORY_IDENTITY_BYTES
        || repository_identity.bytes().any(|byte| !byte.is_ascii_graphic())
    {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            IDENTITY_INVALID,
        ));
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
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            UNSUPPORTED_ENCODING,
        ));
    }
    let payload: serde_json::Value = serde_json::from_slice(&value[1..]).map_err(|_| {
        store_failure(VALIDATION_OPERATION, DURABLE_REPOSITORY_CONFIGURATION_TABLE, CORRUPT_RECORD)
    })?;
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
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            UNSUPPORTED_ENCODING,
        ));
    }
    let configuration: RepositoryConfiguration = serde_json::from_value(payload).map_err(|_| {
        store_failure(VALIDATION_OPERATION, DURABLE_REPOSITORY_CONFIGURATION_TABLE, CORRUPT_RECORD)
    })?;
    configuration.validate().map_err(refusal)?;
    if record_key(repository_identity, configuration.scope())? != key {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            KEY_MISMATCH,
        ));
    }
    Ok(configuration)
}

pub(crate) fn upgrade_payload(key: &str, value: &[u8]) -> Result<Vec<u8>> {
    let repository_identity =
        key.split_once(SCOPE_KEY_SEPARATOR).map(|(identity, _)| identity).ok_or_else(|| {
            store_failure(
                VALIDATION_OPERATION,
                DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                KEY_MISMATCH,
            )
        })?;
    let configuration = decode(repository_identity, key, value)?;
    let mut encoded = vec![REPOSITORY_CONFIGURATION_ENCODING_VERSION];
    encoded.extend(serde_json::to_vec(&configuration).map_err(|_| {
        store_failure(VALIDATION_OPERATION, DURABLE_REPOSITORY_CONFIGURATION_TABLE, CORRUPT_RECORD)
    })?);
    if encoded.len() > REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            UNSUPPORTED_ENCODING,
        ));
    }
    Ok(encoded)
}

fn refusal(reason: Rejection) -> Error {
    Error::RepositoryConfiguration { reason }
}
