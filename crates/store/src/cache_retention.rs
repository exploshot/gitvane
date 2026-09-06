use std::fmt::Display;

use redb::{ReadableTable, ReadableTableMetadata, TableDefinition, WriteTransaction};
use sha2::{Digest, Sha256};
use shared_errors::Error;

use crate::schema::{
    CACHE_ENTRY_BYTES_TABLE, CACHE_TOTAL_BYTES_TABLE, COMMIT_GRAPH_CACHE_TABLE,
    COMMIT_NODE_CACHE_TABLE,
};
use crate::{GLOBAL_CACHE_BUDGET_BYTES, REPOSITORY_CACHE_BUDGET_BYTES};

pub(crate) const GRAPH_CACHE_KIND: u8 = 0;
pub(crate) const NODE_CACHE_KIND: u8 = 1;
const REPOSITORY_DIGEST_BYTES: usize = 32;
const INDEX_HEADER_BYTES: usize = REPOSITORY_DIGEST_BYTES + 1;
const GLOBAL_TOTAL_KEY: &[u8] = &[];

pub(crate) fn initialize(transaction: &WriteTransaction) -> Result<(), Error> {
    let index =
        transaction.open_table(CACHE_ENTRY_BYTES_TABLE).map_err(cache_error("open_index"))?;
    let mut totals =
        transaction.open_table(CACHE_TOTAL_BYTES_TABLE).map_err(cache_error("open_totals"))?;
    let exists = totals.get(GLOBAL_TOTAL_KEY).map_err(cache_error("get_total"))?.is_some();
    if !exists {
        if index.len().map_err(cache_error("index_len"))? != 0 {
            return Err(cache_error("retention_total_missing")(
                "nonempty cache index has no total",
            ));
        }
        totals.insert(GLOBAL_TOTAL_KEY, 0).map_err(cache_error("initialize_total"))?;
    }
    Ok(())
}

pub(crate) fn put(
    transaction: &WriteTransaction,
    kind: u8,
    repository_id: &[u8],
    key: &[u8],
    value: &[u8],
) -> Result<(), Error> {
    let repository = Sha256::digest(repository_id);
    let repository = repository.as_slice();
    let mut index_key = Vec::with_capacity(INDEX_HEADER_BYTES + key.len());
    index_key.extend_from_slice(repository);
    index_key.push(kind);
    index_key.extend_from_slice(key);
    let bytes = (key.len() + value.len() + index_key.len() + size_of::<u64>()) as u64;
    if bytes > REPOSITORY_CACHE_BUDGET_BYTES as u64 {
        return Err(cache_error("retention_oversized")(bytes));
    }
    let mut index =
        transaction.open_table(CACHE_ENTRY_BYTES_TABLE).map_err(cache_error("open_index"))?;
    let mut totals =
        transaction.open_table(CACHE_TOTAL_BYTES_TABLE).map_err(cache_error("open_totals"))?;
    let previous =
        index.remove(index_key.as_slice()).map_err(cache_error("remove_index"))?.map(|v| v.value());
    if let Some(previous) = previous {
        subtract_total(&mut totals, repository, previous)?;
        subtract_total(&mut totals, GLOBAL_TOTAL_KEY, previous)?;
    }
    let repository_total = match totals.get(repository).map_err(cache_error("get_total"))? {
        Some(value) => value.value(),
        None => 0,
    };
    let global_total = required_total(&totals, GLOBAL_TOTAL_KEY)?;
    totals
        .insert(repository, checked_add(repository_total, bytes)?)
        .map_err(cache_error("set_total"))?;
    totals
        .insert(GLOBAL_TOTAL_KEY, checked_add(global_total, bytes)?)
        .map_err(cache_error("set_total"))?;
    while required_total(&totals, repository)? > REPOSITORY_CACHE_BUDGET_BYTES as u64 {
        let victim = index
            .range(repository..)
            .map_err(cache_error("index_range"))?
            .next()
            .transpose()
            .map_err(cache_error("index_entry"))?
            .map(|(key, value)| (key.value().to_vec(), value.value()))
            .ok_or_else(|| cache_error("retention_index_missing")("repository has no victim"))?;
        if !victim.0.starts_with(repository) {
            return Err(cache_error("retention_index_missing")("repository has no victim"));
        }
        evict(transaction, &mut index, &mut totals, victim)?;
    }
    while required_total(&totals, GLOBAL_TOTAL_KEY)? > GLOBAL_CACHE_BUDGET_BYTES as u64 {
        let victim = index
            .iter()
            .map_err(cache_error("index_iter"))?
            .next()
            .transpose()
            .map_err(cache_error("index_entry"))?
            .map(|(key, value)| (key.value().to_vec(), value.value()))
            .ok_or_else(|| cache_error("retention_index_missing")("cache has no victim"))?;
        evict(transaction, &mut index, &mut totals, victim)?;
    }
    transaction
        .open_table(value_table(kind)?)
        .map_err(cache_error("open_values"))?
        .insert(key, value)
        .map_err(cache_error("insert_value"))?;
    index.insert(index_key.as_slice(), bytes).map_err(cache_error("insert_index"))?;
    Ok(())
}

fn evict(
    transaction: &WriteTransaction,
    index: &mut redb::Table<&[u8], u64>,
    totals: &mut redb::Table<&[u8], u64>,
    victim: (Vec<u8>, u64),
) -> Result<(), Error> {
    let (key, bytes) = victim;
    if key.len() < INDEX_HEADER_BYTES {
        return Err(cache_error("retention_index_invalid")("truncated cache index key"));
    }
    let repository = &key[..REPOSITORY_DIGEST_BYTES];
    let kind = key[REPOSITORY_DIGEST_BYTES];
    let removed = transaction
        .open_table(value_table(kind)?)
        .map_err(cache_error("open_values"))?
        .remove(&key[INDEX_HEADER_BYTES..])
        .map_err(cache_error("evict_value"))?
        .is_some();
    if !removed {
        return Err(cache_error("retention_value_missing")("indexed cache value is missing"));
    }
    index.remove(key.as_slice()).map_err(cache_error("evict_index"))?;
    subtract_total(totals, repository, bytes)?;
    subtract_total(totals, GLOBAL_TOTAL_KEY, bytes)?;
    Ok(())
}

fn required_total(totals: &redb::Table<&[u8], u64>, key: &[u8]) -> Result<u64, Error> {
    totals
        .get(key)
        .map_err(cache_error("get_total"))?
        .map(|value| value.value())
        .ok_or_else(|| cache_error("retention_total_missing")("cache byte total is missing"))
}

fn subtract_total(
    totals: &mut redb::Table<&[u8], u64>,
    key: &[u8],
    bytes: u64,
) -> Result<(), Error> {
    let remaining = required_total(totals, key)?
        .checked_sub(bytes)
        .ok_or_else(|| cache_error("retention_total_invalid")("cache byte total underflow"))?;
    if remaining == 0 && !key.is_empty() {
        totals.remove(key).map_err(cache_error("remove_total"))?;
    } else {
        totals.insert(key, remaining).map_err(cache_error("set_total"))?;
    }
    Ok(())
}

fn checked_add(total: u64, bytes: u64) -> Result<u64, Error> {
    total
        .checked_add(bytes)
        .ok_or_else(|| cache_error("retention_total_invalid")("cache byte total overflow"))
}

fn value_table(kind: u8) -> Result<TableDefinition<'static, &'static [u8], &'static [u8]>, Error> {
    match kind {
        GRAPH_CACHE_KIND => Ok(COMMIT_GRAPH_CACHE_TABLE),
        NODE_CACHE_KIND => Ok(COMMIT_NODE_CACHE_TABLE),
        _ => Err(cache_error("retention_index_invalid")("unknown cache kind")),
    }
}

fn cache_error<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: "cache_retention".to_string(),
        detail: error.to_string(),
    }
}
