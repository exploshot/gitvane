use redb::TableDefinition;

pub const SCHEMA_VERSION: u32 = 1;

pub const SCHEMA_VERSION_KEY: &str = "schema_version";

pub const META_TABLE: TableDefinition<&str, u32> = TableDefinition::new("meta");

pub const COMMIT_GRAPH_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_graph_cache");

pub fn commit_graph_cache_key(repo_id: &str, commit_oid: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(repo_id.len() + 1 + commit_oid.len());
    key.extend_from_slice(repo_id.as_bytes());
    key.push(0);
    key.extend_from_slice(commit_oid.as_bytes());
    key
}

const COMMIT_GRAPH_SNAPSHOT_KEY_PREFIX: u8 = 0xFF;

pub fn commit_graph_snapshot_key(repo_key: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(1 + repo_key.len());
    key.push(COMMIT_GRAPH_SNAPSHOT_KEY_PREFIX);
    key.extend_from_slice(repo_key.as_bytes());
    key
}
