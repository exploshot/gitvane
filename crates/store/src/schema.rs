use redb::TableDefinition;
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: u32 = 2;

pub const SCHEMA_VERSION_KEY: &str = "schema_version";

pub const META_TABLE: TableDefinition<&str, u32> = TableDefinition::new("meta");

pub const COMMIT_GRAPH_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_graph_cache");

const COMMIT_GRAPH_CACHE_KEY_VERSION: u8 = 2;
const COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR: u8 = 0;

pub fn commit_graph_cache_key(repo_id: &str, seed_tips: &[(&str, &str)]) -> Vec<u8> {
    let mut ordered_seed_tips = seed_tips.to_vec();
    ordered_seed_tips.sort_unstable();

    let mut hasher = Sha256::new();
    for (name, target_oid) in ordered_seed_tips {
        hasher.update(name.as_bytes());
        hasher.update([COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR]);
        hasher.update(target_oid.as_bytes());
        hasher.update([COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR]);
    }
    let digest = hasher.finalize();

    let mut key = Vec::with_capacity(2 + repo_id.len() + digest.len());
    key.push(COMMIT_GRAPH_CACHE_KEY_VERSION);
    key.extend_from_slice(repo_id.as_bytes());
    key.push(COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR);
    key.extend_from_slice(digest.as_slice());
    key
}
