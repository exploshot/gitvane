use crate::error::store_err;

use bincode::Options;
use redb::{Database, ReadableTable, ReadableTableMetadata};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{CommitIndexStatus, CommitNode, CommitRange};

use crate::schema::{
    COMMIT_INDEX_BYTES as BYTES, COMMIT_INDEX_META as META, COMMIT_INDEX_POSITIONS as POSITIONS,
    COMMIT_INDEX_ROWS as ROWS, OLD_COMMIT_INDEX_META, OLD_COMMIT_INDEX_ROWS,
};
pub const COMMIT_INDEX_MAX_BYTES: u64 = 512 * 1024 * 1024;
pub const COMMIT_INDEX_MAX_NAMESPACES: u64 = 8;
pub const COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES: u64 = 192 * 1024 * 1024;
pub const COMMIT_INDEX_AGGREGATE_BUDGET_BYTES: u64 =
    COMMIT_INDEX_MAX_NAMESPACES * COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES;
const _: () = assert!(COMMIT_INDEX_MAX_NAMESPACES > 1);
const _: () = assert!(COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES <= COMMIT_INDEX_MAX_BYTES);
const _: () = assert!(COMMIT_INDEX_MAX_BYTES <= COMMIT_INDEX_AGGREGATE_BUDGET_BYTES);
const _: () = assert!(
    COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
        == COMMIT_INDEX_MAX_NAMESPACES * COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES
);
const MAX_RANGE_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_NODE_JSON_BYTES: usize = 1024 * 1024;
pub const COMMIT_INDEX_MAX_RANGE: u32 = 5_000;
pub const COMMIT_INDEX_MAX_CHUNK: usize = 10_000;
const MAX_NODE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_BATCH_BYTES: u64 = 67_108_864;
const MAX_METADATA_BYTES: u64 = 4_096;
const MAX_SNAPSHOT_BYTES: usize = 1_024;
const MAX_REPOSITORY_BYTES: usize = 16_384;

pub fn commit_index_identity(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

const COMMIT_INDEX_OPERATION: &str = "commit_index";
const COMMIT_INDEX_SUBJECT: &str = "commit_index_v2";

fn key(repo_id: &str) -> Result<[u8; 32], Error> {
    if repo_id.is_empty() || repo_id.len() > MAX_REPOSITORY_BYTES {
        return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
            "invalid repository identity length",
        ));
    }
    Ok(Sha256::digest(repo_id.as_bytes()).into())
}

fn validate_snapshot(snapshot: &str) -> Result<(), Error> {
    if snapshot.is_empty() || snapshot.len() > MAX_SNAPSHOT_BYTES {
        return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
            "invalid commit snapshot length",
        ));
    }
    Ok(())
}

fn encode<T: serde::Serialize>(value: &T, limit: u64) -> Result<Vec<u8>, Error> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit)
        .serialize(value)
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8], limit: u64) -> Result<T, Error> {
    if bytes.len() as u64 > limit {
        return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
            "commit index record exceeds decode budget",
        ));
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))
}

fn require_snapshot(status: &CommitIndexStatus, snapshot: &str) -> Result<(), Error> {
    validate_snapshot(snapshot)?;
    if status.snapshot != snapshot {
        return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
            "commit index snapshot is stale",
        ));
    }
    Ok(())
}

pub fn begin_commit_index(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
) -> Result<CommitIndexStatus, Error> {
    begin_commit_index_with_checkpoint(db, repo_id, snapshot, || Ok(()))
}

pub fn begin_commit_index_with_checkpoint<C>(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    mut checkpoint: C,
) -> Result<CommitIndexStatus, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let key = key(repo_id)?;
    validate_snapshot(snapshot)?;
    let status =
        CommitIndexStatus { snapshot: snapshot.into(), indexed_count: 0, is_complete: false };
    let bytes = encode(&status, MAX_METADATA_BYTES)?;
    checkpoint()?;
    evict_commit_index_over_namespace_cap(db, &key, &mut checkpoint)?;
    evict_commit_index_if_full(db, &key, &mut checkpoint)?;
    evict_commit_index_over_aggregate(db, &key, &mut checkpoint)?;
    checkpoint()?;
    let write =
        db.begin_write().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    {
        write
            .delete_table(OLD_COMMIT_INDEX_ROWS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        write
            .delete_table(OLD_COMMIT_INDEX_META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        write.open_table(ROWS).map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let mut budgets = write
            .open_table(BYTES)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let mut positions = write
            .open_table(POSITIONS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let mut metadata = write
            .open_table(META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let replacing = metadata
            .get(key.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .is_some();
        if !replacing
            && metadata.len().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                >= COMMIT_INDEX_MAX_NAMESPACES
        {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index capacity changed; retry initialization",
            ));
        }
        if let Some(value) = metadata
            .get(key.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        {
            let existing: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
            if existing.snapshot == snapshot {
                return Ok(existing);
            }
        }
        positions
            .insert((key.as_slice(), ""), 0)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        if !replacing {
            budgets
                .insert(key.as_slice(), 0)
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        }
        metadata
            .insert(key.as_slice(), bytes.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    }
    write.commit().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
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
        return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
            "commit index chunk must contain 1 through 10000 nodes",
        ));
    }
    let mut encoded = Vec::with_capacity(nodes.len());
    let mut bytes_total = 0_u64;
    for node in nodes {
        if serde_json::to_vec(node)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .len()
            > MAX_NODE_JSON_BYTES
        {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit node exceeds JSON byte budget",
            ));
        }
        let bytes = encode(node, MAX_NODE_BYTES)?;
        bytes_total += bytes.len() as u64 + node.sha.len() as u64 + 40;
        if bytes_total > MAX_BATCH_BYTES {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index chunk exceeds byte budget",
            ));
        }
        encoded.push(bytes);
    }
    make_room_for_append(db, &key, snapshot, bytes_total)?;
    let write =
        db.begin_write().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let status;
    {
        let mut metadata = write
            .open_table(META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let mut current: CommitIndexStatus = {
            let value = metadata
                .get(key.as_slice())
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                .ok_or_else(|| {
                    store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                        "commit index has not begun",
                    )
                })?;
            decode(value.value(), MAX_METADATA_BYTES)?
        };
        require_snapshot(&current, snapshot)?;
        if current.is_complete || start != current.indexed_count {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index append is not the next incomplete range",
            ));
        }
        let end = start.checked_add(nodes.len() as u64).ok_or_else(|| {
            store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)("commit index ordinal overflow")
        })?;
        let mut budgets = write
            .open_table(BYTES)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let used = budgets
            .get(key.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .ok_or_else(|| {
                store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index byte accounting missing",
                )
            })?
            .value();
        let reserved = other_namespace_bytes(&budgets, key.as_slice())?;
        let mut total = used;
        let mut rows = write
            .open_table(ROWS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let mut positions = write
            .open_table(POSITIONS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let covered = positions
            .get((key.as_slice(), ""))
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .map(|value| value.value());
        for (offset, bytes) in encoded.iter().enumerate() {
            let ordinal = start + offset as u64;
            if let Some(old) = rows
                .remove((key.as_slice(), ordinal))
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            {
                total = total.checked_sub(old.value().len() as u64).ok_or_else(|| {
                    store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                        "commit index byte accounting underflow",
                    )
                })?;
                let node: CommitNode = decode(old.value(), MAX_NODE_BYTES)?;
                let old_position = positions
                    .get((key.as_slice(), node.sha.as_str()))
                    .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                    .map(|value| value.value());
                if old_position == Some(ordinal) {
                    positions
                        .remove((key.as_slice(), node.sha.as_str()))
                        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
                    total = total.checked_sub(node.sha.len() as u64 + 40).ok_or_else(|| {
                        store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                            "commit index byte accounting underflow",
                        )
                    })?;
                }
            }
            rows.insert((key.as_slice(), ordinal), bytes.as_slice())
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
            let previous = positions
                .insert((key.as_slice(), nodes[offset].sha.as_str()), ordinal)
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
            let added = bytes.len() as u64
                + if previous.is_none() { nodes[offset].sha.len() as u64 + 40 } else { 0 };
            total = total
                .checked_add(added)
                .filter(|total| *total <= COMMIT_INDEX_MAX_BYTES)
                .ok_or_else(|| {
                    store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                        "commit index namespace exceeds byte budget",
                    )
                })?;
            let aggregate = total.checked_add(reserved).ok_or_else(|| {
                store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index aggregate byte accounting overflow",
                )
            })?;
            if aggregate > COMMIT_INDEX_AGGREGATE_BUDGET_BYTES {
                return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index cache exceeds aggregate byte budget",
                ));
            }
        }
        if start == 0 || covered == Some(start) {
            positions
                .insert((key.as_slice(), ""), end)
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        }
        budgets
            .insert(key.as_slice(), total)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        current.indexed_count = end;
        let bytes = encode(&current, MAX_METADATA_BYTES)?;
        metadata
            .insert(key.as_slice(), bytes.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        status = current;
    }
    write.commit().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    Ok(status)
}

pub fn get_commit_index_status(
    db: &Database,
    repo_id: &str,
) -> Result<Option<CommitIndexStatus>, Error> {
    let key = key(repo_id)?;
    let read = db.begin_read().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let metadata = match read.open_table(META) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(error)),
    };
    let status = metadata
        .get(key.as_slice())
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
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
        return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
            "commit range must request 1 through 5000 nodes",
        ));
    }
    let read = db.begin_read().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let metadata =
        read.open_table(META).map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let value = metadata
        .get(key.as_slice())
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        .ok_or_else(|| {
            store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)("commit index has not begun")
        })?;
    let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
    require_snapshot(&status, snapshot)?;
    let end = start.saturating_add(u64::from(count)).min(status.indexed_count);
    let rows =
        read.open_table(ROWS).map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let mut nodes = Vec::with_capacity(end.saturating_sub(start) as usize);
    let mut bytes_total = 0_u64;
    let envelope = CommitRange {
        snapshot: status.snapshot.clone(),
        start,
        nodes: Vec::new(),
        indexed_count: status.indexed_count,
        is_complete: status.is_complete,
    };
    let mut json_bytes = serde_json::to_vec(&envelope)
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        .len();
    let mut limited = false;
    if start < end {
        let mut expected = start;
        for record in rows
            .range((key.as_slice(), start)..(key.as_slice(), end))
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        {
            let (row_key, value) =
                record.map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
            let (namespace, ordinal) = row_key.value();
            if namespace != key.as_slice() || ordinal != expected {
                return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index row is missing or out of order",
                ));
            }
            bytes_total += value.value().len() as u64;
            if bytes_total > MAX_BATCH_BYTES {
                return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit range exceeds byte budget",
                ));
            }
            let node: CommitNode = decode(value.value(), MAX_NODE_BYTES)?;
            let node_bytes = serde_json::to_vec(&node)
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                .len();
            if node_bytes > MAX_NODE_JSON_BYTES {
                return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit node exceeds JSON byte budget",
                ));
            }
            let next_bytes = json_bytes + node_bytes + usize::from(!nodes.is_empty());
            if next_bytes > MAX_RANGE_JSON_BYTES {
                if nodes.is_empty() {
                    return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                        "commit range envelope exceeds byte budget",
                    ));
                }
                limited = true;
                break;
            }
            json_bytes = next_bytes;
            nodes.push(node);
            expected += 1;
        }
        if expected != end && !limited {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index row is missing",
            ));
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
    let write =
        db.begin_write().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let status;
    {
        let mut metadata = write
            .open_table(META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let mut current: CommitIndexStatus = {
            let value = metadata
                .get(key.as_slice())
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                .ok_or_else(|| {
                    store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                        "commit index has not begun",
                    )
                })?;
            decode(value.value(), MAX_METADATA_BYTES)?
        };
        require_snapshot(&current, snapshot)?;
        let mut positions = write
            .open_table(POSITIONS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let coverage = positions
            .get((key.as_slice(), ""))
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .map(|value| value.value());
        if let Some(coverage) = coverage {
            positions
                .insert((key.as_slice(), ""), coverage.min(current.indexed_count))
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        }
        current.is_complete = true;
        let bytes = encode(&current, MAX_METADATA_BYTES)?;
        metadata
            .insert(key.as_slice(), bytes.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        status = current;
    }
    write.commit().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    Ok(status)
}

pub fn get_commit_position<C>(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    sha: &str,
    mut checkpoint: C,
) -> Result<Option<u64>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)("invalid commit SHA"));
    }
    let sha = sha.to_ascii_lowercase();
    checkpoint()?;
    let key = key(repo_id)?;
    let (candidate, covered, indexed) = {
        let read =
            db.begin_read().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let metadata = read
            .open_table(META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let value = metadata
            .get(key.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .ok_or_else(|| {
                store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index has not begun",
                )
            })?;
        let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
        require_snapshot(&status, snapshot)?;
        let lookup = match read.open_table(POSITIONS) {
            Ok(table) => {
                let candidate = table
                    .get((key.as_slice(), sha.as_str()))
                    .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                    .map(|value| value.value());
                let covered = table
                    .get((key.as_slice(), ""))
                    .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                    .map(|value| value.value());
                (candidate, covered, status.indexed_count)
            }
            Err(redb::TableError::TableDoesNotExist(_)) => (None, None, status.indexed_count),
            Err(error) => {
                return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(error))
            }
        };
        lookup
    };
    if let Some(position) = candidate.filter(|position| *position < indexed) {
        checkpoint()?;
        let range = get_commit_range(db, repo_id, snapshot, position, 1)?;
        if range.nodes.first().is_some_and(|node| node.sha == sha) {
            return Ok(Some(position));
        }
    }
    let mut start = covered.map_or(0, |count| count.min(indexed));
    while start < indexed {
        checkpoint()?;
        let read =
            db.begin_read().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let metadata = read
            .open_table(META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let value = metadata
            .get(key.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .ok_or_else(|| {
                store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index has not begun",
                )
            })?;
        let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
        require_snapshot(&status, snapshot)?;
        let rows = read
            .open_table(ROWS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let end = start.saturating_add(u64::from(COMMIT_INDEX_MAX_RANGE)).min(indexed);
        for record in rows
            .range((key.as_slice(), start)..(key.as_slice(), end))
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        {
            checkpoint()?;
            let (row_key, value) =
                record.map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
            if row_key.value() != (key.as_slice(), start) {
                return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index row is missing or out of order",
                ));
            }
            let node: CommitNode = decode(value.value(), MAX_NODE_BYTES)?;
            if node.sha == sha {
                return Ok(Some(start));
            }
            start += 1;
        }
        if start != end {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index row is missing",
            ));
        }
    }
    checkpoint()?;
    let current = get_commit_index_status(db, repo_id)?.ok_or_else(|| {
        store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)("commit index has not begun")
    })?;
    require_snapshot(&current, snapshot)?;
    Ok(None)
}

pub fn cleanup_commit_index_batch(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
) -> Result<bool, Error> {
    cleanup_commit_index_key(db, &key(repo_id)?, Some(snapshot))
}

fn cleanup_commit_index_key(
    db: &Database,
    key: &[u8; 32],
    snapshot: Option<&str>,
) -> Result<bool, Error> {
    let write =
        db.begin_write().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let more;
    {
        let metadata = write
            .open_table(META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let value = metadata
            .get(key.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let start = if let Some(snapshot) = snapshot {
            let value = value.ok_or_else(|| {
                store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index has not begun",
                )
            })?;
            let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
            require_snapshot(&status, snapshot)?;
            if !status.is_complete {
                return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "cannot reclaim an incomplete history index",
                ));
            }
            status.indexed_count
        } else {
            if value.is_some() {
                return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "evicted history index was reopened",
                ));
            }
            0
        };
        let mut rows = write
            .open_table(ROWS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let ordinals = rows
            .range((key.as_slice(), start)..=(key.as_slice(), u64::MAX))
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .take(256)
            .map(|item| item.map(|(key, _)| key.value().1))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        more = ordinals.len() == 256;
        let mut positions = write
            .open_table(POSITIONS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let mut removed = 0u64;
        for ordinal in ordinals {
            let old = rows
                .remove((key.as_slice(), ordinal))
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                .ok_or_else(|| {
                    store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                        "commit cleanup row disappeared",
                    )
                })?;
            removed += old.value().len() as u64;
            let node: CommitNode = decode(old.value(), MAX_NODE_BYTES)?;
            let position = positions
                .get((key.as_slice(), node.sha.as_str()))
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                .map(|value| value.value());
            if position == Some(ordinal) {
                positions
                    .remove((key.as_slice(), node.sha.as_str()))
                    .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
                removed += node.sha.len() as u64 + 40;
            }
        }
        let mut budgets = write
            .open_table(BYTES)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let used = budgets
            .get(key.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .ok_or_else(|| {
                store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                    "commit index byte accounting missing",
                )
            })?
            .value();
        let remaining = used.checked_sub(removed).ok_or_else(|| {
            store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index byte accounting underflow",
            )
        })?;
        budgets
            .insert(key.as_slice(), remaining)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    }
    write.commit().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    Ok(more)
}

#[derive(Clone, Copy)]
enum CommitIndexPressure {
    NamespaceCount,
    AggregateBytes,
    NamespaceCap,
    AppendBytes { required: u64 },
}

fn commit_index_append_projection(
    db: &Database,
    incoming: &[u8],
    snapshot: &str,
    batch_bytes: u64,
) -> Result<(u64, u64), Error> {
    let read = db.begin_read().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let metadata = match read.open_table(META) {
        Ok(metadata) => metadata,
        Err(redb::TableError::TableDoesNotExist(_)) => {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index has not begun",
            ))
        }
        Err(error) => return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(error)),
    };
    let value = metadata
        .get(incoming)
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        .ok_or_else(|| {
            store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)("commit index has not begun")
        })?;
    let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
    require_snapshot(&status, snapshot)?;
    let budgets = match read.open_table(BYTES) {
        Ok(budgets) => budgets,
        Err(redb::TableError::TableDoesNotExist(_)) => {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index has not begun",
            ))
        }
        Err(error) => return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(error)),
    };
    let used = budgets
        .get(incoming)
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        .map(|charge| charge.value())
        .ok_or_else(|| {
            store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index byte accounting missing",
            )
        })?;
    let required = used.checked_add(batch_bytes).ok_or_else(|| {
        store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
            "commit index namespace byte projection overflow",
        )
    })?;
    let reserved = other_namespace_bytes(&budgets, incoming)?;
    Ok((required, reserved))
}

fn make_room_for_append(
    db: &Database,
    incoming: &[u8; 32],
    snapshot: &str,
    batch_bytes: u64,
) -> Result<(), Error> {
    let (required, reserved) =
        commit_index_append_projection(db, incoming.as_slice(), snapshot, batch_bytes)?;
    if required > COMMIT_INDEX_MAX_BYTES {
        return Ok(());
    }
    let projected = reserved.checked_add(required).ok_or_else(|| {
        store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
            "commit index aggregate projection overflow",
        )
    })?;
    if projected <= COMMIT_INDEX_AGGREGATE_BUDGET_BYTES {
        return Ok(());
    }
    let mut checkpoint = || Ok(());
    evict_commit_index_for_append(db, incoming, required, &mut checkpoint)
}

fn other_namespace_bytes<T>(budgets: &T, excluded: &[u8]) -> Result<u64, Error>
where
    T: ReadableTable<&'static [u8], u64>,
{
    let mut total = 0_u64;
    for record in budgets.iter().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))? {
        let (namespace, used) =
            record.map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        if namespace.value() == excluded {
            continue;
        }
        total = total.checked_add(used.value()).ok_or_else(|| {
            store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index aggregate byte accounting overflow",
            )
        })?;
    }
    Ok(total)
}

fn namespace_bytes<T>(budgets: &T, namespace: &[u8]) -> Result<u64, Error>
where
    T: ReadableTable<&'static [u8], u64>,
{
    Ok(budgets
        .get(namespace)
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        .map_or(0, |used| used.value()))
}

fn namespace_count_victim<T>(metadata: &T) -> Result<[u8; 32], Error>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut entries =
        metadata.iter().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let (key, _) = entries
        .next()
        .ok_or_else(|| {
            store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "commit index namespace accounting is inconsistent",
            )
        })?
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    <[u8; 32]>::try_from(key.value())
        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))
}

fn aggregate_bytes_victim<T>(metadata: &T, incoming: &[u8; 32]) -> Result<Option<[u8; 32]>, Error>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut incomplete = None;
    for record in
        metadata.iter().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
    {
        let (namespace, value) =
            record.map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        if namespace.value() == incoming.as_slice() {
            continue;
        }
        let candidate = <[u8; 32]>::try_from(namespace.value())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
        if status.is_complete {
            return Ok(Some(candidate));
        }
        if incomplete.is_none() {
            incomplete = Some(candidate);
        }
    }
    Ok(incomplete)
}

fn evict_commit_index_if_full<C>(
    db: &Database,
    incoming: &[u8; 32],
    checkpoint: &mut C,
) -> Result<(), Error>
where
    C: FnMut() -> Result<(), Error>,
{
    while evict_one_commit_index(db, incoming, CommitIndexPressure::NamespaceCount, checkpoint)? {}
    Ok(())
}

fn evict_commit_index_over_aggregate<C>(
    db: &Database,
    incoming: &[u8; 32],
    checkpoint: &mut C,
) -> Result<(), Error>
where
    C: FnMut() -> Result<(), Error>,
{
    while evict_one_commit_index(db, incoming, CommitIndexPressure::AggregateBytes, checkpoint)? {}
    Ok(())
}

fn evict_commit_index_over_namespace_cap<C>(
    db: &Database,
    incoming: &[u8; 32],
    checkpoint: &mut C,
) -> Result<(), Error>
where
    C: FnMut() -> Result<(), Error>,
{
    while evict_one_commit_index(db, incoming, CommitIndexPressure::NamespaceCap, checkpoint)? {}
    Ok(())
}

fn evict_commit_index_for_append<C>(
    db: &Database,
    incoming: &[u8; 32],
    required: u64,
    checkpoint: &mut C,
) -> Result<(), Error>
where
    C: FnMut() -> Result<(), Error>,
{
    while evict_one_commit_index(
        db,
        incoming,
        CommitIndexPressure::AppendBytes { required },
        checkpoint,
    )? {}
    Ok(())
}

fn evict_one_commit_index<C>(
    db: &Database,
    incoming: &[u8; 32],
    pressure: CommitIndexPressure,
    checkpoint: &mut C,
) -> Result<bool, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let write =
        db.begin_write().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    let victim;
    {
        let mut metadata = write
            .open_table(META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let budgets = write
            .open_table(BYTES)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        let mut orphan = None;
        for record in
            budgets.iter().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
        {
            let (key, _) =
                record.map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
            if metadata
                .get(key.value())
                .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                .is_none()
            {
                orphan = Some(
                    <[u8; 32]>::try_from(key.value())
                        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?,
                );
                break;
            }
        }
        if let Some(orphan) = orphan {
            victim = orphan;
        } else {
            match pressure {
                CommitIndexPressure::NamespaceCount => {
                    if metadata
                        .get(incoming.as_slice())
                        .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                        .is_some()
                        || metadata
                            .len()
                            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
                            < COMMIT_INDEX_MAX_NAMESPACES
                    {
                        return Ok(false);
                    }
                    victim = namespace_count_victim(&metadata)?;
                }
                CommitIndexPressure::AggregateBytes => {
                    let reserved = other_namespace_bytes(&budgets, incoming.as_slice())?;
                    let incoming_bytes = namespace_bytes(&budgets, incoming.as_slice())?;
                    let projected = reserved
                        .checked_add(incoming_bytes.max(COMMIT_INDEX_NAMESPACE_WORKING_SET_BYTES))
                        .ok_or_else(|| {
                            store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                                "commit index aggregate projection overflow",
                            )
                        })?;
                    if projected <= COMMIT_INDEX_AGGREGATE_BUDGET_BYTES {
                        return Ok(false);
                    }
                    let Some(candidate) = aggregate_bytes_victim(&metadata, incoming)? else {
                        return Ok(false);
                    };
                    victim = candidate;
                }
                CommitIndexPressure::NamespaceCap => {
                    if namespace_bytes(&budgets, incoming.as_slice())? <= COMMIT_INDEX_MAX_BYTES {
                        return Ok(false);
                    }
                    victim = *incoming;
                }
                CommitIndexPressure::AppendBytes { required } => {
                    let reserved = other_namespace_bytes(&budgets, incoming.as_slice())?;
                    let projected = reserved.checked_add(required).ok_or_else(|| {
                        store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                            "commit index aggregate projection overflow",
                        )
                    })?;
                    if projected <= COMMIT_INDEX_AGGREGATE_BUDGET_BYTES {
                        return Ok(false);
                    }
                    let Some(candidate) = aggregate_bytes_victim(&metadata, incoming)? else {
                        return Ok(false);
                    };
                    victim = candidate;
                }
            }
        }
        metadata
            .remove(victim.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    }
    write.commit().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    loop {
        checkpoint()?;
        if !cleanup_commit_index_key(db, &victim, None)? {
            break;
        }
        std::thread::yield_now();
    }
    let write =
        db.begin_write().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    {
        let metadata = write
            .open_table(META)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        if metadata
            .get(victim.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .is_some()
        {
            return Err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(
                "evicted history index was reopened",
            ));
        }
        write
            .open_table(POSITIONS)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .remove((victim.as_slice(), ""))
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
        write
            .open_table(BYTES)
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?
            .remove(victim.as_slice())
            .map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    }
    write.commit().map_err(store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT))?;
    Ok(true)
}
