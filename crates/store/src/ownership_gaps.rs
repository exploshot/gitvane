use redb::ReadableDatabase;
use redb::TableHandle;
use shared_errors::Error;
use shared_types::repository_insights::OwnershipGaps;

use crate::REPOSITORY_CACHE_BUDGET_BYTES;
use crate::StoreHandle;
use crate::error::store_err;
use crate::schema::OWNERSHIP_GAPS_CACHE_TABLE;

const ENCODING_VERSION: u8 = 1;

pub fn get_ownership_gaps(
    database: &StoreHandle,
    key: &[u8],
) -> Result<Option<OwnershipGaps>, Error> {
    let transaction = database
        .begin_read()
        .map_err(store_err("begin_read", OWNERSHIP_GAPS_CACHE_TABLE.name()))?;
    let table = transaction
        .open_table(OWNERSHIP_GAPS_CACHE_TABLE)
        .map_err(store_err("open_table", OWNERSHIP_GAPS_CACHE_TABLE.name()))?;
    let Some(value) =
        table.get(key).map_err(store_err("get", OWNERSHIP_GAPS_CACHE_TABLE.name()))?
    else {
        return Ok(None);
    };
    let (version, body) = value.value().split_first().ok_or_else(|| Error::Store {
        operation: "decode",
        table: OWNERSHIP_GAPS_CACHE_TABLE.name().to_owned(),
        detail: "empty ownership gaps cache value".to_owned(),
    })?;
    if *version != ENCODING_VERSION {
        return Err(Error::Store {
            operation: "decode",
            table: OWNERSHIP_GAPS_CACHE_TABLE.name().to_owned(),
            detail: "unsupported ownership gaps cache encoding".to_owned(),
        });
    }
    if body.len() > REPOSITORY_CACHE_BUDGET_BYTES {
        return Err(store_err("decode", OWNERSHIP_GAPS_CACHE_TABLE.name())(
            "ownership gaps cache value exceeds the repository budget",
        ));
    }
    let result = serde_json::from_slice(body)
        .map_err(store_err("decode", OWNERSHIP_GAPS_CACHE_TABLE.name()))?;
    Ok(Some(result))
}

pub fn put_ownership_gaps(
    database: &StoreHandle,
    repository_id: &str,
    key: &[u8],
    result: &OwnershipGaps,
) -> Result<(), Error> {
    let mut encoded = vec![ENCODING_VERSION];
    encoded.extend(
        serde_json::to_vec(result)
            .map_err(store_err("encode", OWNERSHIP_GAPS_CACHE_TABLE.name()))?,
    );
    let transaction = database
        .begin_write()
        .map_err(store_err("begin_write", OWNERSHIP_GAPS_CACHE_TABLE.name()))?;
    crate::cache_retention::put(
        &transaction,
        crate::cache_retention::OWNERSHIP_GAPS_CACHE_KIND,
        repository_id.as_bytes(),
        key,
        &encoded,
    )?;
    transaction.commit().map_err(store_err("commit", OWNERSHIP_GAPS_CACHE_TABLE.name()))?;
    Ok(())
}
