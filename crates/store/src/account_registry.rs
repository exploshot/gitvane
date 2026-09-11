use std::fmt::Display;

use redb::{Database, ReadableTable, ReadableTableMetadata, TableHandle};
use shared_errors::{AccountRegistryRejection as Rejection, Error, Result};
use shared_types::account_registry::{AccountRegistry, MAX_ENCODED_REGISTRY_BYTES};

use crate::schema::ACCOUNT_REGISTRY_TABLE;

pub const ACCOUNT_REGISTRY_ENCODING_VERSION: u8 = 1;
const ACCOUNT_REGISTRY_ENVELOPE_BYTES: usize = 1;
// see NGG-291: derived from shared-types' validated encoding budget so a
// registry that passes AccountRegistry::validate() always fits here.
pub const ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES: usize =
    MAX_ENCODED_REGISTRY_BYTES + ACCOUNT_REGISTRY_ENVELOPE_BYTES;
pub const ACCOUNT_REGISTRY_TABLE_LIMIT: u64 = 1;
pub const ACCOUNT_REGISTRY_CURRENT_KEY: &str = "current";

const CORRUPT_RECORD: &str = "account registry record is corrupt";
const UNSUPPORTED_ENCODING: &str = "account registry record has an unsupported encoding";
const RECORD_TOO_LARGE: &str = "account registry record exceeds its size limit";
const TABLE_OVER_LIMIT: &str = "account registry table exceeds its row limit";
const VALIDATION_OPERATION: &str = "account_registry_validation";

pub fn put_account_registry(database: &Database, registry: &AccountRegistry) -> Result<()> {
    let value = encode(registry)?;
    let transaction = database.begin_write().map_err(registry_error("begin_write"))?;
    {
        let mut table =
            transaction.open_table(ACCOUNT_REGISTRY_TABLE).map_err(registry_error("open_table"))?;
        let occupied = table.len().map_err(registry_error("len"))?;
        let replacing =
            table.get(ACCOUNT_REGISTRY_CURRENT_KEY).map_err(registry_error("get"))?.is_some();
        if !replacing && occupied >= ACCOUNT_REGISTRY_TABLE_LIMIT {
            return Err(invalid(TABLE_OVER_LIMIT));
        }
        table
            .insert(ACCOUNT_REGISTRY_CURRENT_KEY, value.as_slice())
            .map_err(registry_error("insert"))?;
    }
    transaction.commit().map_err(registry_error("commit"))
}

pub fn get_account_registry(database: &Database) -> Result<Option<AccountRegistry>> {
    let transaction = database.begin_read().map_err(registry_error("begin_read"))?;
    let table =
        transaction.open_table(ACCOUNT_REGISTRY_TABLE).map_err(registry_error("open_table"))?;
    if table.len().map_err(registry_error("len"))? > ACCOUNT_REGISTRY_TABLE_LIMIT {
        return Err(invalid(TABLE_OVER_LIMIT));
    }
    table
        .get(ACCOUNT_REGISTRY_CURRENT_KEY)
        .map_err(registry_error("get"))?
        .map(|value| decode(value.value()))
        .transpose()
}

pub fn clear_account_registry(database: &Database) -> Result<()> {
    let transaction = database.begin_write().map_err(registry_error("begin_write"))?;
    {
        let mut table =
            transaction.open_table(ACCOUNT_REGISTRY_TABLE).map_err(registry_error("open_table"))?;
        table.remove(ACCOUNT_REGISTRY_CURRENT_KEY).map_err(registry_error("remove"))?;
    }
    transaction.commit().map_err(registry_error("commit"))
}

fn encode(registry: &AccountRegistry) -> Result<Vec<u8>> {
    registry.validate().map_err(refusal)?;
    let body = serde_json::to_vec(registry).map_err(registry_error("encode"))?;
    if body.len() + 1 > ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES {
        return Err(invalid(RECORD_TOO_LARGE));
    }
    let mut value = vec![ACCOUNT_REGISTRY_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

fn decode(value: &[u8]) -> Result<AccountRegistry> {
    if value.len() > ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES
        || value.first() != Some(&ACCOUNT_REGISTRY_ENCODING_VERSION)
    {
        return Err(invalid(UNSUPPORTED_ENCODING));
    }
    let registry: AccountRegistry =
        serde_json::from_slice(&value[1..]).map_err(|_| invalid(CORRUPT_RECORD))?;
    registry.validate().map_err(refusal)?;
    Ok(registry)
}

fn refusal(reason: Rejection) -> Error {
    Error::AccountRegistry { reason }
}

fn invalid(detail: &str) -> Error {
    Error::Store {
        operation: VALIDATION_OPERATION,
        table: ACCOUNT_REGISTRY_TABLE.name().to_owned(),
        detail: detail.to_owned(),
    }
}

fn registry_error<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: ACCOUNT_REGISTRY_TABLE.name().to_owned(),
        detail: error.to_string(),
    }
}
