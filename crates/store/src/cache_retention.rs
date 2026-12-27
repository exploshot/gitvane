use redb::{
    ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition, TableHandle,
    WriteTransaction,
};
use sha2::{Digest, Sha256};
use shared_errors::Error;

use crate::error::store_err;
use crate::schema::{
    ACCOUNT_EMAIL_LOGINS_CACHE_TABLE, BRANCH_CLASSIFICATION_CACHE_TABLE, CACHE_ENTRY_BYTES_TABLE,
    CACHE_TOTAL_BYTES_TABLE, CI_INSIGHTS_CACHE_TABLE, COMMIT_GRAPH_CACHE_TABLE,
    COMMIT_NODE_CACHE_TABLE, ISSUE_CACHE_TABLE, LAST_STATUS_CACHE_TABLE,
    OWNERSHIP_GAPS_CACHE_TABLE, REGISTRY_RELEASE_CACHE_TABLE,
};
use crate::{GLOBAL_CACHE_BUDGET_BYTES, REPOSITORY_CACHE_BUDGET_BYTES, StoreHandle};

pub(crate) const GRAPH_CACHE_KIND: u8 = 0;
pub(crate) const NODE_CACHE_KIND: u8 = 1;
pub(crate) const OWNERSHIP_GAPS_CACHE_KIND: u8 = 2;
pub(crate) const CI_INSIGHTS_CACHE_KIND: u8 = 3;
pub(crate) const REGISTRY_RELEASE_CACHE_KIND: u8 = 4;
pub(crate) const ISSUE_CACHE_KIND: u8 = 5;
pub(crate) const ACCOUNT_EMAIL_LOGINS_CACHE_KIND: u8 = 6;
pub(crate) const BRANCH_CLASSIFICATION_CACHE_KIND: u8 = 7;
pub(crate) const LAST_STATUS_CACHE_KIND: u8 = 8;
const ISSUE_CACHE_SCOPE_BUDGET_DIVISOR: usize = 8;
const ISSUE_CACHE_SCOPE_BUDGET_BYTES: usize =
    GLOBAL_CACHE_BUDGET_BYTES / ISSUE_CACHE_SCOPE_BUDGET_DIVISOR;
const REPOSITORY_DIGEST_BYTES: usize = 32;
const INDEX_HEADER_BYTES: usize = REPOSITORY_DIGEST_BYTES + 1;
const CACHE_RETENTION_SUBJECT: &str = "cache_retention";
const GLOBAL_TOTAL_KEY: &[u8] = &[];

pub(crate) fn initialize(transaction: &WriteTransaction) -> Result<(), Error> {
    let index = transaction
        .open_table(CACHE_ENTRY_BYTES_TABLE)
        .map_err(store_err("open_index", CACHE_RETENTION_SUBJECT))?;
    let mut totals = transaction
        .open_table(CACHE_TOTAL_BYTES_TABLE)
        .map_err(store_err("open_totals", CACHE_RETENTION_SUBJECT))?;
    let exists = totals
        .get(GLOBAL_TOTAL_KEY)
        .map_err(store_err("get_total", CACHE_RETENTION_SUBJECT))?
        .is_some();
    let index_empty = index.len().map_err(store_err("index_len", CACHE_RETENTION_SUBJECT))? == 0;
    if index_empty {
        for table in [
            COMMIT_GRAPH_CACHE_TABLE,
            COMMIT_NODE_CACHE_TABLE,
            OWNERSHIP_GAPS_CACHE_TABLE,
            CI_INSIGHTS_CACHE_TABLE,
            REGISTRY_RELEASE_CACHE_TABLE,
            ISSUE_CACHE_TABLE,
            ACCOUNT_EMAIL_LOGINS_CACHE_TABLE,
            BRANCH_CLASSIFICATION_CACHE_TABLE,
            LAST_STATUS_CACHE_TABLE,
        ] {
            let values = transaction
                .open_table(table)
                .map_err(store_err("open_values", CACHE_RETENTION_SUBJECT))?;
            if values.len().map_err(store_err("values_len", CACHE_RETENTION_SUBJECT))? != 0 {
                return Err(store_err("retention_index_missing", CACHE_RETENTION_SUBJECT)(
                    "nonempty cache values have no byte index",
                ));
            }
        }
    }
    if !exists {
        if !index_empty {
            return Err(store_err("retention_total_missing", CACHE_RETENTION_SUBJECT)(
                "nonempty cache index has no total",
            ));
        }
        totals
            .insert(GLOBAL_TOTAL_KEY, 0)
            .map_err(store_err("initialize_total", CACHE_RETENTION_SUBJECT))?;
    }
    Ok(())
}

pub(crate) fn read_entry<T>(
    database: &StoreHandle,
    definition: TableDefinition<&[u8], &[u8]>,
    key: &[u8],
    decode: impl FnOnce(&[u8]) -> Result<T, Error>,
) -> Result<Option<T>, Error> {
    let table_name = definition.name();
    let transaction = database.begin_read().map_err(store_err("begin_read", table_name))?;
    let table = transaction.open_table(definition).map_err(store_err("open_table", table_name))?;
    let value = table.get(key).map_err(store_err("get", table_name))?;
    value.map(|value| decode(value.value())).transpose()
}

pub(crate) fn commit_entry(
    database: &StoreHandle,
    definition: TableDefinition<&[u8], &[u8]>,
    kind: u8,
    repository_id: &[u8],
    key: &[u8],
    value: &[u8],
) -> Result<(), Error> {
    let table_name = definition.name();
    let transaction = database.begin_write().map_err(store_err("begin_write", table_name))?;
    put(&transaction, kind, repository_id, key, value)?;
    transaction.commit().map_err(store_err("commit", table_name))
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
    let bytes = entry_bytes(key, value);
    let scope_budget = scope_budget_bytes(kind);
    if bytes > scope_budget {
        return Err(store_err("retention_oversized", CACHE_RETENTION_SUBJECT)(bytes));
    }
    let mut index = transaction
        .open_table(CACHE_ENTRY_BYTES_TABLE)
        .map_err(store_err("open_index", CACHE_RETENTION_SUBJECT))?;
    let mut totals = transaction
        .open_table(CACHE_TOTAL_BYTES_TABLE)
        .map_err(store_err("open_totals", CACHE_RETENTION_SUBJECT))?;
    let previous = index
        .remove(index_key.as_slice())
        .map_err(store_err("remove_index", CACHE_RETENTION_SUBJECT))?
        .map(|v| v.value());
    if let Some(previous) = previous {
        subtract_total(&mut totals, repository, previous)?;
        subtract_total(&mut totals, GLOBAL_TOTAL_KEY, previous)?;
    }
    let repository_total = total_or_zero(&totals, repository)?;
    let global_total = required_total(&totals, GLOBAL_TOTAL_KEY)?;
    totals
        .insert(repository, checked_add(repository_total, bytes)?)
        .map_err(store_err("set_total", CACHE_RETENTION_SUBJECT))?;
    totals
        .insert(GLOBAL_TOTAL_KEY, checked_add(global_total, bytes)?)
        .map_err(store_err("set_total", CACHE_RETENTION_SUBJECT))?;
    while required_total(&totals, repository)? > scope_budget {
        let victim = index
            .range(repository..)
            .map_err(store_err("index_range", CACHE_RETENTION_SUBJECT))?
            .next()
            .transpose()
            .map_err(store_err("index_entry", CACHE_RETENTION_SUBJECT))?
            .map(|(key, value)| (key.value().to_vec(), value.value()))
            .ok_or_else(|| {
                store_err("retention_index_missing", CACHE_RETENTION_SUBJECT)(
                    "repository has no victim",
                )
            })?;
        if !victim.0.starts_with(repository) {
            return Err(store_err("retention_index_missing", CACHE_RETENTION_SUBJECT)(
                "repository has no victim",
            ));
        }
        evict(transaction, &mut index, &mut totals, victim)?;
    }
    while required_total(&totals, GLOBAL_TOTAL_KEY)? > GLOBAL_CACHE_BUDGET_BYTES as u64 {
        let victim = index
            .iter()
            .map_err(store_err("index_iter", CACHE_RETENTION_SUBJECT))?
            .next()
            .transpose()
            .map_err(store_err("index_entry", CACHE_RETENTION_SUBJECT))?
            .map(|(key, value)| (key.value().to_vec(), value.value()))
            .ok_or_else(|| {
                store_err("retention_index_missing", CACHE_RETENTION_SUBJECT)("cache has no victim")
            })?;
        evict(transaction, &mut index, &mut totals, victim)?;
    }
    transaction
        .open_table(value_table(kind)?)
        .map_err(store_err("open_values", CACHE_RETENTION_SUBJECT))?
        .insert(key, value)
        .map_err(store_err("insert_value", CACHE_RETENTION_SUBJECT))?;
    index
        .insert(index_key.as_slice(), bytes)
        .map_err(store_err("insert_index", CACHE_RETENTION_SUBJECT))?;
    Ok(())
}

pub(crate) fn digest_key(format: u32, parts: &[impl AsRef<[u8]>]) -> Vec<u8> {
    let mut digest = Sha256::new();
    digest.update(format.to_le_bytes());
    for part in parts {
        let part = part.as_ref();
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    digest.finalize().to_vec()
}

fn entry_bytes(key: &[u8], value: &[u8]) -> u64 {
    (key.len() + value.len() + INDEX_HEADER_BYTES + key.len() + size_of::<u64>()) as u64
}

pub(crate) fn remove_prefix(
    transaction: &WriteTransaction,
    kind: u8,
    repository_id: &[u8],
    key_prefix: &[u8],
) -> Result<(), Error> {
    let mut index_prefix = Sha256::digest(repository_id).to_vec();
    index_prefix.push(kind);
    index_prefix.extend_from_slice(key_prefix);
    let mut index = transaction
        .open_table(CACHE_ENTRY_BYTES_TABLE)
        .map_err(store_err("open_index", CACHE_RETENTION_SUBJECT))?;
    let mut totals = transaction
        .open_table(CACHE_TOTAL_BYTES_TABLE)
        .map_err(store_err("open_totals", CACHE_RETENTION_SUBJECT))?;
    let mut victims = Vec::new();
    for entry in index
        .range(index_prefix.as_slice()..)
        .map_err(store_err("index_range", CACHE_RETENTION_SUBJECT))?
    {
        let (key, bytes) = entry.map_err(store_err("index_entry", CACHE_RETENTION_SUBJECT))?;
        if !key.value().starts_with(&index_prefix) {
            break;
        }
        victims.push((key.value().to_vec(), bytes.value()));
    }
    for victim in victims {
        evict(transaction, &mut index, &mut totals, victim)?;
    }
    Ok(())
}

pub(crate) fn retain_scopes(
    transaction: &WriteTransaction,
    kind: u8,
    repository_ids: &[Vec<u8>],
) -> Result<(), Error> {
    let kept: Vec<_> = repository_ids.iter().map(Sha256::digest).collect();
    let mut index = transaction
        .open_table(CACHE_ENTRY_BYTES_TABLE)
        .map_err(store_err("open_index", CACHE_RETENTION_SUBJECT))?;
    let mut totals = transaction
        .open_table(CACHE_TOTAL_BYTES_TABLE)
        .map_err(store_err("open_totals", CACHE_RETENTION_SUBJECT))?;
    let mut victims = Vec::new();
    for entry in index.iter().map_err(store_err("index_iter", CACHE_RETENTION_SUBJECT))? {
        let (key, bytes) = entry.map_err(store_err("index_entry", CACHE_RETENTION_SUBJECT))?;
        let key = key.value();
        if key.len() >= INDEX_HEADER_BYTES
            && key[REPOSITORY_DIGEST_BYTES] == kind
            && !kept.iter().any(|digest| digest.as_slice() == &key[..REPOSITORY_DIGEST_BYTES])
        {
            victims.push((key.to_vec(), bytes.value()));
        }
    }
    for victim in victims {
        evict(transaction, &mut index, &mut totals, victim)?;
    }
    Ok(())
}

pub(crate) fn replace_prefix(
    transaction: &WriteTransaction,
    kind: u8,
    repository_id: &[u8],
    key_prefix: &[u8],
    entries: &[(Vec<u8>, Vec<u8>)],
) -> Result<bool, Error> {
    let budget = scope_budget_bytes(kind);
    let incoming: u64 = entries.iter().map(|(key, value)| entry_bytes(key, value)).sum();
    if incoming > budget {
        return Ok(false);
    }
    remove_prefix(transaction, kind, repository_id, key_prefix)?;
    let retained = scope_total(transaction, repository_id)?;
    if retained + incoming > budget {
        remove_prefix(transaction, kind, repository_id, &[])?;
    }
    for (key, value) in entries {
        put(transaction, kind, repository_id, key, value)?;
    }
    Ok(true)
}

fn total_or_zero(
    totals: &impl ReadableTable<&'static [u8], u64>,
    key: &[u8],
) -> Result<u64, Error> {
    Ok(totals
        .get(key)
        .map_err(store_err("get_total", CACHE_RETENTION_SUBJECT))?
        .map_or(0, |value| value.value()))
}

fn scope_total(transaction: &WriteTransaction, repository_id: &[u8]) -> Result<u64, Error> {
    let totals = transaction
        .open_table(CACHE_TOTAL_BYTES_TABLE)
        .map_err(store_err("open_totals", CACHE_RETENTION_SUBJECT))?;
    total_or_zero(&totals, Sha256::digest(repository_id).as_slice())
}

fn scope_budget_bytes(kind: u8) -> u64 {
    match kind {
        ISSUE_CACHE_KIND => ISSUE_CACHE_SCOPE_BUDGET_BYTES as u64,
        _ => REPOSITORY_CACHE_BUDGET_BYTES as u64,
    }
}

fn evict(
    transaction: &WriteTransaction,
    index: &mut redb::Table<&[u8], u64>,
    totals: &mut redb::Table<&[u8], u64>,
    victim: (Vec<u8>, u64),
) -> Result<(), Error> {
    if victim.0.len() < INDEX_HEADER_BYTES {
        return Err(store_err("retention_index_invalid", CACHE_RETENTION_SUBJECT)(
            "truncated cache index key",
        ));
    }
    let table = value_table(victim.0[REPOSITORY_DIGEST_BYTES])?;
    evict_from_table(transaction, index, totals, victim, table)
}

fn evict_from_table(
    transaction: &WriteTransaction,
    index: &mut redb::Table<&[u8], u64>,
    totals: &mut redb::Table<&[u8], u64>,
    victim: (Vec<u8>, u64),
    table: TableDefinition<'static, &'static [u8], &'static [u8]>,
) -> Result<(), Error> {
    let (key, bytes) = victim;
    if key.len() < INDEX_HEADER_BYTES {
        return Err(store_err("retention_index_invalid", CACHE_RETENTION_SUBJECT)(
            "truncated cache index key",
        ));
    }
    let repository = &key[..REPOSITORY_DIGEST_BYTES];
    let removed = transaction
        .open_table(table)
        .map_err(store_err("open_values", CACHE_RETENTION_SUBJECT))?
        .remove(&key[INDEX_HEADER_BYTES..])
        .map_err(store_err("evict_value", CACHE_RETENTION_SUBJECT))?
        .is_some();
    if !removed {
        return Err(store_err("retention_value_missing", CACHE_RETENTION_SUBJECT)(
            "indexed cache value is missing",
        ));
    }
    index.remove(key.as_slice()).map_err(store_err("evict_index", CACHE_RETENTION_SUBJECT))?;
    subtract_total(totals, repository, bytes)?;
    subtract_total(totals, GLOBAL_TOTAL_KEY, bytes)?;
    Ok(())
}

fn required_total(totals: &redb::Table<&[u8], u64>, key: &[u8]) -> Result<u64, Error> {
    totals
        .get(key)
        .map_err(store_err("get_total", CACHE_RETENTION_SUBJECT))?
        .map(|value| value.value())
        .ok_or_else(|| {
            store_err("retention_total_missing", CACHE_RETENTION_SUBJECT)(
                "cache byte total is missing",
            )
        })
}

fn subtract_total(
    totals: &mut redb::Table<&[u8], u64>,
    key: &[u8],
    bytes: u64,
) -> Result<(), Error> {
    let remaining = required_total(totals, key)?.checked_sub(bytes).ok_or_else(|| {
        store_err("retention_total_invalid", CACHE_RETENTION_SUBJECT)("cache byte total underflow")
    })?;
    if remaining == 0 && !key.is_empty() {
        totals.remove(key).map_err(store_err("remove_total", CACHE_RETENTION_SUBJECT))?;
    } else {
        totals.insert(key, remaining).map_err(store_err("set_total", CACHE_RETENTION_SUBJECT))?;
    }
    Ok(())
}

fn checked_add(total: u64, bytes: u64) -> Result<u64, Error> {
    total.checked_add(bytes).ok_or_else(|| {
        store_err("retention_total_invalid", CACHE_RETENTION_SUBJECT)("cache byte total overflow")
    })
}

fn value_table(kind: u8) -> Result<TableDefinition<'static, &'static [u8], &'static [u8]>, Error> {
    match kind {
        GRAPH_CACHE_KIND => Ok(COMMIT_GRAPH_CACHE_TABLE),
        NODE_CACHE_KIND => Ok(COMMIT_NODE_CACHE_TABLE),
        OWNERSHIP_GAPS_CACHE_KIND => Ok(OWNERSHIP_GAPS_CACHE_TABLE),
        CI_INSIGHTS_CACHE_KIND => Ok(CI_INSIGHTS_CACHE_TABLE),
        REGISTRY_RELEASE_CACHE_KIND => Ok(REGISTRY_RELEASE_CACHE_TABLE),
        ISSUE_CACHE_KIND => Ok(ISSUE_CACHE_TABLE),
        ACCOUNT_EMAIL_LOGINS_CACHE_KIND => Ok(ACCOUNT_EMAIL_LOGINS_CACHE_TABLE),
        BRANCH_CLASSIFICATION_CACHE_KIND => Ok(BRANCH_CLASSIFICATION_CACHE_TABLE),
        LAST_STATUS_CACHE_KIND => Ok(LAST_STATUS_CACHE_TABLE),
        _ => {
            Err(store_err("retention_index_invalid", CACHE_RETENTION_SUBJECT)("unknown cache kind"))
        }
    }
}
