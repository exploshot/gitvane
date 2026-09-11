use std::fmt::Display;

use redb::{Database, ReadableTable, ReadableTableMetadata, TableHandle};
use shared_errors::{Error, RepositoryConfigurationRejection as Rejection, Result};
use shared_types::repository_configuration::{
    ConfigurationScope, RepositoryConfiguration, MAX_CONFIGURATION_LAYERS, SCOPE_KEY_SEPARATOR,
};

use crate::schema::REPOSITORY_CONFIGURATION_TABLE;

pub const REPOSITORY_CONFIGURATION_ENCODING_VERSION: u8 = 1;
pub const REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES: usize = 640 * 1024;
pub const REPOSITORY_CONFIGURATION_LAYER_LIMIT: usize = MAX_CONFIGURATION_LAYERS;
pub const REPOSITORY_CONFIGURATION_TABLE_LIMIT: u64 = 4096;
pub const MAX_REPOSITORY_IDENTITY_BYTES: usize = 256;

const CORRUPT_RECORD: &str = "repository configuration record is corrupt";
const UNSUPPORTED_ENCODING: &str = "repository configuration record has an unsupported encoding";
const RECORD_TOO_LARGE: &str = "repository configuration record exceeds its size limit";
const TABLE_OVER_LIMIT: &str = "repository configuration table exceeds its row limit";
const LAYERS_OVER_LIMIT: &str = "repository configuration layer limit reached";
const KEY_MISMATCH: &str = "repository configuration record key does not match its scope";
const IDENTITY_INVALID: &str = "repository identity is not a valid store key";

#[derive(Debug)]
pub struct RepositoryConfigurationLoad {
    pub layers: Vec<RepositoryConfiguration>,
    pub recoveries: Vec<Error>,
}

fn validate_identity(repository_identity: &str) -> Result<()> {
    if repository_identity.is_empty()
        || repository_identity.len() > MAX_REPOSITORY_IDENTITY_BYTES
        || repository_identity.bytes().any(|byte| !byte.is_ascii_graphic())
    {
        return Err(invalid(IDENTITY_INVALID));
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

fn record_prefix(repository_identity: &str) -> Result<String> {
    validate_identity(repository_identity)?;
    let separator = SCOPE_KEY_SEPARATOR;
    Ok(format!("{repository_identity}{separator}"))
}

pub fn put_repository_configuration(
    database: &Database,
    repository_identity: &str,
    configuration: &RepositoryConfiguration,
) -> Result<()> {
    let key = record_key(repository_identity, configuration.scope())?;
    let value = encode(configuration)?;
    let prefix = record_prefix(repository_identity)?;
    let transaction = database.begin_write().map_err(configuration_error("begin_write"))?;
    {
        let mut table = transaction
            .open_table(REPOSITORY_CONFIGURATION_TABLE)
            .map_err(configuration_error("open_table"))?;
        let key_exists = table.get(key.as_str()).map_err(configuration_error("get"))?.is_some();
        if !key_exists {
            if table.len().map_err(configuration_error("len"))?
                >= REPOSITORY_CONFIGURATION_TABLE_LIMIT
            {
                return Err(invalid(TABLE_OVER_LIMIT));
            }
            let mut existing = 0usize;
            for entry in table.range(prefix.as_str()..).map_err(configuration_error("range"))? {
                let (stored, _) = entry.map_err(configuration_error("read"))?;
                if !stored.value().starts_with(prefix.as_str()) {
                    break;
                }
                existing += 1;
            }
            if existing >= REPOSITORY_CONFIGURATION_LAYER_LIMIT {
                return Err(invalid(LAYERS_OVER_LIMIT));
            }
        }
        table.insert(key.as_str(), value.as_slice()).map_err(configuration_error("insert"))?;
    }
    transaction.commit().map_err(configuration_error("commit"))
}

pub fn get_repository_configuration(
    database: &Database,
    repository_identity: &str,
    scope: &ConfigurationScope,
) -> Result<Option<RepositoryConfiguration>> {
    let key = record_key(repository_identity, scope)?;
    let transaction = database.begin_read().map_err(configuration_error("begin_read"))?;
    let table = transaction
        .open_table(REPOSITORY_CONFIGURATION_TABLE)
        .map_err(configuration_error("open_table"))?;
    table
        .get(key.as_str())
        .map_err(configuration_error("get"))?
        .map(|value| decode(repository_identity, key.as_str(), value.value()))
        .transpose()
}

pub fn list_repository_configurations(
    database: &Database,
    repository_identity: &str,
) -> Result<RepositoryConfigurationLoad> {
    let prefix = record_prefix(repository_identity)?;
    let transaction = database.begin_read().map_err(configuration_error("begin_read"))?;
    let table = transaction
        .open_table(REPOSITORY_CONFIGURATION_TABLE)
        .map_err(configuration_error("open_table"))?;
    if table.len().map_err(configuration_error("len"))? > REPOSITORY_CONFIGURATION_TABLE_LIMIT {
        return Err(invalid(TABLE_OVER_LIMIT));
    }
    let mut load = RepositoryConfigurationLoad { layers: Vec::new(), recoveries: Vec::new() };
    for entry in table.range(prefix.as_str()..).map_err(configuration_error("range"))? {
        let (key, value) = entry.map_err(configuration_error("read"))?;
        if !key.value().starts_with(prefix.as_str()) {
            break;
        }
        if load.layers.len() + load.recoveries.len() >= REPOSITORY_CONFIGURATION_LAYER_LIMIT {
            return Err(invalid(LAYERS_OVER_LIMIT));
        }
        match decode(repository_identity, key.value(), value.value()) {
            Ok(layer) => load.layers.push(layer),
            Err(recovery) => load.recoveries.push(recovery),
        }
    }
    Ok(load)
}

fn encode(configuration: &RepositoryConfiguration) -> Result<Vec<u8>> {
    configuration.validate().map_err(refusal)?;
    let body = serde_json::to_vec(configuration).map_err(configuration_error("encode"))?;
    if body.len() + 1 > REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES {
        return Err(invalid(RECORD_TOO_LARGE));
    }
    let mut value = vec![REPOSITORY_CONFIGURATION_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

fn decode(repository_identity: &str, key: &str, value: &[u8]) -> Result<RepositoryConfiguration> {
    if value.len() > REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES
        || value.first() != Some(&REPOSITORY_CONFIGURATION_ENCODING_VERSION)
    {
        return Err(invalid(UNSUPPORTED_ENCODING));
    }
    let configuration: RepositoryConfiguration =
        serde_json::from_slice(&value[1..]).map_err(|_| invalid(CORRUPT_RECORD))?;
    configuration.validate().map_err(refusal)?;
    if record_key(repository_identity, configuration.scope())? != key {
        return Err(invalid(KEY_MISMATCH));
    }
    Ok(configuration)
}

fn refusal(reason: Rejection) -> Error {
    Error::RepositoryConfiguration { reason }
}

fn invalid(detail: &str) -> Error {
    Error::Store {
        operation: "repository_configuration_validation",
        table: REPOSITORY_CONFIGURATION_TABLE.name().to_owned(),
        detail: detail.to_owned(),
    }
}

fn configuration_error<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: REPOSITORY_CONFIGURATION_TABLE.name().to_owned(),
        detail: error.to_string(),
    }
}
