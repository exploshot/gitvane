use redb::ReadableDatabase;
use redb::{Database, ReadTransaction, ReadableTable, ReadableTableMetadata};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{CommitIndexStatus, CommitNode, CommitRange, GraphLayoutEdge, GraphLayoutRow};
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};

use crate::schema::{
    COMMIT_INDEX_BYTES as BYTES, COMMIT_INDEX_LAYOUT as LAYOUT, COMMIT_INDEX_META as META,
    COMMIT_INDEX_NODES as NODES, COMMIT_INDEX_PIN_COVERAGE as PIN_COVERAGE,
    COMMIT_INDEX_PIN_LAYOUT as PIN_LAYOUT, COMMIT_INDEX_POSITIONS as POSITIONS,
    COMMIT_INDEX_ROW_ORDER as ROW_ORDER, COMMIT_INDEX_ROW_ORIGIN as ROW_ORIGIN,
    COMMIT_INDEX_ROWS as ROWS, COMMIT_INDEX_TIPS as TIPS,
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
pub const MAX_RANGE_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_NODE_JSON_BYTES: usize = 1024 * 1024;
const JSON_SEPARATOR_BYTES: usize = 2;
const JSON_ESCAPE_EXPANSION_FACTOR: usize = 6;
const JSON_ROW_FIELD_NAME_BYTES: usize = 1024;
pub const COMMIT_INDEX_MAX_RANGE: u32 = 5_000;
pub const COMMIT_INDEX_MAX_CHUNK: usize = 10_000;
const MAX_NODE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_BATCH_BYTES: u64 = 67_108_864;
const MAX_METADATA_BYTES: u64 = 4_096;
const MAX_TIPS_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 1_024;
const MAX_REPOSITORY_BYTES: usize = 16_384;
const PIN_KEY_BYTES: usize = 64;
const PIN_ROW_KEY_BYTES: usize = PIN_KEY_BYTES + 8;
const PIN_EVICTION_BATCH: usize = 256;
const COMMIT_INDEX_CLEANUP_BATCH: usize = 256;
const POSITION_RANGE_END: &str = "\u{10ffff}";
const POSITION_COVERAGE_SENTINEL: u64 = 1;
const INDEX_KEY_ACCOUNTING_BYTES: u64 = 40;
const ROW_ORIGIN_CENTER: u64 = u64::MAX / 2;
const MAX_ROW_ORDER_BYTES: u64 = 32 * 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
struct RowSpan {
    first: u64,
    len: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RowOrder {
    spans: Vec<RowSpan>,
    next: u64,
}

impl RowOrder {
    fn physical(&self, ordinal: u64) -> Result<u64, Error> {
        let mut offset = ordinal;
        for span in &self.spans {
            if offset < span.len {
                return physical_row(span.first, offset);
            }
            offset -= span.len;
        }
        Err(failure("commit row is outside its order"))
    }

    fn runs(&self, start: u64, end: u64) -> Result<Vec<(u64, u64)>, Error> {
        let mut runs = Vec::new();
        let mut covered = 0_u64;
        let mut span_start = 0_u64;
        for span in &self.spans {
            let span_end = span_start
                .checked_add(span.len)
                .ok_or_else(|| failure("commit row ordinal overflow"))?;
            let from = start.max(span_start);
            let to = end.min(span_end);
            if from < to {
                runs.push((physical_row(span.first, from - span_start)?, to - from));
                covered += to - from;
            }
            span_start = span_end;
        }
        if covered != end.saturating_sub(start) {
            return Err(failure("commit row is outside its order"));
        }
        Ok(runs)
    }

    fn logical(&self, physical: u64) -> Result<Option<u64>, Error> {
        let mut ordinal = 0_u64;
        for span in &self.spans {
            let end = physical_row(span.first, span.len)?;
            if physical >= span.first && physical < end {
                return Ok(Some(
                    ordinal
                        .checked_add(physical - span.first)
                        .ok_or_else(|| failure("commit row order overflow"))?,
                ));
            }
            ordinal = ordinal
                .checked_add(span.len)
                .ok_or_else(|| failure("commit row order overflow"))?;
        }
        Ok(None)
    }

    fn count(&self) -> Result<u64, Error> {
        self.spans.iter().try_fold(0_u64, |count, span| {
            count.checked_add(span.len).ok_or_else(|| failure("commit row order overflow"))
        })
    }

    fn from_physical(physical: &[u64], next: u64) -> Result<Self, Error> {
        let mut spans: Vec<RowSpan> = Vec::new();
        for &row in physical {
            if let Some(last) = spans.last_mut()
                && physical_row(last.first, last.len)? == row
            {
                last.len =
                    last.len.checked_add(1).ok_or_else(|| failure("commit row order overflow"))?;
            } else {
                spans.push(RowSpan { first: row, len: 1 });
            }
        }
        Ok(Self { spans, next })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct CommitIndexTips {
    pub snapshot: String,
    pub tips: Vec<String>,
    pub shallow: Vec<String>,
}

struct ByteLimitWriter {
    bytes: usize,
    limit: usize,
    exceeded: bool,
}

impl Write for ByteLimitWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() > self.limit.saturating_sub(self.bytes) {
            self.exceeded = true;
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        self.bytes += buffer.len();
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ByteCounter(usize);

impl Write for ByteCounter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0 += buffer.len();
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn json_size<T: serde::Serialize>(value: &T) -> Result<usize, Error> {
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, value).map_err(failure)?;
    Ok(counter.0)
}

fn json_upper_bound(stored_bytes: usize) -> usize {
    stored_bytes * JSON_ESCAPE_EXPANSION_FACTOR + JSON_ROW_FIELD_NAME_BYTES
}

fn exact_json_total(
    envelope_bytes: usize,
    nodes: &[CommitNode],
    layout: &[GraphLayoutRow],
) -> Result<usize, Error> {
    let mut total = envelope_bytes;
    for (index, (node, row)) in nodes.iter().zip(layout).enumerate() {
        total += json_size(node)? + json_size(row)? + JSON_SEPARATOR_BYTES * usize::from(index > 0);
    }
    Ok(total)
}

fn node_json_exceeds_limit(node: &CommitNode) -> Result<bool, Error> {
    let mut writer = ByteLimitWriter { bytes: 0, limit: MAX_NODE_JSON_BYTES, exceeded: false };
    match serde_json::to_writer(&mut writer, node) {
        Ok(()) => Ok(false),
        Err(_) if writer.exceeded => Ok(true),
        Err(error) => Err(failure(error)),
    }
}

pub fn commit_index_identity(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

const COMMIT_INDEX_OPERATION: &str = "commit_index";
const COMMIT_INDEX_SUBJECT: &str = "commit_index_v3";

fn failure(error: impl std::fmt::Display) -> Error {
    crate::error::store_err(COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)(error)
}

pub(crate) fn begin_rebuildable_write(db: &Database) -> Result<redb::WriteTransaction, Error> {
    let mut write = db.begin_write().map_err(failure)?;
    write.set_durability(redb::Durability::None).map_err(failure)?;
    Ok(write)
}

fn key(repo_id: &str) -> Result<[u8; 32], Error> {
    if repo_id.is_empty() || repo_id.len() > MAX_REPOSITORY_BYTES {
        return Err(failure("invalid repository identity length"));
    }
    Ok(Sha256::digest(repo_id.as_bytes()).into())
}

#[cfg(feature = "test-support")]
pub fn corrupt_commit_index_status_for_test(db: &Database, repo_id: &str) -> Result<(), Error> {
    const INVALID_STATUS_BYTES: &[u8] = &[0xff];
    let repository_key = key(repo_id)?;
    let write = db.begin_write().map_err(failure)?;
    {
        let mut metadata = write.open_table(META).map_err(failure)?;
        metadata
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index status fixture is missing"))?;
        metadata.insert(repository_key.as_slice(), INVALID_STATUS_BYTES).map_err(failure)?;
    }
    write.commit().map_err(failure)
}

fn validate_snapshot(snapshot: &str) -> Result<(), Error> {
    if snapshot.is_empty() || snapshot.len() > MAX_SNAPSHOT_BYTES {
        return Err(failure("invalid commit snapshot length"));
    }
    Ok(())
}

fn encode<T: serde::Serialize>(value: &T, limit: u64) -> Result<Vec<u8>, Error> {
    crate::bounded_record_codec::encode(value, limit, COMMIT_INDEX_OPERATION, COMMIT_INDEX_SUBJECT)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8], limit: u64) -> Result<T, Error> {
    crate::bounded_record_codec::decode(
        bytes,
        limit,
        COMMIT_INDEX_OPERATION,
        COMMIT_INDEX_SUBJECT,
        "commit index record exceeds decode budget",
    )
}

fn row_oid(bytes: &[u8]) -> Result<&str, Error> {
    let oid = std::str::from_utf8(bytes).map_err(failure)?;
    if !matches!(oid.len(), 40 | 64)
        || !oid.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(failure("commit index row has invalid OID"));
    }
    Ok(oid)
}

fn validate_tips(overlay: &CommitIndexTips) -> Result<(), Error> {
    validate_snapshot(&overlay.snapshot)?;
    let mut unique = HashSet::new();
    for oid in &overlay.tips {
        row_oid(oid.as_bytes())?;
        if !unique.insert(oid) {
            return Err(failure("commit index tip is duplicated"));
        }
    }
    unique.clear();
    for oid in &overlay.shallow {
        row_oid(oid.as_bytes())?;
        if !unique.insert(oid) {
            return Err(failure("commit index shallow boundary is duplicated"));
        }
    }
    Ok(())
}

pub fn get_commit_index_tips(
    db: &Database,
    repo_id: &str,
) -> Result<Option<CommitIndexTips>, Error> {
    let repository_key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let table = match read.open_table(TIPS) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => return Err(failure(error)),
    };
    table
        .get(repository_key.as_slice())
        .map_err(failure)?
        .map(|value| {
            let overlay: CommitIndexTips = decode(value.value(), MAX_TIPS_BYTES)?;
            validate_tips(&overlay)?;
            Ok(overlay)
        })
        .transpose()
}

pub fn put_commit_index_tips(
    db: &Database,
    repo_id: &str,
    overlay: &CommitIndexTips,
) -> Result<(), Error> {
    validate_tips(overlay)?;
    let repository_key = key(repo_id)?;
    let write = db.begin_write().map_err(failure)?;
    {
        let metadata = write.open_table(META).map_err(failure)?;
        let status: CommitIndexStatus = decode(
            metadata
                .get(repository_key.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("commit index has not begun"))?
                .value(),
            MAX_METADATA_BYTES,
        )?;
        require_snapshot(&status, &overlay.snapshot)?;
        if !status.is_complete {
            return Err(failure("commit index tip overlay is incomplete"));
        }
        let mut tips = write.open_table(TIPS).map_err(failure)?;
        tips.insert(repository_key.as_slice(), encode(overlay, MAX_TIPS_BYTES)?.as_slice())
            .map_err(failure)?;
    }
    write.commit().map_err(failure)
}

pub fn get_repository_indexed_commit_nodes(
    db: &Database,
    repo_id: &str,
) -> Result<Vec<CommitNode>, Error> {
    let repository_key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let nodes = match read.open_table(NODES) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
        Err(error) => return Err(failure(error)),
    };
    let mut result = Vec::new();
    for record in nodes.range((repository_key.as_slice(), "")..).map_err(failure)? {
        let (node_key, value) = record.map_err(failure)?;
        let (namespace, oid) = node_key.value();
        if namespace != repository_key.as_slice() {
            break;
        }
        let node: CommitNode = decode(value.value(), MAX_NODE_BYTES)?;
        row_oid(oid.as_bytes())?;
        if node.sha != oid {
            return Err(failure("commit index node identity mismatch"));
        }
        result.push(node);
    }
    Ok(result)
}

fn require_snapshot(status: &CommitIndexStatus, snapshot: &str) -> Result<(), Error> {
    validate_snapshot(snapshot)?;
    if status.snapshot != snapshot {
        return Err(failure("commit index snapshot is stale"));
    }
    Ok(())
}

fn row_order(read: &ReadTransaction, repository_key: &[u8; 32]) -> Result<RowOrder, Error> {
    let table = read.open_table(ROW_ORDER).map_err(failure)?;
    let value = table
        .get(repository_key.as_slice())
        .map_err(failure)?
        .ok_or_else(|| failure("commit row order is missing"))?;
    decode(value.value(), MAX_ROW_ORDER_BYTES)
}

fn physical_row(origin: u64, ordinal: u64) -> Result<u64, Error> {
    origin.checked_add(ordinal).ok_or_else(|| failure("commit row ordinal overflow"))
}

fn logical_layout(mut row: GraphLayoutRow, ordinal: u64) -> Result<GraphLayoutRow, Error> {
    let shift = i128::from(ordinal) - row.row as i128;
    row.row = usize::try_from(ordinal).map_err(failure)?;
    for edge in &mut row.edges {
        edge.parent_row = usize::try_from(edge.parent_row as i128 + shift).map_err(failure)?;
    }
    Ok(row)
}

fn pin_key(snapshot: &str, pin: &str) -> Result<[u8; PIN_KEY_BYTES], Error> {
    validate_snapshot(snapshot)?;
    if !matches!(pin.len(), 40 | 64)
        || !pin.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(failure("invalid pinned commit SHA"));
    }
    let mut key = [0; PIN_KEY_BYTES];
    key[..32].copy_from_slice(&Sha256::digest(snapshot.as_bytes()));
    key[32..].copy_from_slice(&Sha256::digest(pin.as_bytes()));
    Ok(key)
}

fn pin_row_key(pin: &[u8; PIN_KEY_BYTES], ordinal: u64) -> [u8; PIN_ROW_KEY_BYTES] {
    let mut key = [0; PIN_ROW_KEY_BYTES];
    key[..PIN_KEY_BYTES].copy_from_slice(pin);
    key[PIN_KEY_BYTES..].copy_from_slice(&ordinal.to_be_bytes());
    key
}

fn read_pin_coverage(
    read: &ReadTransaction,
    key: &[u8; 32],
    pin: &[u8; PIN_KEY_BYTES],
) -> Result<u64, Error> {
    let coverage = match read.open_table(PIN_COVERAGE) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(0),
        Err(error) => return Err(failure(error)),
    };
    Ok(coverage
        .get((key.as_slice(), pin.as_slice()))
        .map_err(failure)?
        .map_or(0, |value| value.value()))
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
    let write = db.begin_write().map_err(failure)?;
    let mut resumed = None;
    {
        write.open_table(ROWS).map_err(failure)?;
        let mut origins = write.open_table(ROW_ORIGIN).map_err(failure)?;
        let mut order = write.open_table(ROW_ORDER).map_err(failure)?;
        write.open_table(NODES).map_err(failure)?;
        write.open_table(TIPS).map_err(failure)?;
        write.open_table(LAYOUT).map_err(failure)?;
        write.open_table(PIN_LAYOUT).map_err(failure)?;
        write.open_table(PIN_COVERAGE).map_err(failure)?;
        let mut budgets = write.open_table(BYTES).map_err(failure)?;
        let mut positions = write.open_table(POSITIONS).map_err(failure)?;
        let mut metadata = write.open_table(META).map_err(failure)?;
        let replacing = metadata.get(key.as_slice()).map_err(failure)?.is_some();
        if !replacing && metadata.len().map_err(failure)? >= COMMIT_INDEX_MAX_NAMESPACES {
            return Err(failure("commit index capacity changed; retry initialization"));
        }
        if let Some(value) = metadata.get(key.as_slice()).map_err(failure)? {
            let existing: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
            if existing.snapshot == snapshot {
                resumed = Some(existing);
            }
        }
        if resumed.is_none() {
            positions.insert((key.as_slice(), ""), 0).map_err(failure)?;
            origins.insert(key.as_slice(), ROW_ORIGIN_CENTER).map_err(failure)?;
            order
                .insert(
                    key.as_slice(),
                    encode(
                        &RowOrder { spans: Vec::new(), next: ROW_ORIGIN_CENTER },
                        MAX_ROW_ORDER_BYTES,
                    )?
                    .as_slice(),
                )
                .map_err(failure)?;
            if !replacing {
                budgets.insert(key.as_slice(), 0).map_err(failure)?;
            }
            metadata.insert(key.as_slice(), bytes.as_slice()).map_err(failure)?;
        }
    }
    write.commit().map_err(failure)?;
    match resumed {
        Some(existing) => Ok(existing),
        None => Ok(status),
    }
}

pub fn append_indexed_commits(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    nodes: &[CommitNode],
    layouts: &[GraphLayoutRow],
    resolved_edges: &[(u64, GraphLayoutEdge)],
) -> Result<CommitIndexStatus, Error> {
    let key = key(repo_id)?;
    if nodes.is_empty() || nodes.len() > COMMIT_INDEX_MAX_CHUNK {
        return Err(failure("commit index chunk must contain 1 through 10000 nodes"));
    }
    if layouts.len() != nodes.len() {
        return Err(failure("commit layout length differs from indexed nodes"));
    }
    let mut encoded = Vec::with_capacity(nodes.len());
    let mut encoded_layout = Vec::with_capacity(nodes.len());
    let mut bytes_total = 0_u64;
    for (offset, (node, layout)) in nodes.iter().zip(layouts).enumerate() {
        if layout.sha != node.sha || layout.row as u64 != start + offset as u64 {
            return Err(failure("commit layout row differs from indexed node"));
        }
        if node_json_exceeds_limit(node)? {
            return Err(failure("commit node exceeds JSON byte budget"));
        }
        let bytes = encode(node, MAX_NODE_BYTES)?;
        let layout_bytes = encode(layout, MAX_NODE_BYTES)?;
        bytes_total +=
            bytes.len() as u64 + layout_bytes.len() as u64 + (node.sha.len() * 2) as u64 + 80;
        if bytes_total > MAX_BATCH_BYTES {
            return Err(failure("commit index chunk exceeds byte budget"));
        }
        encoded.push(bytes);
        encoded_layout.push(layout_bytes);
    }
    for (_, edge) in resolved_edges {
        bytes_total = bytes_total
            .checked_add(encode(edge, MAX_NODE_BYTES)?.len() as u64)
            .ok_or_else(|| failure("commit layout byte projection overflow"))?;
        if bytes_total > MAX_BATCH_BYTES {
            return Err(failure("commit index chunk exceeds byte budget"));
        }
    }
    make_room_for_append(db, &key, snapshot, bytes_total)?;
    let write = begin_rebuildable_write(db)?;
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
        let reserved = other_namespace_bytes(&budgets, key.as_slice())?;
        let mut total = used;
        let mut rows = write.open_table(ROWS).map_err(failure)?;
        let mut node_records = write.open_table(NODES).map_err(failure)?;
        let mut layout_rows = write.open_table(LAYOUT).map_err(failure)?;
        let mut positions = write.open_table(POSITIONS).map_err(failure)?;
        let origins = write.open_table(ROW_ORIGIN).map_err(failure)?;
        let origin = origins
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit row origin is missing"))?
            .value();
        let covered =
            positions.get((key.as_slice(), "")).map_err(failure)?.map(|value| value.value());
        for (offset, bytes) in encoded.iter().enumerate() {
            let ordinal = start + offset as u64;
            let physical = physical_row(origin, ordinal)?;
            if let Some(old) = rows.remove((key.as_slice(), physical)).map_err(failure)? {
                total = total
                    .checked_sub(old.value().len() as u64)
                    .ok_or_else(|| failure("commit index byte accounting underflow"))?;
                let old_oid = row_oid(old.value())?;
                let old_position = positions
                    .get((key.as_slice(), old_oid))
                    .map_err(failure)?
                    .map(|value| value.value());
                if old_position == Some(physical) {
                    positions.remove((key.as_slice(), old_oid)).map_err(failure)?;
                    total = total
                        .checked_sub(old_oid.len() as u64 + INDEX_KEY_ACCOUNTING_BYTES)
                        .ok_or_else(|| failure("commit index byte accounting underflow"))?;
                }
            }
            if let Some(old) = layout_rows.remove((key.as_slice(), physical)).map_err(failure)? {
                total = total
                    .checked_sub(old.value().len() as u64)
                    .ok_or_else(|| failure("commit layout byte accounting underflow"))?;
            }
            let oid = nodes[offset].sha.as_str();
            let new_content = match node_records.get((key.as_slice(), oid)).map_err(failure)? {
                Some(existing) if existing.value() == bytes.as_slice() => false,
                Some(_) => return Err(failure("immutable commit OID has conflicting metadata")),
                None => true,
            };
            if new_content {
                node_records.insert((key.as_slice(), oid), bytes.as_slice()).map_err(failure)?;
            }
            rows.insert((key.as_slice(), physical), oid.as_bytes()).map_err(failure)?;
            layout_rows
                .insert((key.as_slice(), physical), encoded_layout[offset].as_slice())
                .map_err(failure)?;
            let previous = positions
                .insert((key.as_slice(), nodes[offset].sha.as_str()), physical)
                .map_err(failure)?;
            let added = oid.len() as u64
                + encoded_layout[offset].len() as u64
                + if previous.is_none() {
                    oid.len() as u64 + INDEX_KEY_ACCOUNTING_BYTES
                } else {
                    0
                }
                + if new_content {
                    bytes.len() as u64 + oid.len() as u64 + INDEX_KEY_ACCOUNTING_BYTES
                } else {
                    0
                };
            total = total
                .checked_add(added)
                .filter(|total| *total <= COMMIT_INDEX_MAX_BYTES)
                .ok_or_else(|| failure("commit index namespace exceeds byte budget"))?;
            let aggregate = total
                .checked_add(reserved)
                .ok_or_else(|| failure("commit index aggregate byte accounting overflow"))?;
            if aggregate > COMMIT_INDEX_AGGREGATE_BUDGET_BYTES {
                return Err(failure("commit index cache exceeds aggregate byte budget"));
            }
        }
        for (child, edge) in resolved_edges {
            if *child >= end || edge.parent_row as u64 >= end || *child >= edge.parent_row as u64 {
                return Err(failure("commit layout edge exceeds indexed extent"));
            }
            let parent_layout_bytes = layout_rows
                .get((key.as_slice(), physical_row(origin, edge.parent_row as u64)?))
                .map_err(failure)?
                .ok_or_else(|| failure("commit layout parent is missing"))?;
            let parent_layout: GraphLayoutRow =
                decode(parent_layout_bytes.value(), MAX_NODE_BYTES)?;
            drop(parent_layout_bytes);
            if parent_layout.sha != edge.parent_sha || parent_layout.lane != edge.parent_lane {
                return Err(failure("commit layout parent differs from indexed edge"));
            }
            let existing = layout_rows
                .get((key.as_slice(), physical_row(origin, *child)?))
                .map_err(failure)?
                .ok_or_else(|| failure("commit layout child is missing"))?;
            let mut row: GraphLayoutRow = decode(existing.value(), MAX_NODE_BYTES)?;
            let previous_bytes = existing.value().len() as u64;
            drop(existing);
            row.edges.push(edge.clone());
            let child_node_bytes = rows
                .get((key.as_slice(), physical_row(origin, *child)?))
                .map_err(failure)?
                .ok_or_else(|| failure("commit layout child node is missing"))?;
            let child_oid = row_oid(child_node_bytes.value())?;
            let child_content = node_records
                .get((key.as_slice(), child_oid))
                .map_err(failure)?
                .ok_or_else(|| failure("commit layout child content is missing"))?;
            let child_node: CommitNode = decode(child_content.value(), MAX_NODE_BYTES)?;
            if !child_node.parents.contains(&edge.parent_sha) {
                return Err(failure("commit layout edge is not a parent"));
            }
            row.edges.sort_by_key(|candidate| {
                child_node.parents.iter().position(|parent| parent == &candidate.parent_sha)
            });
            let updated = encode(&row, MAX_NODE_BYTES)?;
            total = total
                .checked_sub(previous_bytes)
                .and_then(|used| used.checked_add(updated.len() as u64))
                .filter(|used| *used <= COMMIT_INDEX_MAX_BYTES)
                .ok_or_else(|| failure("commit layout namespace exceeds byte budget"))?;
            if total
                .checked_add(reserved)
                .ok_or_else(|| failure("commit index aggregate byte accounting overflow"))?
                > COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
            {
                return Err(failure("commit layout aggregate exceeds byte budget"));
            }
            layout_rows
                .insert((key.as_slice(), physical_row(origin, *child)?), updated.as_slice())
                .map_err(failure)?;
        }
        if start == 0 || covered == Some(start) {
            positions.insert((key.as_slice(), ""), end).map_err(failure)?;
        }
        let mut orders = write.open_table(ROW_ORDER).map_err(failure)?;
        let mut order: RowOrder = decode(
            orders
                .get(key.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("commit row order is missing"))?
                .value(),
            MAX_ROW_ORDER_BYTES,
        )?;
        if order.count()? != start {
            return Err(failure("commit row order coverage differs"));
        }
        let first = physical_row(origin, start)?;
        if let Some(last) = order.spans.last_mut()
            && physical_row(last.first, last.len)? == first
        {
            last.len = last
                .len
                .checked_add(nodes.len() as u64)
                .ok_or_else(|| failure("commit row order overflow"))?;
        } else {
            order.spans.push(RowSpan { first, len: nodes.len() as u64 });
        }
        order.next = order.next.max(physical_row(origin, end)?);
        orders
            .insert(key.as_slice(), encode(&order, MAX_ROW_ORDER_BYTES)?.as_slice())
            .map_err(failure)?;
        budgets.insert(key.as_slice(), total).map_err(failure)?;
        current.indexed_count = end;
        let bytes = encode(&current, MAX_METADATA_BYTES)?;
        metadata.insert(key.as_slice(), bytes.as_slice()).map_err(failure)?;
        status = current;
    }
    write.commit().map_err(failure)?;
    Ok(status)
}

pub fn append_pinned_layout(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    pin: &str,
    start: u64,
    layouts: &[GraphLayoutRow],
    resolved_edges: &[(u64, GraphLayoutEdge)],
) -> Result<u64, Error> {
    let key = key(repo_id)?;
    let pin = pin_key(snapshot, pin)?;
    if layouts.is_empty() || layouts.len() > COMMIT_INDEX_MAX_CHUNK {
        return Err(failure("pinned layout chunk size is invalid"));
    }
    let end = start
        .checked_add(layouts.len() as u64)
        .ok_or_else(|| failure("pinned layout ordinal overflow"))?;
    let mut encoded = Vec::with_capacity(layouts.len());
    let mut projected = 0_u64;
    for (offset, row) in layouts.iter().enumerate() {
        if row.row as u64 != start + offset as u64 {
            return Err(failure("pinned layout row is out of order"));
        }
        let bytes = encode(row, MAX_NODE_BYTES)?;
        projected = projected
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| failure("pinned layout byte projection overflow"))?;
        encoded.push(bytes);
    }
    for (_, edge) in resolved_edges {
        projected = projected
            .checked_add(encode(edge, MAX_NODE_BYTES)?.len() as u64)
            .ok_or_else(|| failure("pinned layout byte projection overflow"))?;
    }
    if projected > MAX_BATCH_BYTES {
        return Err(failure("pinned layout chunk exceeds byte budget"));
    }
    make_room_for_append(db, &key, snapshot, projected)?;
    let write = db.begin_write().map_err(failure)?;
    {
        let metadata = write.open_table(META).map_err(failure)?;
        let status: CommitIndexStatus = decode(
            metadata
                .get(key.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("commit index has not begun"))?
                .value(),
            MAX_METADATA_BYTES,
        )?;
        require_snapshot(&status, snapshot)?;
        if end > status.indexed_count {
            return Err(failure("pinned layout exceeds indexed rows"));
        }
        let mut coverage = write.open_table(PIN_COVERAGE).map_err(failure)?;
        let covered = coverage
            .get((key.as_slice(), pin.as_slice()))
            .map_err(failure)?
            .map_or(0, |value| value.value());
        if covered != start {
            return Err(failure("pinned layout append is out of order"));
        }
        let rows = write.open_table(ROWS).map_err(failure)?;
        let nodes = write.open_table(NODES).map_err(failure)?;
        let base_layouts = write.open_table(LAYOUT).map_err(failure)?;
        let orders = write.open_table(ROW_ORDER).map_err(failure)?;
        let mapping: RowOrder = decode(
            orders
                .get(key.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("commit row order is missing"))?
                .value(),
            MAX_ROW_ORDER_BYTES,
        )?;
        if mapping.count()? != status.indexed_count {
            return Err(failure("pinned layout order population differs"));
        }
        let mut layouts_table = write.open_table(PIN_LAYOUT).map_err(failure)?;
        let mut budgets = write.open_table(BYTES).map_err(failure)?;
        let reserved = other_namespace_bytes(&budgets, key.as_slice())?;
        let mut total = budgets
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index byte accounting missing"))?
            .value();
        for (offset, bytes) in encoded.iter().enumerate() {
            let ordinal = start + offset as u64;
            let base_row: GraphLayoutRow = decode(
                base_layouts
                    .get((key.as_slice(), mapping.physical(ordinal)?))
                    .map_err(failure)?
                    .ok_or_else(|| failure("indexed layout is missing for pinned layout"))?
                    .value(),
                MAX_NODE_BYTES,
            )?;
            if layouts[offset].sha != base_row.sha {
                return Err(failure("pinned layout differs from indexed node"));
            }
            let row_key = pin_row_key(&pin, ordinal);
            if layouts_table
                .insert((key.as_slice(), row_key.as_slice()), bytes.as_slice())
                .map_err(failure)?
                .is_some()
            {
                return Err(failure("pinned layout row already exists"));
            }
            total = total
                .checked_add(bytes.len() as u64)
                .filter(|value| *value <= COMMIT_INDEX_MAX_BYTES)
                .ok_or_else(|| failure("commit index namespace exceeds byte budget"))?;
        }
        for (child, edge) in resolved_edges {
            if *child >= end || edge.parent_row as u64 >= end || *child >= edge.parent_row as u64 {
                return Err(failure("pinned layout edge exceeds indexed extent"));
            }
            let parent_key = pin_row_key(&pin, edge.parent_row as u64);
            let parent: GraphLayoutRow = decode(
                layouts_table
                    .get((key.as_slice(), parent_key.as_slice()))
                    .map_err(failure)?
                    .ok_or_else(|| failure("pinned layout parent is missing"))?
                    .value(),
                MAX_NODE_BYTES,
            )?;
            if parent.sha != edge.parent_sha || parent.lane != edge.parent_lane {
                return Err(failure("pinned layout edge differs from parent"));
            }
            let child_key = pin_row_key(&pin, *child);
            let old = layouts_table
                .get((key.as_slice(), child_key.as_slice()))
                .map_err(failure)?
                .ok_or_else(|| failure("pinned layout child is missing"))?;
            let mut row: GraphLayoutRow = decode(old.value(), MAX_NODE_BYTES)?;
            let previous_bytes = old.value().len() as u64;
            drop(old);
            let child_row = rows
                .get((key.as_slice(), mapping.physical(*child)?))
                .map_err(failure)?
                .ok_or_else(|| failure("pinned layout child node is missing"))?;
            let child_oid = row_oid(child_row.value())?;
            let child_content = nodes
                .get((key.as_slice(), child_oid))
                .map_err(failure)?
                .ok_or_else(|| failure("pinned layout child content is missing"))?;
            let child_node: CommitNode = decode(child_content.value(), MAX_NODE_BYTES)?;
            if !child_node.parents.contains(&edge.parent_sha) {
                return Err(failure("pinned layout edge is not a parent"));
            }
            row.edges.push(edge.clone());
            row.edges.sort_by_key(|candidate| {
                child_node.parents.iter().position(|parent| parent == &candidate.parent_sha)
            });
            let updated = encode(&row, MAX_NODE_BYTES)?;
            layouts_table
                .insert((key.as_slice(), child_key.as_slice()), updated.as_slice())
                .map_err(failure)?;
            total = total
                .checked_sub(previous_bytes)
                .and_then(|value| value.checked_add(updated.len() as u64))
                .filter(|value| *value <= COMMIT_INDEX_MAX_BYTES)
                .ok_or_else(|| failure("pinned layout exceeds byte budget"))?;
        }
        if total
            .checked_add(reserved)
            .ok_or_else(|| failure("commit index aggregate byte accounting overflow"))?
            > COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
        {
            return Err(failure("pinned layout aggregate exceeds byte budget"));
        }
        coverage.insert((key.as_slice(), pin.as_slice()), end).map_err(failure)?;
        budgets.insert(key.as_slice(), total).map_err(failure)?;
    }
    write.commit().map_err(failure)?;
    Ok(end)
}

pub fn get_pinned_layout_coverage(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    pin: &str,
) -> Result<u64, Error> {
    let key = key(repo_id)?;
    let pin = pin_key(snapshot, pin)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(META).map_err(failure)?;
    let status: CommitIndexStatus = decode(
        metadata
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index has not begun"))?
            .value(),
        MAX_METADATA_BYTES,
    )?;
    require_snapshot(&status, snapshot)?;
    read_pin_coverage(&read, &key, &pin)
}

pub fn get_commit_index_membership(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
) -> Result<HashSet<String>, Error> {
    let key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(META).map_err(failure)?;
    let status: CommitIndexStatus = decode(
        metadata
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index has not begun"))?
            .value(),
        MAX_METADATA_BYTES,
    )?;
    require_snapshot(&status, snapshot)?;
    if !status.is_complete {
        return Err(failure("commit index membership is incomplete"));
    }
    let positions = read.open_table(POSITIONS).map_err(failure)?;
    let members = positions
        .range((key.as_slice(), "")..=(key.as_slice(), POSITION_RANGE_END))
        .map_err(failure)?
        .map(|record| {
            let (position_key, _) = record.map_err(failure)?;
            Ok(position_key.value().1.to_owned())
        })
        .collect::<Result<HashSet<_>, Error>>()?;
    let expected = status
        .indexed_count
        .checked_add(POSITION_COVERAGE_SENTINEL)
        .ok_or_else(|| failure("commit index membership count overflow"))?;
    if members.len() as u64 != expected || !members.contains("") {
        return Err(failure("commit index membership is missing rows"));
    }
    Ok(members.into_iter().filter(|sha| !sha.is_empty()).collect())
}

pub fn get_commit_layout_inputs(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    count: u32,
) -> Result<Vec<(String, Vec<String>)>, Error> {
    if count == 0 || count > COMMIT_INDEX_MAX_RANGE {
        return Err(failure("commit layout input range is invalid"));
    }
    let key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(META).map_err(failure)?;
    let status: CommitIndexStatus = decode(
        metadata
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index has not begun"))?
            .value(),
        MAX_METADATA_BYTES,
    )?;
    require_snapshot(&status, snapshot)?;
    if start >= status.indexed_count {
        return Ok(Vec::new());
    }
    let end = start
        .checked_add(u64::from(count))
        .ok_or_else(|| failure("commit layout input ordinal overflow"))?
        .min(status.indexed_count);
    let rows = read.open_table(ROWS).map_err(failure)?;
    let nodes = read.open_table(NODES).map_err(failure)?;
    let mapping = row_order(&read, &key)?;
    let mut inputs = Vec::with_capacity((end - start) as usize);
    for ordinal in start..end {
        let row = rows
            .get((key.as_slice(), mapping.physical(ordinal)?))
            .map_err(failure)?
            .ok_or_else(|| failure("commit layout input row is missing"))?;
        let oid = row_oid(row.value())?;
        let content = nodes
            .get((key.as_slice(), oid))
            .map_err(failure)?
            .ok_or_else(|| failure("commit layout input content is missing"))?;
        let node: CommitNode = decode(content.value(), MAX_NODE_BYTES)?;
        if node.sha != oid {
            return Err(failure("commit layout input identity mismatch"));
        }
        inputs.push((node.sha, node.parents));
    }
    Ok(inputs)
}

pub fn evict_pinned_layouts_except_many(
    db: &Database,
    repo_id: &str,
    protected_pins: &[(String, String)],
) -> Result<(), Error> {
    let key = key(repo_id)?;
    let protected = protected_pins
        .iter()
        .map(|(snapshot, pin)| pin_key(snapshot, pin))
        .collect::<Result<Vec<_>, _>>()?;
    let empty: [u8; 0] = [];
    let max_pin = [u8::MAX; PIN_KEY_BYTES];
    let read = db.begin_read().map_err(failure)?;
    let coverage = match read.open_table(PIN_COVERAGE) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(()),
        Err(error) => return Err(failure(error)),
    };
    let stale = coverage
        .range((key.as_slice(), empty.as_slice())..=(key.as_slice(), max_pin.as_slice()))
        .map_err(failure)?
        .filter_map(|record| match record {
            Ok((coverage_key, _)) => {
                let bytes = coverage_key.value().1;
                let keep = protected.iter().any(|pin| bytes == pin.as_slice());
                (!keep).then(|| <[u8; PIN_KEY_BYTES]>::try_from(bytes).map_err(failure))
            }
            Err(error) => Some(Err(failure(error))),
        })
        .collect::<Result<Vec<_>, _>>()?;
    drop(coverage);
    drop(read);
    for stale_pin in stale {
        loop {
            let write = db.begin_write().map_err(failure)?;
            let done;
            {
                let mut layouts = write.open_table(PIN_LAYOUT).map_err(failure)?;
                let first = pin_row_key(&stale_pin, 0);
                let last = pin_row_key(&stale_pin, u64::MAX);
                let rows = layouts
                    .range((key.as_slice(), first.as_slice())..=(key.as_slice(), last.as_slice()))
                    .map_err(failure)?
                    .take(PIN_EVICTION_BATCH)
                    .map(|record| {
                        record.map(|(row_key, _)| row_key.value().1.to_owned()).map_err(failure)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                done = rows.len() < PIN_EVICTION_BATCH;
                let mut removed_bytes = 0_u64;
                for row in rows {
                    let value = layouts
                        .remove((key.as_slice(), row.as_slice()))
                        .map_err(failure)?
                        .ok_or_else(|| failure("pinned layout eviction row disappeared"))?;
                    removed_bytes += value.value().len() as u64;
                }
                if done {
                    let mut coverage = write.open_table(PIN_COVERAGE).map_err(failure)?;
                    coverage.remove((key.as_slice(), stale_pin.as_slice())).map_err(failure)?;
                }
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
            }
            write.commit().map_err(failure)?;
            if done {
                break;
            }
        }
    }
    Ok(())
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
    metadata
        .get(key.as_slice())
        .map_err(failure)?
        .map(|value| decode(value.value(), MAX_METADATA_BYTES))
        .transpose()
}

pub fn commit_index_layout_is_complete(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
) -> Result<bool, Error> {
    commit_index_layout_is_complete_with_reads(db, repo_id, snapshot).map(|(complete, _)| complete)
}

pub fn commit_index_layout_is_complete_with_reads(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
) -> Result<(bool, usize), Error> {
    let mut reads = 0;
    let repository_key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = match read.open_table(META) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok((false, reads)),
        Err(error) => return Err(failure(error)),
    };
    let Some(value) = metadata.get(repository_key.as_slice()).map_err(failure)? else {
        return Ok((false, reads));
    };
    let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
    require_snapshot(&status, snapshot)?;
    let mapping = row_order(&read, &repository_key)?;
    if mapping.count()? != status.indexed_count {
        return Ok((false, reads));
    }
    let rows = read.open_table(ROWS).map_err(failure)?;
    let layouts = read.open_table(LAYOUT).map_err(failure)?;
    for span in &mapping.spans {
        for offset in 0..span.len {
            let physical = physical_row(span.first, offset)?;
            reads += 1;
            if rows.get((repository_key.as_slice(), physical)).map_err(failure)?.is_none() {
                return Ok((false, reads));
            }
            reads += 1;
            if layouts.get((repository_key.as_slice(), physical)).map_err(failure)?.is_none() {
                return Ok((false, reads));
            }
        }
    }
    for record in rows
        .range((repository_key.as_slice(), 0)..=(repository_key.as_slice(), u64::MAX))
        .map_err(failure)?
    {
        reads += 1;
        let (row_key, _) = record.map_err(failure)?;
        reads += 1;
        if layouts.get(row_key.value()).map_err(failure)?.is_none() {
            return Ok((false, reads));
        }
    }
    let coverage = read.open_table(PIN_COVERAGE).map_err(failure)?;
    let pinned_layouts = read.open_table(PIN_LAYOUT).map_err(failure)?;
    let empty: [u8; 0] = [];
    let max_pin = [u8::MAX; PIN_KEY_BYTES];
    let max_pin_row = [u8::MAX; PIN_ROW_KEY_BYTES];
    let mut pinned_rows = pinned_layouts
        .range(
            (repository_key.as_slice(), empty.as_slice())
                ..=(repository_key.as_slice(), max_pin_row.as_slice()),
        )
        .map_err(failure)?;
    for record in coverage
        .range(
            (repository_key.as_slice(), empty.as_slice())
                ..=(repository_key.as_slice(), max_pin.as_slice()),
        )
        .map_err(failure)?
    {
        let (coverage_key, covered) = record.map_err(failure)?;
        reads += 1;
        let pin_bytes = coverage_key.value().1;
        if pin_bytes.len() != PIN_KEY_BYTES {
            return Ok((false, reads));
        }
        let mut pin = [0; PIN_KEY_BYTES];
        pin.copy_from_slice(pin_bytes);
        for ordinal in 0..covered.value() {
            reads += 1;
            let Some((row_key, _)) = pinned_rows.next().transpose().map_err(failure)? else {
                return Ok((false, reads));
            };
            if row_key.value() != (repository_key.as_slice(), pin_row_key(&pin, ordinal).as_slice())
            {
                return Ok((false, reads));
            }
        }
    }
    if pinned_rows.next().transpose().map_err(failure)?.is_some() {
        return Ok((false, reads));
    }
    Ok((true, reads))
}

pub fn invalidate_commit_index(db: &Database, repo_id: &str, snapshot: &str) -> Result<(), Error> {
    let repository_key = key(repo_id)?;
    let mut checkpoint = || Ok(());
    evict_one_commit_index(
        db,
        &repository_key,
        CommitIndexPressure::Invalidation(snapshot),
        &mut checkpoint,
    )?;
    Ok(())
}

pub fn rebind_commit_index_snapshot(
    db: &Database,
    repo_id: &str,
    previous: &str,
    snapshot: &str,
) -> Result<CommitIndexStatus, Error> {
    validate_snapshot(snapshot)?;
    let repository_key = key(repo_id)?;
    let write = db.begin_write().map_err(failure)?;
    let status;
    {
        let mut metadata = write.open_table(META).map_err(failure)?;
        let value = metadata
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index has not begun"))?;
        let mut current: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
        drop(value);
        require_snapshot(&current, previous)?;
        if !current.is_complete {
            return Err(failure("cannot rebind an incomplete commit index"));
        }
        current.snapshot = snapshot.to_owned();
        let encoded = encode(&current, MAX_METADATA_BYTES)?;
        metadata.insert(repository_key.as_slice(), encoded.as_slice()).map_err(failure)?;
        status = current;
    }
    write.commit().map_err(failure)?;
    Ok(status)
}

pub fn get_commit_index_order(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
) -> Result<Vec<String>, Error> {
    let repository_key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(META).map_err(failure)?;
    let status: CommitIndexStatus = decode(
        metadata
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index has not begun"))?
            .value(),
        MAX_METADATA_BYTES,
    )?;
    require_snapshot(&status, snapshot)?;
    if !status.is_complete {
        return Err(failure("commit index order is incomplete"));
    }
    let mapping = row_order(&read, &repository_key)?;
    if mapping.count()? != status.indexed_count {
        return Err(failure("commit index order population differs"));
    }
    let rows = read.open_table(ROWS).map_err(failure)?;
    let mut order = Vec::new();
    for ordinal in 0..status.indexed_count {
        let value = rows
            .get((repository_key.as_slice(), mapping.physical(ordinal)?))
            .map_err(failure)?
            .ok_or_else(|| failure("commit index order has a missing row"))?;
        order.push(row_oid(value.value())?.to_owned());
    }
    if order.len() as u64 != status.indexed_count {
        return Err(failure("commit index order has a missing row"));
    }
    Ok(order)
}

pub fn get_commit_index_row_origin(db: &Database, repo_id: &str) -> Result<Option<u64>, Error> {
    let repository_key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let origins = read.open_table(ROW_ORIGIN).map_err(failure)?;
    let origin =
        origins.get(repository_key.as_slice()).map_err(failure)?.map(|value| value.value());
    Ok(origin)
}

pub struct CommitIndexUpdate {
    pub status: CommitIndexStatus,
    pub row_writes: usize,
    pub layout_writes: usize,
}

pub fn replace_commit_index_order(
    db: &Database,
    repo_id: &str,
    previous: &str,
    snapshot: &str,
    nodes: &[CommitNode],
    layouts: &[GraphLayoutRow],
) -> Result<CommitIndexUpdate, Error> {
    validate_snapshot(snapshot)?;
    if nodes.len() != layouts.len() {
        return Err(failure("commit index replacement layout length differs"));
    }
    let repository_key = key(repo_id)?;
    let write = db.begin_write().map_err(failure)?;
    let mut metadata = write.open_table(META).map_err(failure)?;
    let mut status: CommitIndexStatus = decode(
        metadata
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index has not begun"))?
            .value(),
        MAX_METADATA_BYTES,
    )?;
    require_snapshot(&status, previous)?;
    if !status.is_complete {
        return Err(failure("commit index replacement requires a complete history"));
    }
    let mut orders = write.open_table(ROW_ORDER).map_err(failure)?;
    let mut order: RowOrder = decode(
        orders
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit row order is missing"))?
            .value(),
        MAX_ROW_ORDER_BYTES,
    )?;
    if order.count()? != status.indexed_count {
        return Err(failure("commit row order population differs"));
    }
    let mut rows = write.open_table(ROWS).map_err(failure)?;
    let mut layout_rows = write.open_table(LAYOUT).map_err(failure)?;
    let mut positions = write.open_table(POSITIONS).map_err(failure)?;
    let mut contents = write.open_table(NODES).map_err(failure)?;
    let mut budgets = write.open_table(BYTES).map_err(failure)?;
    let mut used = budgets
        .get(repository_key.as_slice())
        .map_err(failure)?
        .ok_or_else(|| failure("commit index byte accounting missing"))?
        .value();
    let mut row_writes = 0;
    let mut layout_writes = 0;
    let mut old = HashMap::new();
    for ordinal in 0..status.indexed_count {
        let physical = order.physical(ordinal)?;
        let value = rows
            .get((repository_key.as_slice(), physical))
            .map_err(failure)?
            .ok_or_else(|| failure("commit index ordered row is missing"))?;
        if old.insert(row_oid(value.value())?.to_owned(), physical).is_some() {
            return Err(failure("commit index old order has duplicate members"));
        }
    }
    let desired = nodes.iter().map(|node| node.sha.as_str()).collect::<HashSet<_>>();
    if desired.len() != nodes.len() {
        return Err(failure("commit index new order has duplicate members"));
    }
    for (oid, physical) in &old {
        if desired.contains(oid.as_str()) {
            continue;
        }
        let row = rows
            .remove((repository_key.as_slice(), *physical))
            .map_err(failure)?
            .ok_or_else(|| failure("commit index removed row is missing"))?;
        let layout = layout_rows
            .remove((repository_key.as_slice(), *physical))
            .map_err(failure)?
            .ok_or_else(|| failure("commit index removed layout is missing"))?;
        let position = positions
            .remove((repository_key.as_slice(), oid.as_str()))
            .map_err(failure)?
            .ok_or_else(|| failure("commit index removed position is missing"))?;
        if position.value() != *physical {
            return Err(failure("commit index removed position differs"));
        }
        used = used
            .checked_sub(
                row.value().len() as u64
                    + layout.value().len() as u64
                    + oid.len() as u64
                    + INDEX_KEY_ACCOUNTING_BYTES,
            )
            .ok_or_else(|| failure("commit index byte accounting underflow"))?;
        row_writes += 1;
        layout_writes += 1;
    }
    let mut physical_order = Vec::with_capacity(nodes.len());
    for (ordinal, (node, layout)) in nodes.iter().zip(layouts).enumerate() {
        if layout.sha != node.sha || layout.row != ordinal {
            return Err(failure("commit index replacement layout differs"));
        }
        let physical = if let Some(&physical) = old.get(&node.sha) {
            physical
        } else {
            let physical = order.next;
            order.next = order
                .next
                .checked_add(1)
                .ok_or_else(|| failure("commit row allocation exhausted"))?;
            if node_json_exceeds_limit(node)? {
                return Err(failure("commit node exceeds JSON byte budget"));
            }
            let encoded = encode(node, MAX_NODE_BYTES)?;
            let new_content = match contents
                .get((repository_key.as_slice(), node.sha.as_str()))
                .map_err(failure)?
            {
                Some(existing) if existing.value() == encoded.as_slice() => false,
                Some(_) => return Err(failure("immutable commit OID has conflicting metadata")),
                None => true,
            };
            if new_content {
                contents
                    .insert((repository_key.as_slice(), node.sha.as_str()), encoded.as_slice())
                    .map_err(failure)?;
                used = used
                    .checked_add(
                        encoded.len() as u64 + node.sha.len() as u64 + INDEX_KEY_ACCOUNTING_BYTES,
                    )
                    .ok_or_else(|| failure("commit index byte accounting overflow"))?;
            }
            rows.insert((repository_key.as_slice(), physical), node.sha.as_bytes())
                .map_err(failure)?;
            positions
                .insert((repository_key.as_slice(), node.sha.as_str()), physical)
                .map_err(failure)?;
            used = used
                .checked_add(node.sha.len() as u64 * 2 + INDEX_KEY_ACCOUNTING_BYTES)
                .ok_or_else(|| failure("commit index byte accounting overflow"))?;
            row_writes += 1;
            physical
        };
        let replaced_bytes =
            match layout_rows.get((repository_key.as_slice(), physical)).map_err(failure)? {
                Some(previous_layout) => {
                    let stored: GraphLayoutRow = decode(previous_layout.value(), MAX_NODE_BYTES)?;
                    if logical_layout(stored, ordinal as u64)? == *layout {
                        None
                    } else {
                        Some(previous_layout.value().len() as u64)
                    }
                }
                None => Some(0),
            };
        let Some(previous_bytes) = replaced_bytes else {
            physical_order.push(physical);
            continue;
        };
        let encoded = encode(layout, MAX_NODE_BYTES)?;
        layout_rows
            .insert((repository_key.as_slice(), physical), encoded.as_slice())
            .map_err(failure)?;
        used = used
            .checked_sub(previous_bytes)
            .and_then(|value| value.checked_add(encoded.len() as u64))
            .ok_or_else(|| failure("commit index byte accounting overflow"))?;
        layout_writes += 1;
        physical_order.push(physical);
    }
    let reserved = other_namespace_bytes(&budgets, repository_key.as_slice())?;
    if used > COMMIT_INDEX_MAX_BYTES
        || used
            .checked_add(reserved)
            .ok_or_else(|| failure("commit index byte accounting overflow"))?
            > COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
    {
        return Err(failure("commit index replacement exceeds byte budget"));
    }
    order = RowOrder::from_physical(&physical_order, order.next)?;
    if order.count()? != nodes.len() as u64 {
        return Err(failure("commit index replacement order differs"));
    }
    orders
        .insert(repository_key.as_slice(), encode(&order, MAX_ROW_ORDER_BYTES)?.as_slice())
        .map_err(failure)?;
    budgets.insert(repository_key.as_slice(), used).map_err(failure)?;
    positions.insert((repository_key.as_slice(), ""), nodes.len() as u64).map_err(failure)?;
    status.snapshot = snapshot.to_owned();
    status.indexed_count = nodes.len() as u64;
    metadata
        .insert(repository_key.as_slice(), encode(&status, MAX_METADATA_BYTES)?.as_slice())
        .map_err(failure)?;
    drop(metadata);
    drop(budgets);
    drop(contents);
    drop(positions);
    drop(layout_rows);
    drop(rows);
    drop(orders);
    write.commit().map_err(failure)?;
    Ok(CommitIndexUpdate { status, row_writes, layout_writes })
}

pub fn get_commit_range(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    count: u32,
) -> Result<CommitRange, Error> {
    read_commit_range(db, repo_id, snapshot, start, count).map(|(range, _)| range)
}

fn read_commit_range(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    count: u32,
) -> Result<(CommitRange, Vec<usize>), Error> {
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
    let content = read.open_table(NODES).map_err(failure)?;
    let layouts = read.open_table(LAYOUT).map_err(failure)?;
    let mapping = row_order(&read, &key)?;
    if mapping.count()? != status.indexed_count {
        return Err(failure("commit range order population differs"));
    }
    let mut nodes = Vec::with_capacity(end.saturating_sub(start) as usize);
    let mut layout = Vec::with_capacity(end.saturating_sub(start) as usize);
    let mut node_stored_bytes = Vec::with_capacity(end.saturating_sub(start) as usize);
    let mut bytes_total = 0_u64;
    let envelope = CommitRange {
        snapshot: status.snapshot.clone(),
        start,
        nodes: Vec::new(),
        layout: Vec::new(),
        indexed_count: status.indexed_count,
        is_complete: status.is_complete,
        layout_pending: false,
    };
    let envelope_json_bytes = json_size(&envelope)?;
    let mut json_bytes = envelope_json_bytes;
    let mut bound_bytes = envelope_json_bytes;
    let mut exact_json = false;
    let mut limited = false;
    if start < end {
        let mut expected = start;
        'runs: for (first, length) in mapping.runs(start, end)? {
            let last = physical_row(first, length - 1)?;
            let mut row_scan =
                rows.range((key.as_slice(), first)..=(key.as_slice(), last)).map_err(failure)?;
            let mut layout_scan =
                layouts.range((key.as_slice(), first)..=(key.as_slice(), last)).map_err(failure)?;
            for ordinal in first..=last {
                let (row_key, value) = row_scan
                    .next()
                    .ok_or_else(|| failure("commit index row is missing"))?
                    .map_err(failure)?;
                if row_key.value().1 != ordinal {
                    return Err(failure("commit index row is missing"));
                }
                bytes_total += value.value().len() as u64;
                if bytes_total > MAX_BATCH_BYTES {
                    return Err(failure("commit range exceeds byte budget"));
                }
                let oid = row_oid(value.value())?;
                let node_bytes = content
                    .get((key.as_slice(), oid))
                    .map_err(failure)?
                    .ok_or_else(|| failure("commit index node content is missing"))?;
                let node_stored = node_bytes.value().len();
                bytes_total += node_stored as u64;
                if bytes_total > MAX_BATCH_BYTES {
                    return Err(failure("commit range exceeds byte budget"));
                }
                let node: CommitNode = decode(node_bytes.value(), MAX_NODE_BYTES)?;
                if node.sha != oid {
                    return Err(failure("commit index node identity mismatch"));
                }
                let (layout_key, layout_bytes) = layout_scan
                    .next()
                    .ok_or_else(|| failure("commit index layout is missing"))?
                    .map_err(failure)?;
                if layout_key.value().1 != ordinal {
                    return Err(failure("commit index layout is missing"));
                }
                let layout_stored = layout_bytes.value().len();
                bytes_total += layout_stored as u64;
                if bytes_total > MAX_BATCH_BYTES {
                    return Err(failure("commit range exceeds byte budget"));
                }
                let row: GraphLayoutRow =
                    logical_layout(decode(layout_bytes.value(), MAX_NODE_BYTES)?, expected)?;
                if row.sha != node.sha || row.row as u64 != expected {
                    return Err(failure("commit index layout differs from node"));
                }
                let row_bound = json_upper_bound(node_stored + layout_stored);
                if !exact_json
                    && row_bound <= MAX_NODE_JSON_BYTES
                    && bound_bytes + row_bound + JSON_SEPARATOR_BYTES <= MAX_RANGE_JSON_BYTES
                {
                    bound_bytes += row_bound + JSON_SEPARATOR_BYTES;
                    nodes.push(node);
                    layout.push(row);
                    node_stored_bytes.push(node_stored);
                    expected += 1;
                    continue;
                }
                if !exact_json {
                    json_bytes = exact_json_total(envelope_json_bytes, &nodes, &layout)?;
                    exact_json = true;
                }
                let node_bytes = json_size(&node)?;
                let layout_json_bytes = json_size(&row)?;
                if node_bytes > MAX_NODE_JSON_BYTES {
                    return Err(failure("commit node exceeds JSON byte budget"));
                }
                let next_bytes = json_bytes
                    + node_bytes
                    + layout_json_bytes
                    + JSON_SEPARATOR_BYTES * usize::from(!nodes.is_empty());
                if next_bytes > MAX_RANGE_JSON_BYTES {
                    if nodes.is_empty() {
                        return Err(failure("commit range envelope exceeds byte budget"));
                    }
                    limited = true;
                    break 'runs;
                }
                json_bytes = next_bytes;
                nodes.push(node);
                layout.push(row);
                node_stored_bytes.push(node_stored);
                expected += 1;
            }
        }
        if expected != end && !limited {
            return Err(failure("commit index row is missing"));
        }
    }
    let range = CommitRange {
        snapshot: status.snapshot,
        start,
        nodes,
        layout,
        indexed_count: status.indexed_count,
        is_complete: status.is_complete,
        layout_pending: false,
    };
    Ok((range, node_stored_bytes))
}

pub fn get_commit_range_with_pin(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    count: u32,
    pin: &str,
) -> Result<CommitRange, Error> {
    let key = key(repo_id)?;
    let pin_key_bytes = pin_key(snapshot, pin)?;
    let (mut range, mut node_stored_bytes) =
        read_commit_range(db, repo_id, snapshot, start, count)?;
    if range.nodes.is_empty() {
        return Ok(range);
    }
    let coverage = get_pinned_layout_coverage(db, repo_id, snapshot, pin)?;
    let available = coverage.saturating_sub(start) as usize;
    range.layout_pending = available < range.nodes.len() || coverage < range.indexed_count;
    range.nodes.truncate(available);
    range.layout.truncate(available);
    node_stored_bytes.truncate(available);
    if range.nodes.is_empty() {
        return Ok(range);
    }
    let end = start
        .checked_add(range.nodes.len() as u64)
        .ok_or_else(|| failure("pinned range ordinal overflow"))?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(META).map_err(failure)?;
    let status: CommitIndexStatus = decode(
        metadata
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index has not begun"))?
            .value(),
        MAX_METADATA_BYTES,
    )?;
    require_snapshot(&status, snapshot)?;
    if end > read_pin_coverage(&read, &key, &pin_key_bytes)? {
        range.nodes.clear();
        range.layout.clear();
        range.layout_pending = true;
        return Ok(range);
    }
    let layouts = read.open_table(PIN_LAYOUT).map_err(failure)?;
    let mut pinned = Vec::with_capacity(range.nodes.len());
    let mut bound_bytes = 0usize;
    let mut bounded = true;
    for (offset, node) in range.nodes.iter().enumerate() {
        let ordinal = start + offset as u64;
        let row_key = pin_row_key(&pin_key_bytes, ordinal);
        let stored = layouts
            .get((key.as_slice(), row_key.as_slice()))
            .map_err(failure)?
            .ok_or_else(|| failure("pinned layout row is missing"))?;
        let node_stored = node_stored_bytes
            .get(offset)
            .ok_or_else(|| failure("pinned range byte accounting is missing"))?;
        let row_bound = json_upper_bound(node_stored + stored.value().len());
        bounded &= row_bound <= MAX_NODE_JSON_BYTES;
        bound_bytes += row_bound + JSON_SEPARATOR_BYTES;
        let row: GraphLayoutRow = decode(stored.value(), MAX_NODE_BYTES)?;
        if row.sha != node.sha || row.row as u64 != ordinal {
            return Err(failure("pinned layout differs from indexed node"));
        }
        pinned.push(row);
    }
    range.layout = pinned;
    if !status.is_complete {
        range.layout_pending |= range.nodes.iter().zip(&range.layout).any(|(node, row)| {
            node.parents
                .iter()
                .any(|parent| !row.edges.iter().any(|edge| edge.parent_sha == *parent))
        });
    }
    let envelope = CommitRange {
        snapshot: range.snapshot.clone(),
        start: range.start,
        nodes: Vec::new(),
        layout: Vec::new(),
        indexed_count: range.indexed_count,
        is_complete: range.is_complete,
        layout_pending: range.layout_pending,
    };
    let envelope_bytes = json_size(&envelope)?;
    if bounded && envelope_bytes + bound_bytes <= MAX_RANGE_JSON_BYTES {
        return Ok(range);
    }
    let mut json_bytes = envelope_bytes;
    let mut row_bytes = Vec::with_capacity(range.nodes.len());
    for (node, row) in range.nodes.iter().zip(&range.layout) {
        let node_bytes = json_size(node)?;
        let layout_bytes = json_size(row)?;
        let bytes = node_bytes + layout_bytes + 2 * usize::from(!row_bytes.is_empty());
        json_bytes += bytes;
        row_bytes.push(bytes);
    }
    while json_bytes > MAX_RANGE_JSON_BYTES {
        if range.nodes.len() == 1 {
            return Err(failure("pinned commit range envelope exceeds byte budget"));
        }
        range.nodes.pop();
        range.layout.pop();
        let bytes =
            row_bytes.pop().ok_or_else(|| failure("pinned range byte accounting is missing"))?;
        json_bytes -= bytes;
    }
    Ok(range)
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
        let rows = write.open_table(ROWS).map_err(failure)?;
        let mut orders = write.open_table(ROW_ORDER).map_err(failure)?;
        let mut order: RowOrder = decode(
            orders
                .get(key.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("commit row order is missing"))?
                .value(),
            MAX_ROW_ORDER_BYTES,
        )?;
        if order.count()? < current.indexed_count {
            return Err(failure("commit row order population differs"));
        }
        if order.count()? > current.indexed_count {
            if current.is_complete {
                return Err(failure("commit row order population differs"));
            }
            let mut remaining = current.indexed_count;
            let mut retained = Vec::new();
            for span in order.spans {
                if remaining == 0 {
                    break;
                }
                let len = span.len.min(remaining);
                retained.push(RowSpan { first: span.first, len });
                remaining -= len;
            }
            if remaining != 0 {
                return Err(failure("commit row order population differs"));
            }
            order.spans = retained;
            orders
                .insert(key.as_slice(), encode(&order, MAX_ROW_ORDER_BYTES)?.as_slice())
                .map_err(failure)?;
        }
        let active = (0..current.indexed_count)
            .map(|ordinal| order.physical(ordinal))
            .collect::<Result<HashSet<_>, Error>>()?;
        let stale = rows
            .range((key.as_slice(), 0)..=(key.as_slice(), u64::MAX))
            .map_err(failure)?
            .map(|record| {
                let (row_key, value) = record.map_err(failure)?;
                Ok((row_key.value().1, row_oid(value.value())?.to_owned()))
            })
            .collect::<Result<Vec<_>, Error>>()?
            .into_iter()
            .filter(|(physical, _)| !active.contains(physical))
            .collect::<Vec<_>>();
        drop(rows);
        let mut positions = write.open_table(POSITIONS).map_err(failure)?;
        let coverage =
            positions.get((key.as_slice(), "")).map_err(failure)?.map(|value| value.value());
        let mut reclaimed = 0_u64;
        for (ordinal, oid) in stale {
            let position = positions
                .get((key.as_slice(), oid.as_str()))
                .map_err(failure)?
                .map(|value| value.value());
            if position == Some(ordinal) {
                positions.remove((key.as_slice(), oid.as_str())).map_err(failure)?;
                reclaimed = reclaimed
                    .checked_add(oid.len() as u64 + INDEX_KEY_ACCOUNTING_BYTES)
                    .ok_or_else(|| failure("commit index byte accounting overflow"))?;
            }
        }
        let mut budgets = write.open_table(BYTES).map_err(failure)?;
        let used = budgets
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index byte accounting missing"))?
            .value();
        budgets
            .insert(
                key.as_slice(),
                used.checked_sub(reclaimed)
                    .ok_or_else(|| failure("commit index byte accounting underflow"))?,
            )
            .map_err(failure)?;
        if let Some(coverage) = coverage {
            positions
                .insert((key.as_slice(), ""), coverage.min(current.indexed_count))
                .map_err(failure)?;
        }
        current.is_complete = true;
        let bytes = encode(&current, MAX_METADATA_BYTES)?;
        metadata.insert(key.as_slice(), bytes.as_slice()).map_err(failure)?;
        status = current;
    }
    write.commit().map_err(failure)?;
    Ok(status)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitPosition {
    Found(u64),
    Absent,
    NotReady,
}

pub fn get_commit_position(
    db: &Database,
    repo_id: &str,
    snapshot: &str,
    sha: &str,
) -> Result<CommitPosition, Error> {
    if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(failure("invalid commit SHA"));
    }
    validate_snapshot(snapshot)?;
    let sha = sha.to_ascii_lowercase();
    let key = key(repo_id)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = match read.open_table(META) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(CommitPosition::NotReady),
        Err(error) => return Err(failure(error)),
    };
    let Some(value) = metadata.get(key.as_slice()).map_err(failure)? else {
        return Ok(CommitPosition::NotReady);
    };
    let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
    if status.snapshot != snapshot {
        return Ok(CommitPosition::NotReady);
    }
    let table = match read.open_table(POSITIONS) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(CommitPosition::NotReady),
        Err(error) => return Err(failure(error)),
    };
    let mapping = row_order(&read, &key)?;
    let candidate =
        table.get((key.as_slice(), sha.as_str())).map_err(failure)?.map(|value| value.value());
    let position = candidate
        .map(|physical| mapping.logical(physical))
        .transpose()?
        .flatten()
        .filter(|position| *position < status.indexed_count);
    let Some(position) = position else {
        let covered = table.get((key.as_slice(), "")).map_err(failure)?.map(|value| value.value());
        return Ok(match covered {
            Some(covered) if covered >= status.indexed_count => CommitPosition::Absent,
            _ => CommitPosition::NotReady,
        });
    };
    let rows = read.open_table(ROWS).map_err(failure)?;
    let content = read.open_table(NODES).map_err(failure)?;
    let held = match rows.get((key.as_slice(), mapping.physical(position)?)).map_err(failure)? {
        Some(value) => {
            let oid = row_oid(value.value())?;
            oid == sha && content.get((key.as_slice(), oid)).map_err(failure)?.is_some()
        }
        None => false,
    };
    Ok(if held { CommitPosition::Found(position) } else { CommitPosition::Absent })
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
    let write = db.begin_write().map_err(failure)?;
    let more;
    {
        let metadata = write.open_table(META).map_err(failure)?;
        let value = metadata.get(key.as_slice()).map_err(failure)?;
        let (start, current_snapshot) = if let Some(snapshot) = snapshot {
            let value = value.ok_or_else(|| failure("commit index has not begun"))?;
            let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
            require_snapshot(&status, snapshot)?;
            if !status.is_complete {
                return Err(failure("cannot reclaim an incomplete history index"));
            }
            (status.indexed_count, Some(Sha256::digest(snapshot.as_bytes())))
        } else {
            if value.is_some() {
                return Err(failure("evicted history index was reopened"));
            }
            (0, None)
        };
        let mut rows = write.open_table(ROWS).map_err(failure)?;
        let mut node_records = write.open_table(NODES).map_err(failure)?;
        let mut layouts = write.open_table(LAYOUT).map_err(failure)?;
        let mut origins = write.open_table(ROW_ORIGIN).map_err(failure)?;
        let active = if snapshot.is_some() {
            let orders = write.open_table(ROW_ORDER).map_err(failure)?;
            let order: RowOrder = decode(
                orders
                    .get(key.as_slice())
                    .map_err(failure)?
                    .ok_or_else(|| failure("commit row order is missing"))?
                    .value(),
                MAX_ROW_ORDER_BYTES,
            )?;
            if order.count()? != start {
                return Err(failure("commit row order population differs"));
            }
            (0..start)
                .map(|ordinal| order.physical(ordinal))
                .collect::<Result<HashSet<_>, Error>>()?
        } else {
            HashSet::new()
        };
        let ordinals = rows
            .range((key.as_slice(), 0)..=(key.as_slice(), u64::MAX))
            .map_err(failure)?
            .filter(|record| match record {
                Ok((row, _)) => !active.contains(&row.value().1),
                Err(_) => true,
            })
            .take(COMMIT_INDEX_CLEANUP_BATCH)
            .map(|item| item.map(|(key, _)| key.value().1))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failure)?;
        let layout_ordinals = layouts
            .range((key.as_slice(), 0)..=(key.as_slice(), u64::MAX))
            .map_err(failure)?
            .filter(|record| match record {
                Ok((row, _)) => !active.contains(&row.value().1),
                Err(_) => true,
            })
            .take(COMMIT_INDEX_CLEANUP_BATCH)
            .map(|item| item.map(|(key, _)| key.value().1))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failure)?;
        let mut pinned = write.open_table(PIN_LAYOUT).map_err(failure)?;
        let empty: [u8; 0] = [];
        let max_pin_row = [u8::MAX; PIN_ROW_KEY_BYTES];
        let mut pin_keys = Vec::new();
        if let Some(snapshot) = current_snapshot.as_ref() {
            let mut lower = [0; PIN_ROW_KEY_BYTES];
            lower[..32].copy_from_slice(snapshot);
            let mut upper = [u8::MAX; PIN_ROW_KEY_BYTES];
            upper[..32].copy_from_slice(snapshot);
            for record in pinned
                .range((key.as_slice(), empty.as_slice())..(key.as_slice(), lower.as_slice()))
                .map_err(failure)?
                .take(COMMIT_INDEX_CLEANUP_BATCH)
            {
                let (row_key, _) = record.map_err(failure)?;
                pin_keys
                    .push(<[u8; PIN_ROW_KEY_BYTES]>::try_from(row_key.value().1).map_err(failure)?);
            }
            if pin_keys.len() < COMMIT_INDEX_CLEANUP_BATCH {
                for record in pinned
                    .range(
                        (key.as_slice(), upper.as_slice())
                            ..=(key.as_slice(), max_pin_row.as_slice()),
                    )
                    .map_err(failure)?
                    .take(COMMIT_INDEX_CLEANUP_BATCH - pin_keys.len())
                {
                    let (row_key, _) = record.map_err(failure)?;
                    pin_keys.push(
                        <[u8; PIN_ROW_KEY_BYTES]>::try_from(row_key.value().1).map_err(failure)?,
                    );
                }
            }
        } else {
            for record in pinned
                .range(
                    (key.as_slice(), empty.as_slice())..=(key.as_slice(), max_pin_row.as_slice()),
                )
                .map_err(failure)?
                .take(COMMIT_INDEX_CLEANUP_BATCH)
            {
                let (row_key, _) = record.map_err(failure)?;
                pin_keys
                    .push(<[u8; PIN_ROW_KEY_BYTES]>::try_from(row_key.value().1).map_err(failure)?);
            }
        }
        let mut node_keys = Vec::new();
        if snapshot.is_none() {
            for record in node_records
                .range((key.as_slice(), "")..)
                .map_err(failure)?
                .take(COMMIT_INDEX_CLEANUP_BATCH)
            {
                let (node_key, _) = record.map_err(failure)?;
                let (namespace, oid) = node_key.value();
                if namespace != key.as_slice() {
                    break;
                }
                node_keys.push(oid.to_owned());
            }
        }
        more = ordinals.len() == COMMIT_INDEX_CLEANUP_BATCH
            || layout_ordinals.len() == COMMIT_INDEX_CLEANUP_BATCH
            || pin_keys.len() == COMMIT_INDEX_CLEANUP_BATCH
            || node_keys.len() == COMMIT_INDEX_CLEANUP_BATCH;
        let mut positions = write.open_table(POSITIONS).map_err(failure)?;
        let mut removed = 0u64;
        for ordinal in ordinals {
            let old = rows
                .remove((key.as_slice(), ordinal))
                .map_err(failure)?
                .ok_or_else(|| failure("commit cleanup row disappeared"))?;
            removed += old.value().len() as u64;
            if snapshot.is_some()
                && layouts.get((key.as_slice(), ordinal)).map_err(failure)?.is_none()
            {
                return Err(failure("commit cleanup layout disappeared"));
            }
            let oid = row_oid(old.value())?;
            let position =
                positions.get((key.as_slice(), oid)).map_err(failure)?.map(|value| value.value());
            if position == Some(ordinal) {
                positions.remove((key.as_slice(), oid)).map_err(failure)?;
                removed += oid.len() as u64 + INDEX_KEY_ACCOUNTING_BYTES;
            }
        }
        for ordinal in layout_ordinals {
            let old = layouts
                .remove((key.as_slice(), ordinal))
                .map_err(failure)?
                .ok_or_else(|| failure("commit cleanup layout disappeared"))?;
            removed += old.value().len() as u64;
        }
        for oid in node_keys {
            let old = node_records
                .remove((key.as_slice(), oid.as_str()))
                .map_err(failure)?
                .ok_or_else(|| failure("commit node cleanup record disappeared"))?;
            removed += old.value().len() as u64 + oid.len() as u64 + INDEX_KEY_ACCOUNTING_BYTES;
        }
        for pin_key in pin_keys {
            let old = pinned
                .remove((key.as_slice(), pin_key.as_slice()))
                .map_err(failure)?
                .ok_or_else(|| failure("pinned layout cleanup row disappeared"))?;
            removed += old.value().len() as u64;
        }
        let mut coverage = write.open_table(PIN_COVERAGE).map_err(failure)?;
        let max_pin = [u8::MAX; PIN_KEY_BYTES];
        let coverage_keys = coverage
            .range((key.as_slice(), empty.as_slice())..=(key.as_slice(), max_pin.as_slice()))
            .map_err(failure)?
            .filter_map(|record| match record {
                Ok((row_key, _)) => {
                    let (_, bytes) = row_key.value();
                    let stale = current_snapshot.as_ref().is_none_or(|snapshot| {
                        bytes.len() != PIN_KEY_BYTES || bytes[..32] != snapshot[..]
                    });
                    stale.then(|| <[u8; PIN_KEY_BYTES]>::try_from(bytes).map_err(failure))
                }
                Err(error) => Some(Err(failure(error))),
            })
            .collect::<Result<Vec<_>, _>>()?;
        for coverage_key in coverage_keys {
            coverage.remove((key.as_slice(), coverage_key.as_slice())).map_err(failure)?;
        }
        let mut budgets = write.open_table(BYTES).map_err(failure)?;
        let used = budgets
            .get(key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("commit index byte accounting missing"))?
            .value();
        let remaining = used
            .checked_sub(removed)
            .ok_or_else(|| failure("commit index byte accounting underflow"))?;
        budgets.insert(key.as_slice(), remaining).map_err(failure)?;
        if snapshot.is_none() {
            write.open_table(TIPS).map_err(failure)?.remove(key.as_slice()).map_err(failure)?;
            origins.remove(key.as_slice()).map_err(failure)?;
            write
                .open_table(ROW_ORDER)
                .map_err(failure)?
                .remove(key.as_slice())
                .map_err(failure)?;
        }
    }
    write.commit().map_err(failure)?;
    Ok(more)
}

#[derive(Clone, Copy)]
enum CommitIndexPressure<'a> {
    NamespaceCount,
    AggregateBytes,
    NamespaceCap,
    AppendBytes { required: u64 },
    Invalidation(&'a str),
}

fn commit_index_append_projection(
    db: &Database,
    incoming: &[u8],
    snapshot: &str,
    batch_bytes: u64,
) -> Result<(u64, u64), Error> {
    let read = db.begin_read().map_err(failure)?;
    let metadata = match read.open_table(META) {
        Ok(metadata) => metadata,
        Err(redb::TableError::TableDoesNotExist(_)) => {
            return Err(failure("commit index has not begun"));
        }
        Err(error) => return Err(failure(error)),
    };
    let value = metadata
        .get(incoming)
        .map_err(failure)?
        .ok_or_else(|| failure("commit index has not begun"))?;
    let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
    require_snapshot(&status, snapshot)?;
    let budgets = match read.open_table(BYTES) {
        Ok(budgets) => budgets,
        Err(redb::TableError::TableDoesNotExist(_)) => {
            return Err(failure("commit index has not begun"));
        }
        Err(error) => return Err(failure(error)),
    };
    let used = budgets
        .get(incoming)
        .map_err(failure)?
        .map(|charge| charge.value())
        .ok_or_else(|| failure("commit index byte accounting missing"))?;
    let required = used
        .checked_add(batch_bytes)
        .ok_or_else(|| failure("commit index namespace byte projection overflow"))?;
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
    let projected = reserved
        .checked_add(required)
        .ok_or_else(|| failure("commit index aggregate projection overflow"))?;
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
    for record in budgets.iter().map_err(failure)? {
        let (namespace, used) = record.map_err(failure)?;
        if namespace.value() == excluded {
            continue;
        }
        total = total
            .checked_add(used.value())
            .ok_or_else(|| failure("commit index aggregate byte accounting overflow"))?;
    }
    Ok(total)
}

fn namespace_bytes<T>(budgets: &T, namespace: &[u8]) -> Result<u64, Error>
where
    T: ReadableTable<&'static [u8], u64>,
{
    Ok(budgets.get(namespace).map_err(failure)?.map_or(0, |used| used.value()))
}

fn namespace_count_victim<T>(metadata: &T) -> Result<[u8; 32], Error>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut entries = metadata.iter().map_err(failure)?;
    let (key, _) = entries
        .next()
        .ok_or_else(|| failure("commit index namespace accounting is inconsistent"))?
        .map_err(failure)?;
    <[u8; 32]>::try_from(key.value()).map_err(failure)
}

fn aggregate_bytes_victim<T>(metadata: &T, incoming: &[u8; 32]) -> Result<Option<[u8; 32]>, Error>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut incomplete = None;
    for record in metadata.iter().map_err(failure)? {
        let (namespace, value) = record.map_err(failure)?;
        if namespace.value() == incoming.as_slice() {
            continue;
        }
        let candidate = <[u8; 32]>::try_from(namespace.value()).map_err(failure)?;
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
    pressure: CommitIndexPressure<'_>,
    checkpoint: &mut C,
) -> Result<bool, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let write = db.begin_write().map_err(failure)?;
    let victim;
    {
        let mut metadata = write.open_table(META).map_err(failure)?;
        let budgets = write.open_table(BYTES).map_err(failure)?;
        let mut orphan = None;
        for record in budgets.iter().map_err(failure)? {
            let (key, _) = record.map_err(failure)?;
            if metadata.get(key.value()).map_err(failure)?.is_none() {
                orphan = Some(<[u8; 32]>::try_from(key.value()).map_err(failure)?);
                break;
            }
        }
        if let Some(orphan) =
            orphan.filter(|_| !matches!(pressure, CommitIndexPressure::Invalidation(_)))
        {
            victim = orphan;
        } else {
            match pressure {
                CommitIndexPressure::Invalidation(snapshot) => {
                    let value = metadata
                        .get(incoming.as_slice())
                        .map_err(failure)?
                        .ok_or_else(|| failure("commit index has not begun"))?;
                    let status: CommitIndexStatus = decode(value.value(), MAX_METADATA_BYTES)?;
                    require_snapshot(&status, snapshot)?;
                    victim = *incoming;
                }
                CommitIndexPressure::NamespaceCount => {
                    if metadata.get(incoming.as_slice()).map_err(failure)?.is_some()
                        || metadata.len().map_err(failure)? < COMMIT_INDEX_MAX_NAMESPACES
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
                        .ok_or_else(|| failure("commit index aggregate projection overflow"))?;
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
                    let projected = reserved
                        .checked_add(required)
                        .ok_or_else(|| failure("commit index aggregate projection overflow"))?;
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
        metadata.remove(victim.as_slice()).map_err(failure)?;
    }
    write.commit().map_err(failure)?;
    loop {
        checkpoint()?;
        if !cleanup_commit_index_key(db, &victim, None)? {
            break;
        }
        std::thread::yield_now();
    }
    let write = db.begin_write().map_err(failure)?;
    {
        let metadata = write.open_table(META).map_err(failure)?;
        if metadata.get(victim.as_slice()).map_err(failure)?.is_some() {
            return Err(failure("evicted history index was reopened"));
        }
        write
            .open_table(POSITIONS)
            .map_err(failure)?
            .remove((victim.as_slice(), ""))
            .map_err(failure)?;
        write.open_table(BYTES).map_err(failure)?.remove(victim.as_slice()).map_err(failure)?;
        crate::repository_activity::evict_repository_activity(&write, &victim)?;
    }
    write.commit().map_err(failure)?;
    Ok(true)
}
