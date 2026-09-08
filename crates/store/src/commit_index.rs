use std::fmt::Display;

use bincode::Options;
use redb::{Database, ReadableTable, ReadableTableMetadata};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{CommitIndexStatus, CommitNode, CommitRange};

use crate::schema::{
    COMMIT_INDEX_BYTES as BYTES, COMMIT_INDEX_META as META, COMMIT_INDEX_ROWS as ROWS,
    OLD_COMMIT_INDEX_META, OLD_COMMIT_INDEX_ROWS,
};
pub const COMMIT_INDEX_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const COMMIT_INDEX_MAX_NAMESPACES: u64 = 8;
const MAX_RANGE_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_NODE_JSON_BYTES: usize = 1024 * 1024;
pub const COMMIT_INDEX_MAX_RANGE: u32 = 5_000;
pub const COMMIT_INDEX_MAX_CHUNK: usize = 10_000;
const MAX_NODE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_BATCH_BYTES: u64 = 67_108_864;
const MAX_METADATA_BYTES: u64 = 4_096;
const MAX_SNAPSHOT_BYTES: usize = 1_024;
const MAX_REPOSITORY_BYTES: usize = 16_384;

fn failure(error: impl Display) -> Error {
    Error::Store {
        operation: "commit_index",
        table: "commit_index_v2".into(),
        detail: error.to_string(),
    }
}

pub fn commit_index_identity(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn key(repo_id: &str) -> Result<[u8; 32], Error> {
    if repo_id.is_empty() || repo_id.len() > MAX_REPOSITORY_BYTES {
        return Err(failure("invalid repository identity length"));
    }
    Ok(Sha256::digest(repo_id.as_bytes()).into())
}

fn validate_snapshot(snapshot: &str) -> Result<(), Error> {
    if snapshot.is_empty() || snapshot.len() > MAX_SNAPSHOT_BYTES {
        return Err(failure("invalid commit snapshot length"));
    }
    Ok(())
}

fn encode<T: serde::Serialize>(value: &T, limit: u64) -> Result<Vec<u8>, Error> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit)
        .serialize(value)
        .map_err(failure)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8], limit: u64) -> Result<T, Error> {
    if bytes.len() as u64 > limit {
        return Err(failure("commit index record exceeds decode budget"));
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(failure)
}

fn require_snapshot(status: &CommitIndexStatus, snapshot: &str) -> Result<(), Error> {
    validate_snapshot(snapshot)?;
    if status.snapshot != snapshot {
        return Err(failure("commit index snapshot is stale"));
    }
    Ok(())
}

pub fn begin_commit_index(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
) -> Result<CommitIndexStatus, Error> {
    let key = key(repo_id)?;
    validate_snapshot(snapshot)?;
    let status =
        CommitIndexStatus { snapshot: snapshot.into(), indexed_count: 0, is_complete: false };
    let bytes = encode(&status, MAX_METADATA_BYTES)?;
    let write = db.begin_write().map_err(failure)?;
    {
        write.delete_table(OLD_COMMIT_INDEX_ROWS).map_err(failure)?;
        write.delete_table(OLD_COMMIT_INDEX_META).map_err(failure)?;
        let mut rows = write.open_table(ROWS).map_err(failure)?;
        let mut budgets = write.open_table(BYTES).map_err(failure)?;
        let mut metadata = write.open_table(META).map_err(failure)?;
        let replacing = metadata.get(key.as_slice()).map_err(failure)?.is_some();
        if let Some(value) = metadata.get(key.as_slice()).map_err(failure)? {
            let existing: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
            if existing.snapshot == snapshot {
                return Ok(existing);
            }
        }
        if !replacing && metadata.len().map_err(failure)? >= COMMIT_INDEX_MAX_NAMESPACES {
            let victim = {
                let mut entries = metadata.iter().map_err(failure)?;
                let (candidate, _) = entries
                    .next()
                    .ok_or_else(|| failure("commit index namespace accounting is inconsistent"))?
                    .map_err(failure)?;
                candidate.value().to_vec()
            };
            rows.retain_in((victim.as_slice(), 0)..=(victim.as_slice(), u64::MAX), |_, _| false)
                .map_err(failure)?;
            metadata.remove(victim.as_slice()).map_err(failure)?;
            budgets.remove(victim.as_slice()).map_err(failure)?;
        }
        if replacing {
            rows.retain_in((key.as_slice(), 0)..=(key.as_slice(), u64::MAX), |_, _| false)
                .map_err(failure)?;
        }
        budgets.insert(key.as_slice(), 0).map_err(failure)?;
        metadata.insert(key.as_slice(), bytes.as_slice()).map_err(failure)?;
    }
    write.commit().map_err(failure)?;
    Ok(status)
}

pub fn append_indexed_commits(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    nodes: &[CommitNode],
) -> Result<CommitIndexStatus, Error> {
    let key = key(repo_id)?;
    if nodes.is_empty() || nodes.len() > COMMIT_INDEX_MAX_CHUNK {
        return Err(failure("commit index chunk must contain 1 through 10000 nodes"));
    }
    let mut encoded = Vec::with_capacity(nodes.len());
    let mut bytes_total = 0_u64;
    for node in nodes {
        if serde_json::to_vec(node).map_err(failure)?.len() > MAX_NODE_JSON_BYTES {
            return Err(failure("commit node exceeds JSON byte budget"));
        }
        let bytes = encode(node, MAX_NODE_BYTES)?;
        bytes_total += bytes.len() as u64;
        if bytes_total > MAX_BATCH_BYTES {
            return Err(failure("commit index chunk exceeds byte budget"));
        }
        encoded.push(bytes);
    }
    let write = db.begin_write().map_err(failure)?;
    let status;
    {
        let mut metadata = write.open_table(META).map_err(failure)?;
        let mut current: CommitIndexStatus = {
            let value = metadata
                .get(key.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("commit index has not begun"))?;
            decode(value.value(), MAX_METADATA_BYTES)?
        };
        require_snapshot(&current, snapshot)?;
        if current.is_complete || start != current.indexed_count {
            return Err(failure("commit index append is not the next incomplete range"));
        }
        let end = start
            .checked_add(nodes.len() as u64)
            .ok_or_else(|| failure("commit index ordinal overflow"))?;
        let mut budgets = write.open_table(BYTES).map_err(failure)?;
        let used = budgets
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index byte accounting missing"))?
            .value();
        let total = used
            .checked_add(bytes_total)
            .filter(|total| *total <= COMMIT_INDEX_MAX_BYTES)
            .ok_or_else(|| failure("commit index namespace exceeds byte budget"))?;
        let mut rows = write.open_table(ROWS).map_err(failure)?;
        for (offset, bytes) in encoded.iter().enumerate() {
            rows.insert((key.as_slice(), start + offset as u64), bytes.as_slice())
                .map_err(failure)?;
        }
        budgets.insert(key.as_slice(), total).map_err(failure)?;
        current.indexed_count = end;
        let bytes = encode(&current, MAX_METADATA_BYTES)?;
        metadata.insert(key.as_slice(), bytes.as_slice()).map_err(failure)?;
        status = current;
    }
    write.commit().map_err(failure)?;
    Ok(status)
}

pub fn get_commit_index_status(
    db: &Database,
    repo_id: &str,
) -> Result<Option<CommitIndexStatus>, Error> {
    let key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = match read.open_table(META) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => return Err(failure(error)),
    };
    let status = metadata
        .get(key.as_slice())
        .map_err(failure)?
        .map(|value| decode(value.value(), MAX_METADATA_BYTES))
        .transpose();
    status
}

pub fn get_commit_range(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    count: u32,
) -> Result<CommitRange, Error> {
    let key = key(repo_id)?;
    if count == 0 || count > COMMIT_INDEX_MAX_RANGE {
        return Err(failure("commit range must request 1 through 5000 nodes"));
    }
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(META).map_err(failure)?;
    let value = metadata
        .get(key.as_slice())
        .map_err(failure)?
        .ok_or_else(|| failure("commit index has not begun"))?;
    let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
    require_snapshot(&status, snapshot)?;
    let end = start.saturating_add(u64::from(count)).min(status.indexed_count);
    let rows = read.open_table(ROWS).map_err(failure)?;
    let mut nodes = Vec::with_capacity(end.saturating_sub(start) as usize);
    let mut bytes_total = 0_u64;
    let envelope = CommitRange {
        snapshot: status.snapshot.clone(),
        start,
        nodes: Vec::new(),
        indexed_count: status.indexed_count,
        is_complete: status.is_complete,
    };
    let mut json_bytes = serde_json::to_vec(&envelope).map_err(failure)?.len();
    let mut limited = false;
    if start < end {
        let mut expected = start;
        for record in rows.range((key.as_slice(), start)..(key.as_slice(), end)).map_err(failure)? {
            let (row_key, value) = record.map_err(failure)?;
            let (namespace, ordinal) = row_key.value();
            if namespace != key.as_slice() || ordinal != expected {
                return Err(failure("commit index row is missing or out of order"));
            }
            bytes_total += value.value().len() as u64;
            if bytes_total > MAX_BATCH_BYTES {
                return Err(failure("commit range exceeds byte budget"));
            }
            let node: CommitNode = decode(value.value(), MAX_NODE_BYTES)?;
            let node_bytes = serde_json::to_vec(&node).map_err(failure)?.len();
            if node_bytes > MAX_NODE_JSON_BYTES {
                return Err(failure("commit node exceeds JSON byte budget"));
            }
            let next_bytes = json_bytes + node_bytes + usize::from(!nodes.is_empty());
            if next_bytes > MAX_RANGE_JSON_BYTES {
                if nodes.is_empty() {
                    return Err(failure("commit range envelope exceeds byte budget"));
                }
                limited = true;
                break;
            }
            json_bytes = next_bytes;
            nodes.push(node);
            expected += 1;
        }
        if expected != end && !limited {
            return Err(failure("commit index row is missing"));
        }
    }
    Ok(CommitRange {
        snapshot: status.snapshot,
        start,
        nodes,
        indexed_count: status.indexed_count,
        is_complete: status.is_complete,
    })
}

pub fn finish_commit_index(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
) -> Result<CommitIndexStatus, Error> {
    let key = key(repo_id)?;
    let write = db.begin_write().map_err(failure)?;
    let status;
    {
        let mut metadata = write.open_table(META).map_err(failure)?;
        let mut current: CommitIndexStatus = {
            let value = metadata
                .get(key.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("commit index has not begun"))?;
            decode(value.value(), MAX_METADATA_BYTES)?
        };
        require_snapshot(&current, snapshot)?;
        let mut rows = write.open_table(ROWS).map_err(failure)?;
        let mut removed_bytes = 0_u64;
        rows.retain_in(
            (key.as_slice(), current.indexed_count)..=(key.as_slice(), u64::MAX),
            |_, bytes| {
                removed_bytes = removed_bytes.saturating_add(bytes.len() as u64);
                false
            },
        )
        .map_err(failure)?;
        let mut budgets = write.open_table(BYTES).map_err(failure)?;
        let used = budgets
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index byte accounting missing"))?
            .value();
        let remaining = used
            .checked_sub(removed_bytes)
            .ok_or_else(|| failure("commit index byte accounting underflow"))?;
        budgets.insert(key.as_slice(), remaining).map_err(failure)?;
        current.is_complete = true;
        let bytes = encode(&current, MAX_METADATA_BYTES)?;
        metadata.insert(key.as_slice(), bytes.as_slice()).map_err(failure)?;
        status = current;
    }
    write.commit().map_err(failure)?;
    Ok(status)
}
