use redb::TableHandle;
use shared_errors::Error;
use shared_types::CommitNode;

use crate::StoreHandle;
use crate::cache_retention::{GRAPH_CACHE_KIND, commit_entry, read_entry};
use crate::error::{store_err, store_failure};
use crate::schema::COMMIT_GRAPH_CACHE_TABLE;

const CACHE_VALUE_ENCODING_VERSION: u8 = 2;
pub const REPOSITORY_CACHE_BUDGET_BYTES: usize = 8 * 1024 * 1024;
pub const GLOBAL_CACHE_BUDGET_BYTES: usize = 64 * 1024 * 1024;
pub fn put_commit_graph(
    database: &StoreHandle,
    cache_key: &[u8],
    nodes: &[CommitNode],
) -> Result<(), Error> {
    let repository = crate::schema::cache_repository_prefix(cache_key)?;
    commit_entry(
        database,
        COMMIT_GRAPH_CACHE_TABLE,
        GRAPH_CACHE_KIND,
        &repository[1..],
        cache_key,
        &encode_commit_graph(nodes)?,
    )
}

pub fn get_commit_graph(
    database: &StoreHandle,
    cache_key: &[u8],
) -> Result<Option<Vec<CommitNode>>, Error> {
    read_entry(database, COMMIT_GRAPH_CACHE_TABLE, cache_key, decode_commit_graph)
}

fn encode_commit_graph(nodes: &[CommitNode]) -> Result<Vec<u8>, Error> {
    let body = postcard::to_allocvec(nodes)
        .map_err(store_err("encode", COMMIT_GRAPH_CACHE_TABLE.name()))?;

    let mut encoded = Vec::with_capacity(1 + body.len());
    encoded.push(CACHE_VALUE_ENCODING_VERSION);
    encoded.extend_from_slice(&body);
    Ok(encoded)
}

fn decode_commit_graph(bytes: &[u8]) -> Result<Vec<CommitNode>, Error> {
    let invalid = |detail: &str| store_failure("decode", COMMIT_GRAPH_CACHE_TABLE.name(), detail);
    let (version, body) =
        bytes.split_first().ok_or_else(|| invalid("empty commit graph cache value"))?;

    if *version != CACHE_VALUE_ENCODING_VERSION {
        return Err(invalid(&format!(
            "unsupported commit graph cache encoding version {version}, expected {CACHE_VALUE_ENCODING_VERSION}"
        )));
    }

    crate::bounded_record_codec::decode(
        body,
        REPOSITORY_CACHE_BUDGET_BYTES as u64,
        "decode",
        COMMIT_GRAPH_CACHE_TABLE.name(),
        "commit graph cache value exceeds its byte limit",
    )
}
