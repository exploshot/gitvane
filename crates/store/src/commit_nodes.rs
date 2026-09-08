use std::fmt::Display;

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
    let transaction = database.begin_read().map_err(node_error("begin_read"))?;
    let table =
        transaction.open_table(COMMIT_NODE_CACHE_TABLE).map_err(node_error("open_table"))?;
    let mut nodes = Vec::with_capacity(oids.len());
    for oid in oids {
        let key = node_key(repository_id, oid)?;
        if let Some(value) = table.get(key.as_slice()).map_err(node_error("get"))? {
            let node = decode(value.value())?;
            if node.sha != *oid {
                return Err(node_error("node_identity_mismatch")(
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
    let transaction = database.begin_read().map_err(node_error("begin_read"))?;
    let table =
        transaction.open_table(COMMIT_NODE_CACHE_TABLE).map_err(node_error("open_table"))?;
    let mut nodes = Vec::new();
    let mut retained_bytes = 0;
    for entry in table.range(prefix.as_slice()..).map_err(node_error("range"))? {
        let (key, value) = entry.map_err(node_error("range_entry"))?;
        let key = key.value();
        if !key.starts_with(&prefix) {
            break;
        }
        retained_bytes += key.len() + value.value().len();
        if retained_bytes > REPOSITORY_CACHE_BUDGET_BYTES {
            return Err(node_error("retention_oversized")(retained_bytes));
        }
        let node = decode(value.value())?;
        if node_key(repository_id, &node.sha)? != key {
            return Err(node_error("node_identity_mismatch")("cached commit OID differs from key"));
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
    let transaction = database.begin_write().map_err(node_error("begin_write"))?;
    for node in nodes {
        let key = node_key(repository_id, &node.sha)?;
        let mut encoded = vec![NODE_ENCODING_VERSION];
        encoded.extend(bincode::serialize(node).map_err(node_error("encode"))?);
        let identical = {
            let table = transaction
                .open_table(COMMIT_NODE_CACHE_TABLE)
                .map_err(node_error("open_table"))?;
            let identical = match table.get(key.as_slice()).map_err(node_error("get"))? {
                None => false,
                Some(existing) if existing.value() == encoded => true,
                Some(_) => {
                    return Err(node_error("node_identity_conflict")(
                        "immutable commit OID already has different metadata",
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
    transaction.commit().map_err(node_error("commit"))?;
    Ok(())
}

fn node_key(repository_id: &str, oid: &str) -> Result<Vec<u8>, Error> {
    if !matches!(oid.len(), SHA1_HEX_BYTES | SHA256_HEX_BYTES)
        || !oid.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(node_error("node_key_validation")("invalid repository identity or commit OID"));
    }
    let mut key = repository_prefix(repository_id)?;
    key.extend_from_slice(oid.as_bytes());
    Ok(key)
}

fn repository_prefix(repository_id: &str) -> Result<Vec<u8>, Error> {
    if repository_id.is_empty() {
        return Err(node_error("node_key_validation")("repository identity is empty"));
    }
    let mut prefix = vec![NODE_KEY_VERSION];
    prefix.extend_from_slice(&Sha256::digest(repository_id.as_bytes()));
    Ok(prefix)
}

fn decode(bytes: &[u8]) -> Result<CommitNode, Error> {
    let (version, body) = bytes
        .split_first()
        .ok_or_else(|| node_error("decode")("empty immutable commit cache value"))?;
    if *version != NODE_ENCODING_VERSION {
        return Err(node_error("decode")(format!(
            "unsupported immutable commit encoding version {version}"
        )));
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(REPOSITORY_CACHE_BUDGET_BYTES as u64)
        .reject_trailing_bytes()
        .deserialize(body)
        .map_err(node_error("decode"))
}

fn node_error<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: COMMIT_NODE_CACHE_TABLE.name().to_string(),
        detail: error.to_string(),
    }
}
