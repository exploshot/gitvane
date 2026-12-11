use shared_errors::{AccountRegistryRejection as Rejection, Error, Result};
use shared_types::account_registry::{AccountRegistry, MAX_ENCODED_REGISTRY_BYTES};

use crate::error::store_failure;
use crate::sql::subjects::DURABLE_ACCOUNT_REGISTRY_TABLE;

const ACCOUNT_REGISTRY_ENCODING_VERSION: u8 = 1;
const ACCOUNT_REGISTRY_ENVELOPE_BYTES: usize = 1;
// see NGG-291
const ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES: usize =
    MAX_ENCODED_REGISTRY_BYTES + ACCOUNT_REGISTRY_ENVELOPE_BYTES;

const CORRUPT_RECORD: &str = "account registry record is corrupt";
const UNSUPPORTED_ENCODING: &str = "account registry record has an unsupported encoding";
const VALIDATION_OPERATION: &str = "account_registry_validation";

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
