use crate::error::store_err;

use bincode::Options;
use redb::{Database, ReadableTable, TableHandle};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::CommitNode;

use crate::schema::COMMIT_NODE_CACHE_TABLE;
use crate::REPOSITORY_CACHE_BUDGET_BYTES;

const NODE_ENCODING_VERSION: u8 = 1;
const NODE_KEY_VERSION: u8 = 1;
const SHA1_HEX_BYTES: usize = 40;
const SHA256_HEX_BYTES: usize = 64;

pub fn get_cached_commit_nodes(
    database: &Database,
    repository_id: &str,
    oids: &[String],
) -> Result<Vec<CommitNode>, Error> {
    let transaction =
        database.begin_read().map_err(store_err("begin_read", COMMIT_NODE_CACHE_TABLE.name()))?;
    let table = transaction
        .open_table(COMMIT_NODE_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_NODE_CACHE_TABLE.name()))?;
    let mut nodes = Vec::with_capacity(oids.len());
    for oid in oids {
        let key = node_key(repository_id, oid)?;
        if let Some(value) =
            table.get(key.as_slice()).map_err(store_err("get", COMMIT_NODE_CACHE_TABLE.name()))?
        {
            let node = decode(value.value())?;
            if node.sha != *oid {
                return Err(store_err("node_identity_mismatch", COMMIT_NODE_CACHE_TABLE.name())(
                    "cached commit OID differs from key",
                ));
            }
            nodes.push(node);
        }
    }
    Ok(nodes)
}

pub fn get_repository_cached_commit_nodes(
    database: &Database,
    repository_id: &str,
) -> Result<Vec<CommitNode>, Error> {
    let prefix = repository_prefix(repository_id)?;
    let transaction =
        database.begin_read().map_err(store_err("begin_read", COMMIT_NODE_CACHE_TABLE.name()))?;
    let table = transaction
        .open_table(COMMIT_NODE_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_NODE_CACHE_TABLE.name()))?;
    let mut nodes = Vec::new();
    let mut retained_bytes = 0;
    for entry in table
        .range(prefix.as_slice()..)
        .map_err(store_err("range", COMMIT_NODE_CACHE_TABLE.name()))?
    {
        let (key, value) =
            entry.map_err(store_err("range_entry", COMMIT_NODE_CACHE_TABLE.name()))?;
        let key = key.value();
        if !key.starts_with(&prefix) {
            break;
        }
        retained_bytes += key.len() + value.value().len();
        if retained_bytes > REPOSITORY_CACHE_BUDGET_BYTES {
            return Err(store_err("retention_oversized", COMMIT_NODE_CACHE_TABLE.name())(
                retained_bytes,
            ));
        }
        let node = decode(value.value())?;
        if node_key(repository_id, &node.sha)? != key {
            return Err(store_err("node_identity_mismatch", COMMIT_NODE_CACHE_TABLE.name())(
                "cached commit OID differs from key",
            ));
        }
        nodes.push(node);
    }
    Ok(nodes)
}

pub fn put_cached_commit_nodes(
    database: &Database,
    repository_id: &str,
    nodes: &[CommitNode],
) -> Result<(), Error> {
    if nodes.is_empty() {
        return Ok(());
    }
    let transaction =
        database.begin_write().map_err(store_err("begin_write", COMMIT_NODE_CACHE_TABLE.name()))?;
    for node in nodes {
        let key = node_key(repository_id, &node.sha)?;
        let mut encoded = vec![NODE_ENCODING_VERSION];
        encoded.extend(
            bincode::serialize(node)
                .map_err(store_err("encode", COMMIT_NODE_CACHE_TABLE.name()))?,
        );
        let identical = {
            let table = transaction
                .open_table(COMMIT_NODE_CACHE_TABLE)
                .map_err(store_err("open_table", COMMIT_NODE_CACHE_TABLE.name()))?;
            let identical = match table
                .get(key.as_slice())
                .map_err(store_err("get", COMMIT_NODE_CACHE_TABLE.name()))?
            {
                None => false,
                Some(existing) if existing.value() == encoded => true,
                Some(_) => {
                    return Err(store_err(
                        "node_identity_conflict",
                        COMMIT_NODE_CACHE_TABLE.name(),
                    )(
                        "immutable commit OID already has different metadata"
                    ));
                }
            };
            identical
        };
        if !identical {
            crate::cache_retention::put(
                &transaction,
                crate::cache_retention::NODE_CACHE_KIND,
                repository_id.as_bytes(),
                &key,
                &encoded,
            )?;
        }
    }
    transaction.commit().map_err(store_err("commit", COMMIT_NODE_CACHE_TABLE.name()))?;
    Ok(())
}

fn node_key(repository_id: &str, oid: &str) -> Result<Vec<u8>, Error> {
    if !matches!(oid.len(), SHA1_HEX_BYTES | SHA256_HEX_BYTES)
        || !oid.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(store_err("node_key_validation", COMMIT_NODE_CACHE_TABLE.name())(
            "invalid repository identity or commit OID",
        ));
    }
    let mut key = repository_prefix(repository_id)?;
    key.extend_from_slice(oid.as_bytes());
    Ok(key)
}

fn repository_prefix(repository_id: &str) -> Result<Vec<u8>, Error> {
    if repository_id.is_empty() {
        return Err(store_err("node_key_validation", COMMIT_NODE_CACHE_TABLE.name())(
            "repository identity is empty",
        ));
    }
    let mut prefix = vec![NODE_KEY_VERSION];
    prefix.extend_from_slice(&Sha256::digest(repository_id.as_bytes()));
    Ok(prefix)
}

fn decode(bytes: &[u8]) -> Result<CommitNode, Error> {
    let (version, body) = bytes.split_first().ok_or_else(|| {
        store_err("decode", COMMIT_NODE_CACHE_TABLE.name())("empty immutable commit cache value")
    })?;
    if *version != NODE_ENCODING_VERSION {
        return Err(store_err("decode", COMMIT_NODE_CACHE_TABLE.name())(format!(
            "unsupported immutable commit encoding version {version}"
        )));
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(REPOSITORY_CACHE_BUDGET_BYTES as u64)
        .reject_trailing_bytes()
        .deserialize(body)
        .map_err(store_err("decode", COMMIT_NODE_CACHE_TABLE.name()))
}
