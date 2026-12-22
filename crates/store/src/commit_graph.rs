use bincode::Options;
use redb::ReadableDatabase;
use redb::TableHandle;
use shared_errors::Error;
use shared_types::CommitNode;

use crate::StoreHandle;
use crate::error::store_err;
use crate::schema::COMMIT_GRAPH_CACHE_TABLE;

const CACHE_VALUE_ENCODING_VERSION: u8 = 1;
pub const REPOSITORY_CACHE_BUDGET_BYTES: usize = 8 * 1024 * 1024;
pub const GLOBAL_CACHE_BUDGET_BYTES: usize = 64 * 1024 * 1024;
pub fn put_commit_graph(
    database: &StoreHandle,
    cache_key: &[u8],
    nodes: &[CommitNode],
) -> Result<(), Error> {
    let repository = crate::schema::cache_repository_prefix(cache_key)?;
    let encoded = encode_commit_graph(nodes)?;
    let write_txn = database
        .begin_write()
        .map_err(store_err("begin_write", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    crate::cache_retention::put(
        &write_txn,
        crate::cache_retention::GRAPH_CACHE_KIND,
        &repository[1..],
        cache_key,
        &encoded,
    )?;
    write_txn.commit().map_err(store_err("commit", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    Ok(())
}

pub fn get_commit_graph(
    database: &StoreHandle,
    cache_key: &[u8],
) -> Result<Option<Vec<CommitNode>>, Error> {
    let read_txn =
        database.begin_read().map_err(store_err("begin_read", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    let table = read_txn
        .open_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    match table.get(cache_key).map_err(store_err("get", COMMIT_GRAPH_CACHE_TABLE.name()))? {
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
