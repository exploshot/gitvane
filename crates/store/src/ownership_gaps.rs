use redb::TableHandle;
use shared_errors::Error;
use shared_types::repository_insights::OwnershipGaps;

use crate::REPOSITORY_CACHE_BUDGET_BYTES;
use crate::StoreHandle;
use crate::cache_retention::{OWNERSHIP_GAPS_CACHE_KIND, commit_entry, read_entry};
use crate::error::{store_err, store_failure};
use crate::schema::OWNERSHIP_GAPS_CACHE_TABLE;

const ENCODING_VERSION: u8 = 1;

pub fn get_ownership_gaps(
    database: &StoreHandle,
    key: &[u8],
) -> Result<Option<OwnershipGaps>, Error> {
    read_entry(database, OWNERSHIP_GAPS_CACHE_TABLE, key, decode)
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
    commit_entry(
        database,
        OWNERSHIP_GAPS_CACHE_TABLE,
        OWNERSHIP_GAPS_CACHE_KIND,
        repository_id.as_bytes(),
        key,
        &encoded,
    )
}

fn decode(bytes: &[u8]) -> Result<OwnershipGaps, Error> {
    let invalid = |detail| store_failure("decode", OWNERSHIP_GAPS_CACHE_TABLE.name(), detail);
    let (version, body) =
        bytes.split_first().ok_or_else(|| invalid("empty ownership gaps cache value"))?;
    if *version != ENCODING_VERSION {
        return Err(invalid("unsupported ownership gaps cache encoding"));
    }
    if body.len() > REPOSITORY_CACHE_BUDGET_BYTES {
        return Err(invalid("ownership gaps cache value exceeds the repository budget"));
    }
    serde_json::from_slice(body).map_err(store_err("decode", OWNERSHIP_GAPS_CACHE_TABLE.name()))
}
