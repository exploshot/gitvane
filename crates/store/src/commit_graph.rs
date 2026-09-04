use std::fmt::Display;

use redb::{Database, TableHandle};
use shared_errors::Error;
use shared_types::CommitNode;

use crate::schema::{commit_graph_snapshot_key, COMMIT_GRAPH_CACHE_TABLE};

const CACHE_VALUE_ENCODING_VERSION: u8 = 1;

pub fn put_commit_graph(
    database: &Database,
    repo_key: &str,
    nodes: &[CommitNode],
) -> Result<(), Error> {
    let encoded = encode_commit_graph(nodes)?;
    let write_txn = database.begin_write().map_err(cache_err("begin_write"))?;

    {
        let mut table =
            write_txn.open_table(COMMIT_GRAPH_CACHE_TABLE).map_err(cache_err("open_table"))?;
        let key = commit_graph_snapshot_key(repo_key);
        table.insert(key.as_slice(), encoded.as_slice()).map_err(cache_err("insert"))?;
    }

    write_txn.commit().map_err(cache_err("commit"))?;
    Ok(())
}

pub fn get_commit_graph(
    database: &Database,
    repo_key: &str,
) -> Result<Option<Vec<CommitNode>>, Error> {
    let read_txn = database.begin_read().map_err(cache_err("begin_read"))?;
    let table = read_txn.open_table(COMMIT_GRAPH_CACHE_TABLE).map_err(cache_err("open_table"))?;
    let key = commit_graph_snapshot_key(repo_key);

    match table.get(key.as_slice()).map_err(cache_err("get"))? {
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

    bincode::deserialize(body).map_err(|err| Error::Store {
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
