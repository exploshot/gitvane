use crate::error::store_err;
use crate::error::store_failure;

use shared_errors::{Error, RepositoryConfigurationRejection as Rejection, Result};
use shared_types::repository_configuration::{
    ConfigurationScope, RepositoryConfiguration, MAX_CONFIGURATION_LAYERS, SCOPE_KEY_SEPARATOR,
};

use crate::sql::durable_records;
use crate::sql::error::write_transaction;
use crate::sql::tables::DURABLE_REPOSITORY_CONFIGURATION_TABLE;
use crate::SqlStore;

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
const PUT_OPERATION: &str = "put_repository_configuration";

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
        return Err(store_failure(
            "repository_configuration_validation",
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

fn record_prefix(repository_identity: &str) -> Result<String> {
    validate_identity(repository_identity)?;
    let separator = SCOPE_KEY_SEPARATOR;
    Ok(format!("{repository_identity}{separator}"))
}

pub fn put_repository_configuration(
    store: &SqlStore,
    repository_identity: &str,
    configuration: &RepositoryConfiguration,
) -> Result<()> {
    let key = record_key(repository_identity, configuration.scope())?;
    let value = encode(configuration)?;
    let prefix = record_prefix(repository_identity)?;
    store.call_blocking(move |connection| {
        write_transaction(
            connection,
            PUT_OPERATION,
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            |connection| {
                let key_exists =
                    durable_records::get(connection, DURABLE_REPOSITORY_CONFIGURATION_TABLE, &key)?
                        .is_some();
                if !key_exists {
                    if durable_records::count(connection, DURABLE_REPOSITORY_CONFIGURATION_TABLE)?
                        >= REPOSITORY_CONFIGURATION_TABLE_LIMIT
                    {
                        return Err(store_failure(
                            "repository_configuration_validation",
                            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                            TABLE_OVER_LIMIT,
                        ));
                    }
                    if durable_records::list_prefix(
                        connection,
                        DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                        &prefix,
                    )?
                    .len()
                        >= REPOSITORY_CONFIGURATION_LAYER_LIMIT
                    {
                        return Err(store_failure(
                            "repository_configuration_validation",
                            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                            LAYERS_OVER_LIMIT,
                        ));
                    }
                }
                durable_records::put(
                    connection,
                    DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                    &key,
                    &value,
                )
            },
        )
    })
}

pub fn get_repository_configuration(
    store: &SqlStore,
    repository_identity: &str,
    scope: &ConfigurationScope,
) -> Result<Option<RepositoryConfiguration>> {
    let key = record_key(repository_identity, scope)?;
    let repository_identity = repository_identity.to_owned();
    store.call_blocking(move |connection| {
        durable_records::get(connection, DURABLE_REPOSITORY_CONFIGURATION_TABLE, &key)?
            .map(|value| decode(&repository_identity, &key, &value))
            .transpose()
    })
}

pub fn list_repository_configurations(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<RepositoryConfigurationLoad> {
    let prefix = record_prefix(repository_identity)?;
    let repository_identity = repository_identity.to_owned();
    store.call_blocking(move |connection| {
        if durable_records::count(connection, DURABLE_REPOSITORY_CONFIGURATION_TABLE)?
            > REPOSITORY_CONFIGURATION_TABLE_LIMIT
        {
            return Err(store_failure(
                "repository_configuration_validation",
                DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                TABLE_OVER_LIMIT,
            ));
        }
        let rows = durable_records::list_prefix(
            connection,
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            &prefix,
        )?;
        if rows.len() > REPOSITORY_CONFIGURATION_LAYER_LIMIT {
            return Err(store_failure(
                "repository_configuration_validation",
                DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                LAYERS_OVER_LIMIT,
            ));
        }
        let mut load = RepositoryConfigurationLoad { layers: Vec::new(), recoveries: Vec::new() };
        for row in rows {
            match decode(&repository_identity, &row.record_key, &row.payload) {
                Ok(layer) => load.layers.push(layer),
                Err(recovery) => load.recoveries.push(recovery),
            }
        }
        Ok(load)
    })
}

fn encode(configuration: &RepositoryConfiguration) -> Result<Vec<u8>> {
    configuration.validate().map_err(refusal)?;
    let body = serde_json::to_vec(configuration)
        .map_err(store_err("encode", DURABLE_REPOSITORY_CONFIGURATION_TABLE))?;
    if body.len() + 1 > REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES {
        return Err(store_failure(
            "repository_configuration_validation",
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            RECORD_TOO_LARGE,
        ));
    }
    let mut value = vec![REPOSITORY_CONFIGURATION_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

pub(crate) fn decode(
    repository_identity: &str,
    key: &str,
    value: &[u8],
) -> Result<RepositoryConfiguration> {
    if value.len() > REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES
        || value.first() != Some(&REPOSITORY_CONFIGURATION_ENCODING_VERSION)
    {
        return Err(store_failure(
            "repository_configuration_validation",
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            UNSUPPORTED_ENCODING,
        ));
    }
    let configuration: RepositoryConfiguration =
        serde_json::from_slice(&value[1..]).map_err(|_| {
            store_failure(
                "repository_configuration_validation",
                DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                CORRUPT_RECORD,
            )
        })?;
    configuration.validate().map_err(refusal)?;
    if record_key(repository_identity, configuration.scope())? != key {
        return Err(store_failure(
            "repository_configuration_validation",
            DURABLE_REPOSITORY_CONFIGURATION_TABLE,
            KEY_MISMATCH,
        ));
    }
    Ok(configuration)
}

fn refusal(reason: Rejection) -> Error {
    Error::RepositoryConfiguration { reason }
}
