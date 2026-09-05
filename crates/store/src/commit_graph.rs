use std::collections::BTreeMap;
use std::fmt::Display;

use bincode::Options;
use redb::{Database, ReadableTable, TableHandle};
use shared_errors::Error;
use shared_types::CommitNode;

use crate::schema::COMMIT_GRAPH_CACHE_TABLE;

const CACHE_VALUE_ENCODING_VERSION: u8 = 1;
pub const REPOSITORY_CACHE_BUDGET_BYTES: usize = 8 * 1024 * 1024;
pub const GLOBAL_CACHE_BUDGET_BYTES: usize = 64 * 1024 * 1024;
const RETENTION_OVERSIZED_OPERATION: &str = "retention_oversized";
const RETENTION_ITER_OPERATION: &str = "retention_iter";
const RETENTION_ENTRY_OPERATION: &str = "retention_entry";
const RETENTION_REMOVE_OPERATION: &str = "retention_remove";
const RETENTION_REPOSITORY_MISSING_OPERATION: &str = "retention_repository_missing";
const RETENTION_REPOSITORY_MISSING_DETAIL: &str = "repository missing from byte accounting";

pub fn put_commit_graph(
    database: &Database,
    cache_key: &[u8],
    nodes: &[CommitNode],
) -> Result<(), Error> {
    let repository = crate::schema::cache_repository_prefix(cache_key)?;
    let encoded = encode_commit_graph(nodes)?;
    let incoming_bytes = cache_key.len() + encoded.len();
    if incoming_bytes > REPOSITORY_CACHE_BUDGET_BYTES {
        return Err(cache_err(RETENTION_OVERSIZED_OPERATION)(incoming_bytes));
    }
    let write_txn = database.begin_write().map_err(cache_err("begin_write"))?;

    {
        let mut table =
            write_txn.open_table(COMMIT_GRAPH_CACHE_TABLE).map_err(cache_err("open_table"))?;
        let mut retained_bytes = incoming_bytes;
        let mut repository_bytes = BTreeMap::from([(repository.to_vec(), incoming_bytes)]);
        let mut retained = Vec::new();
        for entry in table.iter().map_err(cache_err(RETENTION_ITER_OPERATION))? {
            let (key, value) = entry.map_err(cache_err(RETENTION_ENTRY_OPERATION))?;
            let key = key.value();
            if key == cache_key {
                continue;
            }
            let repository = crate::schema::cache_repository_prefix(key)?.to_vec();
            let bytes = key.len() + value.value().len();
            retained_bytes += bytes;
            *repository_bytes.entry(repository.clone()).or_insert(0) += bytes;
            retained.push((key.to_vec(), repository, bytes));
        }
        for (key, repository, bytes) in retained {
            let population = repository_bytes.get_mut(&repository).ok_or_else(|| {
                cache_err(RETENTION_REPOSITORY_MISSING_OPERATION)(
                    RETENTION_REPOSITORY_MISSING_DETAIL,
                )
            })?;
            if *population > REPOSITORY_CACHE_BUDGET_BYTES
                || retained_bytes > GLOBAL_CACHE_BUDGET_BYTES
            {
                retained_bytes -= bytes;
                *population -= bytes;
                table.remove(key.as_slice()).map_err(cache_err(RETENTION_REMOVE_OPERATION))?;
            }
        }
        table.insert(cache_key, encoded.as_slice()).map_err(cache_err("insert"))?;
    }

    write_txn.commit().map_err(cache_err("commit"))?;
    Ok(())
}

pub fn get_commit_graph(
    database: &Database,
    cache_key: &[u8],
) -> Result<Option<Vec<CommitNode>>, Error> {
    let read_txn = database.begin_read().map_err(cache_err("begin_read"))?;
    let table = read_txn.open_table(COMMIT_GRAPH_CACHE_TABLE).map_err(cache_err("open_table"))?;
    match table.get(cache_key).map_err(cache_err("get"))? {
        None => Ok(None),
        Some(guard) => decode_commit_graph(guard.value()).map(Some),
    }
}

fn encode_commit_graph(nodes: &[CommitNode]) -> Result<Vec<u8>, Error> {
    let body = bincode::serialize(nodes).map_err(|err| Error::Store {
        operation: "encode",
        table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
        detail: err.to_string(),
    })?;

    let mut encoded = Vec::with_capacity(1 + body.len());
    encoded.push(CACHE_VALUE_ENCODING_VERSION);
    encoded.extend_from_slice(&body);
    Ok(encoded)
}

fn decode_commit_graph(bytes: &[u8]) -> Result<Vec<CommitNode>, Error> {
    let (version, body) = bytes.split_first().ok_or_else(|| Error::Store {
        operation: "decode",
        table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
        detail: "empty commit graph cache value".to_string(),
    })?;

    if *version != CACHE_VALUE_ENCODING_VERSION {
        return Err(Error::Store {
            operation: "decode",
            table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
            detail: format!(
                "unsupported commit graph cache encoding version {version}, expected {CACHE_VALUE_ENCODING_VERSION}"
            ),
        });
    }

    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(REPOSITORY_CACHE_BUDGET_BYTES as u64)
        .reject_trailing_bytes()
        .deserialize(body)
        .map_err(|err| Error::Store {
            operation: "decode",
            table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
            detail: err.to_string(),
        })
}

fn cache_err<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |err| Error::Store {
        operation,
        table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
        detail: err.to_string(),
    }
}
