use crate::error::store_err;
use crate::error::store_failure;

use shared_errors::{AccountRegistryRejection as Rejection, Error, Result};
use shared_types::account_registry::{AccountRegistry, MAX_ENCODED_REGISTRY_BYTES};

use crate::sql::durable_records;
use crate::sql::error::write_transaction;
use crate::sql::tables::DURABLE_ACCOUNT_REGISTRY_TABLE;
use crate::SqlStore;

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
const PUT_OPERATION: &str = "put_account_registry";

pub fn put_account_registry(store: &SqlStore, registry: &AccountRegistry) -> Result<()> {
    let value = encode(registry)?;
    store.call_blocking(move |connection| {
        write_transaction(connection, PUT_OPERATION, DURABLE_ACCOUNT_REGISTRY_TABLE, |connection| {
            let occupied = durable_records::count(connection, DURABLE_ACCOUNT_REGISTRY_TABLE)?;
            let replacing = durable_records::get(
                connection,
                DURABLE_ACCOUNT_REGISTRY_TABLE,
                ACCOUNT_REGISTRY_CURRENT_KEY,
            )?
            .is_some();
            if !replacing && occupied >= ACCOUNT_REGISTRY_TABLE_LIMIT {
                return Err(store_failure(
                    VALIDATION_OPERATION,
                    DURABLE_ACCOUNT_REGISTRY_TABLE,
                    TABLE_OVER_LIMIT,
                ));
            }
            durable_records::put(
                connection,
                DURABLE_ACCOUNT_REGISTRY_TABLE,
                ACCOUNT_REGISTRY_CURRENT_KEY,
                &value,
            )
        })
    })
}

pub fn get_account_registry(store: &SqlStore) -> Result<Option<AccountRegistry>> {
    store.call_blocking(|connection| {
        if durable_records::count(connection, DURABLE_ACCOUNT_REGISTRY_TABLE)?
            > ACCOUNT_REGISTRY_TABLE_LIMIT
        {
            return Err(store_failure(
                VALIDATION_OPERATION,
                DURABLE_ACCOUNT_REGISTRY_TABLE,
                TABLE_OVER_LIMIT,
            ));
        }
        durable_records::get(
            connection,
            DURABLE_ACCOUNT_REGISTRY_TABLE,
            ACCOUNT_REGISTRY_CURRENT_KEY,
        )?
        .map(|value| decode(&value))
        .transpose()
    })
}

pub fn clear_account_registry(store: &SqlStore) -> Result<()> {
    store.call_blocking(|connection| {
        durable_records::remove(
            connection,
            DURABLE_ACCOUNT_REGISTRY_TABLE,
            ACCOUNT_REGISTRY_CURRENT_KEY,
        )
        .map(drop)
    })
}

fn encode(registry: &AccountRegistry) -> Result<Vec<u8>> {
    registry.validate().map_err(refusal)?;
    let body = serde_json::to_vec(registry)
        .map_err(store_err("encode", DURABLE_ACCOUNT_REGISTRY_TABLE))?;
    if body.len() + 1 > ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_ACCOUNT_REGISTRY_TABLE,
            RECORD_TOO_LARGE,
        ));
    }
    let mut value = vec![ACCOUNT_REGISTRY_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

pub(crate) fn decode(value: &[u8]) -> Result<AccountRegistry> {
    if value.len() > ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES
        || value.first() != Some(&ACCOUNT_REGISTRY_ENCODING_VERSION)
    {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_ACCOUNT_REGISTRY_TABLE,
            UNSUPPORTED_ENCODING,
        ));
    }
    let registry: AccountRegistry = serde_json::from_slice(&value[1..]).map_err(|_| {
        store_failure(VALIDATION_OPERATION, DURABLE_ACCOUNT_REGISTRY_TABLE, CORRUPT_RECORD)
    })?;
    registry.validate().map_err(refusal)?;
    Ok(registry)
}

fn refusal(reason: Rejection) -> Error {
    Error::AccountRegistry { reason }
}
