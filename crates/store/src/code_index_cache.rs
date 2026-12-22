use redb::{ReadableTable, TableDefinition, WriteTransaction};
use sha2::{Digest, Sha256};
use shared_errors::Error;

use crate::StoreHandle;
use crate::commit_nodes::is_object_hex;
use crate::error::store_err;
use crate::schema::{
    CACHE_TOTAL_BYTES_TABLE, CODE_INDEX_RECENCY_TABLE, CODE_POSTINGS_CACHE_TABLE,
    CODE_SYMBOLS_CACHE_TABLE,
};

pub const CODE_INDEX_SHARD_MAX_BYTES: usize = 1024 * 1024;
pub const CODE_INDEX_NAMESPACE_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
pub const CODE_INDEX_AGGREGATE_BUDGET_BYTES: u64 = 1024 * 1024 * 1024;
pub const CODE_INDEX_TOKEN_MAX_BYTES: usize = 256;

const _: () = assert!(CODE_INDEX_SHARD_MAX_BYTES as u64 <= CODE_INDEX_NAMESPACE_BUDGET_BYTES);
const _: () = assert!(CODE_INDEX_NAMESPACE_BUDGET_BYTES <= CODE_INDEX_AGGREGATE_BUDGET_BYTES);

const ENCODING_VERSION: u8 = 1;
const KEY_VERSION: u8 = 1;
const SEQUENCE_BYTES: usize = size_of::<u64>();
const VALUE_HEADER_BYTES: usize = 1 + SEQUENCE_BYTES;
const NAMESPACE_DIGEST_BYTES: usize = 32;
const TOTAL_KEY_TAG: u8 = 0xC1;
const SUBJECT: &str = "code_index_cache";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Symbols,
    Postings,
}

impl Family {
    fn tag(self) -> u8 {
        match self {
            Self::Symbols => 0,
            Self::Postings => 1,
        }
    }

    fn from_tag(tag: u8) -> Result<Self, Error> {
        match tag {
            0 => Ok(Self::Symbols),
            1 => Ok(Self::Postings),
            _ => Err(store_err("decode", SUBJECT)("unknown code index family")),
        }
    }

    fn table(self) -> TableDefinition<'static, &'static [u8], &'static [u8]> {
        match self {
            Self::Symbols => CODE_SYMBOLS_CACHE_TABLE,
            Self::Postings => CODE_POSTINGS_CACHE_TABLE,
        }
    }

    fn scopes(self, key: &[u8]) -> Vec<Vec<u8>> {
        let mut scopes = vec![vec![TOTAL_KEY_TAG]];
        if self == Self::Postings {
            let mut namespace = vec![TOTAL_KEY_TAG];
            namespace.extend_from_slice(&key[..NAMESPACE_DIGEST_BYTES]);
            scopes.push(namespace);
        }
        scopes
    }
}

pub fn get_code_symbols(
    database: &StoreHandle,
    blob_oid: &str,
    chunker_version: u32,
) -> Result<Option<Vec<u8>>, Error> {
    touch(database, Family::Symbols, &symbols_key(blob_oid, chunker_version)?)
}

pub fn put_code_symbols(
    database: &StoreHandle,
    blob_oid: &str,
    chunker_version: u32,
    shard: &[u8],
) -> Result<(), Error> {
    store(database, Family::Symbols, &symbols_key(blob_oid, chunker_version)?, shard)
}

pub fn get_code_postings(
    database: &StoreHandle,
    repository_id: &str,
    token: &str,
) -> Result<Option<Vec<u8>>, Error> {
    touch(database, Family::Postings, &postings_key(repository_id, token)?)
}

pub fn put_code_postings(
    database: &StoreHandle,
    repository_id: &str,
    token: &str,
    shard: &[u8],
) -> Result<(), Error> {
    store(database, Family::Postings, &postings_key(repository_id, token)?, shard)
}

fn symbols_key(blob_oid: &str, chunker_version: u32) -> Result<Vec<u8>, Error> {
    if !is_object_hex(blob_oid) {
        return Err(store_err("key_validation", SUBJECT)("invalid blob OID"));
    }
    let mut key = vec![KEY_VERSION];
    key.extend_from_slice(&chunker_version.to_le_bytes());
    key.extend_from_slice(blob_oid.as_bytes());
    Ok(key)
}

fn postings_key(repository_id: &str, token: &str) -> Result<Vec<u8>, Error> {
    if repository_id.is_empty() || token.is_empty() || token.len() > CODE_INDEX_TOKEN_MAX_BYTES {
        return Err(store_err("key_validation", SUBJECT)("invalid repository or token"));
    }
    let mut key = Sha256::digest(repository_id.as_bytes()).to_vec();
    key.extend_from_slice(token.as_bytes());
    Ok(key)
}

fn store(database: &StoreHandle, family: Family, key: &[u8], shard: &[u8]) -> Result<(), Error> {
    let transaction = database.begin_write().map_err(store_err("begin_write", SUBJECT))?;
    insert(&transaction, family, key, shard)?;
    transaction.commit().map_err(store_err("commit", SUBJECT))
}

fn touch(database: &StoreHandle, family: Family, key: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    let transaction = database.begin_write().map_err(store_err("begin_write", SUBJECT))?;
    let Some(shard) = read_shard(&transaction, family, key)? else {
        return Ok(None);
    };
    insert(&transaction, family, key, &shard)?;
    transaction.commit().map_err(store_err("commit", SUBJECT))?;
    Ok(Some(shard))
}

fn read_shard(
    transaction: &WriteTransaction,
    family: Family,
    key: &[u8],
) -> Result<Option<Vec<u8>>, Error> {
    let table = transaction.open_table(family.table()).map_err(store_err("open_table", SUBJECT))?;
    let Some(value) = table.get(key).map_err(store_err("get", SUBJECT))? else {
        return Ok(None);
    };
    let (_, shard) = split_value(value.value())?;
    Ok(Some(shard.to_vec()))
}

fn split_value(value: &[u8]) -> Result<(u64, &[u8]), Error> {
    if value.len() < VALUE_HEADER_BYTES || value[0] != ENCODING_VERSION {
        return Err(store_err("decode", SUBJECT)("unsupported code index cache value"));
    }
    let sequence = value[1..VALUE_HEADER_BYTES]
        .try_into()
        .map(u64::from_le_bytes)
        .map_err(store_err("decode", SUBJECT))?;
    Ok((sequence, &value[VALUE_HEADER_BYTES..]))
}

fn insert(
    transaction: &WriteTransaction,
    family: Family,
    key: &[u8],
    shard: &[u8],
) -> Result<(), Error> {
    if shard.len() > CODE_INDEX_SHARD_MAX_BYTES {
        return Err(store_err("shard_oversized", SUBJECT)(shard.len()));
    }
    remove(transaction, family, key)?;
    let bytes = (key.len() + VALUE_HEADER_BYTES + shard.len()) as u64;
    for (scope, budget) in family
        .scopes(key)
        .into_iter()
        .zip([CODE_INDEX_AGGREGATE_BUDGET_BYTES, CODE_INDEX_NAMESPACE_BUDGET_BYTES])
    {
        while total(transaction, &scope)? + bytes > budget {
            evict_oldest(transaction, &scope)?;
        }
    }
    let sequence = next_sequence(transaction)?;
    let mut value = vec![ENCODING_VERSION];
    value.extend_from_slice(&sequence.to_le_bytes());
    value.extend_from_slice(shard);
    let mut reference = vec![family.tag()];
    reference.extend_from_slice(key);
    transaction
        .open_table(CODE_INDEX_RECENCY_TABLE)
        .map_err(store_err("open_recency", SUBJECT))?
        .insert(sequence, reference.as_slice())
        .map_err(store_err("insert_recency", SUBJECT))?;
    transaction
        .open_table(family.table())
        .map_err(store_err("open_table", SUBJECT))?
        .insert(key, value.as_slice())
        .map_err(store_err("insert", SUBJECT))?;
    adjust(transaction, &family.scopes(key), bytes, true)
}

fn remove(transaction: &WriteTransaction, family: Family, key: &[u8]) -> Result<(), Error> {
    let removed = transaction
        .open_table(family.table())
        .map_err(store_err("open_table", SUBJECT))?
        .remove(key)
        .map_err(store_err("remove", SUBJECT))?
        .map(|value| value.value().to_vec());
    let Some(value) = removed else {
        return Ok(());
    };
    let (sequence, shard) = split_value(&value)?;
    transaction
        .open_table(CODE_INDEX_RECENCY_TABLE)
        .map_err(store_err("open_recency", SUBJECT))?
        .remove(sequence)
        .map_err(store_err("remove_recency", SUBJECT))?;
    let bytes = (key.len() + VALUE_HEADER_BYTES + shard.len()) as u64;
    adjust(transaction, &family.scopes(key), bytes, false)
}

fn evict_oldest(transaction: &WriteTransaction, scope: &[u8]) -> Result<(), Error> {
    let victim = {
        let recency = transaction
            .open_table(CODE_INDEX_RECENCY_TABLE)
            .map_err(store_err("open_recency", SUBJECT))?;
        let mut found = None;
        for entry in recency.iter().map_err(store_err("recency_iter", SUBJECT))? {
            let (_, reference) = entry.map_err(store_err("recency_entry", SUBJECT))?;
            let (tag, key) = reference
                .value()
                .split_first()
                .ok_or_else(|| store_err("decode", SUBJECT)("empty recency reference"))?;
            let family = Family::from_tag(*tag)?;
            if family.scopes(key).iter().any(|candidate| candidate == scope) {
                found = Some((family, key.to_vec()));
                break;
            }
        }
        found
    };
    let (family, key) = victim.ok_or_else(|| {
        store_err("retention_index_missing", SUBJECT)("code index scope has no victim")
    })?;
    remove(transaction, family, &key)
}

fn next_sequence(transaction: &WriteTransaction) -> Result<u64, Error> {
    let recency = transaction
        .open_table(CODE_INDEX_RECENCY_TABLE)
        .map_err(store_err("open_recency", SUBJECT))?;
    let last = recency
        .last()
        .map_err(store_err("recency_last", SUBJECT))?
        .map(|(sequence, _)| sequence.value());
    last.map_or(Ok(0), |sequence| {
        sequence
            .checked_add(1)
            .ok_or_else(|| store_err("retention_total_invalid", SUBJECT)("sequence overflow"))
    })
}

fn total(transaction: &WriteTransaction, scope: &[u8]) -> Result<u64, Error> {
    let totals = transaction
        .open_table(CACHE_TOTAL_BYTES_TABLE)
        .map_err(store_err("open_totals", SUBJECT))?;
    let found = totals.get(scope).map_err(store_err("get_total", SUBJECT))?;
    Ok(found.map_or(0, |value| value.value()))
}

fn adjust(
    transaction: &WriteTransaction,
    scopes: &[Vec<u8>],
    bytes: u64,
    add: bool,
) -> Result<(), Error> {
    for scope in scopes {
        let current = total(transaction, scope)?;
        let updated = if add { current.checked_add(bytes) } else { current.checked_sub(bytes) }
            .ok_or_else(|| store_err("retention_total_invalid", SUBJECT)("total out of range"))?;
        let mut totals = transaction
            .open_table(CACHE_TOTAL_BYTES_TABLE)
            .map_err(store_err("open_totals", SUBJECT))?;
        if updated == 0 {
            totals.remove(scope.as_slice()).map_err(store_err("remove_total", SUBJECT))?;
        } else {
            totals.insert(scope.as_slice(), updated).map_err(store_err("set_total", SUBJECT))?;
        }
    }
    Ok(())
}
