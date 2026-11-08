use bincode::Options;
use redb::ReadableDatabase;
use redb::{Database, ReadableTable, ReadableTableMetadata, TableHandle};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{CommitIndexStatus, CommitNode, GraphDateBin, GraphDateMap, GraphDateSelection};

use crate::error::store_err;
use crate::schema::{
    COMMIT_INDEX_META, COMMIT_INDEX_NODES, COMMIT_INDEX_ROW_ORIGIN, COMMIT_INDEX_ROWS,
    GRAPH_DATE_CACHE_TABLE, GRAPH_HEAT_CACHE_TABLE,
};

const DATE_BIN_COUNT: usize = 64;
const MAX_DATE_INDEX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NODE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_STATUS_BYTES: u64 = 4_096;
const MAX_DATE_CACHE_REPOSITORIES: u64 = 4;
const MAX_HEAT_CACHE_ENTRIES: u64 = 50_000;
pub const GRAPH_INSIGHTS_CACHE_BUDGET_BYTES: u64 = 40 * 1024 * 1024;
const HEAT_ENCODING_VERSION: u8 = 1;
const HEAT_VERSION_BYTES: usize = size_of::<u8>();
const HEAT_FIELD_BYTES: usize = size_of::<u64>();
const HEAT_FILES_END: usize = HEAT_VERSION_BYTES + HEAT_FIELD_BYTES;
const HEAT_BYTES: usize = HEAT_FILES_END + HEAT_FIELD_BYTES;
const OPERATION: &str = "graph_insights";

pub struct GraphDateBins {
    earliest: i64,
    latest: i64,
    span: i128,
    count: usize,
}

impl GraphDateBins {
    pub fn new(earliest: i64, latest: i64) -> Result<Self, Error> {
        if earliest > latest {
            return Err(failure("date range is reversed"));
        }
        let span = i128::from(latest) - i128::from(earliest) + 1;
        let count = usize::try_from(span.min(DATE_BIN_COUNT as i128)).map_err(failure)?;
        Ok(Self { earliest, latest, span, count })
    }

    pub fn bin_count(&self) -> usize {
        self.count
    }

    pub fn index(&self, timestamp: i64) -> Result<usize, Error> {
        if !(self.earliest..=self.latest).contains(&timestamp) {
            return Err(failure("date is outside bin range"));
        }
        let offset =
            (i128::from(timestamp) - i128::from(self.earliest)) * self.count as i128 / self.span;
        usize::try_from(offset).map_err(failure)
    }

    pub fn bounds(&self, index: usize) -> Result<(i64, i64), Error> {
        if index >= self.count {
            return Err(failure("date bin exceeds range"));
        }
        let count = self.count as i128;
        let first = (self.span * index as i128 + count - 1) / count;
        let after = (self.span * (index as i128 + 1) + count - 1) / count;
        let start = i64::try_from(i128::from(self.earliest) + first).map_err(failure)?;
        let end = i64::try_from(i128::from(self.earliest) + after - 1).map_err(failure)?;
        Ok((start, end))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedCommitHeat {
    pub files_changed: u64,
    pub churn: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DateIndex {
    snapshot: String,
    indexed_count: u64,
    dates: Vec<(i64, u64)>,
}

fn failure(detail: impl std::fmt::Display) -> Error {
    store_err(OPERATION, GRAPH_DATE_CACHE_TABLE.name())(detail)
}

fn repository_key(repository_id: &str) -> Result<[u8; 32], Error> {
    if repository_id.is_empty() {
        return Err(failure("repository identity is empty"));
    }
    Ok(Sha256::digest(repository_id.as_bytes()).into())
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8], limit: u64) -> Result<T, Error> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(failure)
}

fn encode<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, Error> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_DATE_INDEX_BYTES)
        .serialize(value)
        .map_err(failure)
}

fn load_date_index(db: &Database, repository_id: &str, snapshot: &str) -> Result<DateIndex, Error> {
    let key = repository_key(repository_id)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(COMMIT_INDEX_META).map_err(failure)?;
    let stored = metadata
        .get(key.as_slice())
        .map_err(failure)?
        .ok_or_else(|| failure("commit index is unavailable"))?;
    let status: CommitIndexStatus = decode(stored.value(), MAX_STATUS_BYTES)?;
    drop(stored);
    if status.snapshot != snapshot {
        return Err(failure("commit index snapshot is stale"));
    }
    let cache = read.open_table(GRAPH_DATE_CACHE_TABLE).map_err(failure)?;
    if let Some(value) = cache.get(key.as_slice()).map_err(failure)? {
        let index: DateIndex = decode(value.value(), MAX_DATE_INDEX_BYTES)?;
        if index.snapshot == snapshot && index.indexed_count == status.indexed_count {
            return Ok(index);
        }
    }
    let rows = read.open_table(COMMIT_INDEX_ROWS).map_err(failure)?;
    let nodes = read.open_table(COMMIT_INDEX_NODES).map_err(failure)?;
    let origins = read.open_table(COMMIT_INDEX_ROW_ORIGIN).map_err(failure)?;
    let origin = origins.get(key.as_slice()).map_err(failure)?.map_or(0, |value| value.value());
    let end = origin
        .checked_add(status.indexed_count)
        .ok_or_else(|| failure("commit date index extent overflow"))?;
    let mut dates = Vec::new();
    let mut expected = 0_u64;
    for item in rows.range((key.as_slice(), origin)..(key.as_slice(), end)).map_err(failure)? {
        let (row_key, value) = item.map_err(failure)?;
        let (namespace, position) = row_key.value();
        if namespace != key.as_slice() || position != origin + expected {
            return Err(failure("commit date index has a missing row"));
        }
        let oid = std::str::from_utf8(value.value()).map_err(failure)?;
        let content = nodes
            .get((key.as_slice(), oid))
            .map_err(failure)?
            .ok_or_else(|| failure("commit date index content is missing"))?;
        let node: CommitNode = decode(content.value(), MAX_NODE_BYTES)?;
        if node.sha != oid {
            return Err(failure("commit date index identity mismatch"));
        }
        dates.push((node.author.timestamp, expected));
        expected = expected.checked_add(1).ok_or_else(|| failure("date position overflow"))?;
    }
    if expected != status.indexed_count {
        return Err(failure("commit date index is incomplete"));
    }
    dates.sort_unstable();
    let index = DateIndex { snapshot: snapshot.to_owned(), indexed_count: expected, dates };
    let bytes = encode(&index)?;
    drop(rows);
    drop(cache);
    drop(metadata);
    drop(read);
    let write = db.begin_write().map_err(failure)?;
    {
        let mut cache = write.open_table(GRAPH_DATE_CACHE_TABLE).map_err(failure)?;
        cache.insert(key.as_slice(), bytes.as_slice()).map_err(failure)?;
        let excess = cache.len().map_err(failure)?.saturating_sub(MAX_DATE_CACHE_REPOSITORIES);
        let victims = cache
            .iter()
            .map_err(failure)?
            .filter_map(|entry| match entry {
                Ok((candidate, _)) if candidate.value() != key.as_slice() => {
                    Some(Ok(candidate.value().to_vec()))
                }
                Ok(_) => None,
                Err(error) => Some(Err(failure(error))),
            })
            .take(excess as usize)
            .collect::<Result<Vec<_>, Error>>()?;
        for victim in victims {
            cache
                .remove(victim.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("date cache victim disappeared"))?;
        }
    }
    write.commit().map_err(failure)?;
    Ok(index)
}

pub fn graph_date_map(
    db: &Database,
    repository_id: &str,
    snapshot: &str,
) -> Result<GraphDateMap, Error> {
    let index = load_date_index(db, repository_id, snapshot)?;
    let Some(&(earliest, _)) = index.dates.first() else {
        return Ok(GraphDateMap {
            snapshot: index.snapshot,
            indexed_count: index.indexed_count,
            earliest_timestamp: 0,
            latest_timestamp: 0,
            bins: Vec::new(),
        });
    };
    let latest = index
        .dates
        .last()
        .map(|entry| entry.0)
        .ok_or_else(|| failure("date index lost its final entry"))?;
    let layout = GraphDateBins::new(earliest, latest)?;
    let mut counts = vec![0_u64; layout.bin_count()];
    for &(timestamp, _) in &index.dates {
        let bin = layout.index(timestamp)?;
        let count = counts.get_mut(bin).ok_or_else(|| failure("date bin exceeds range"))?;
        *count = count.checked_add(1).ok_or_else(|| failure("date bin count overflow"))?;
    }
    let bins = counts
        .into_iter()
        .enumerate()
        .map(|(bin, count)| {
            let (start_timestamp, _) = layout.bounds(bin)?;
            Ok(GraphDateBin { start_timestamp, count })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(GraphDateMap {
        snapshot: index.snapshot,
        indexed_count: index.indexed_count,
        earliest_timestamp: earliest,
        latest_timestamp: latest,
        bins,
    })
}

pub fn graph_date_selection(
    db: &Database,
    repository_id: &str,
    snapshot: &str,
    from_timestamp: i64,
    to_timestamp: i64,
) -> Result<GraphDateSelection, Error> {
    if from_timestamp > to_timestamp {
        return Err(Error::Validation { reason: "date range is reversed".to_string() });
    }
    let index = load_date_index(db, repository_id, snapshot)?;
    let first = index.dates.partition_point(|entry| entry.0 < from_timestamp);
    let end = index.dates.partition_point(|entry| entry.0 <= to_timestamp);
    let mut positions = index.dates[first..end].iter().map(|entry| entry.1);
    let first_position = positions.next();
    let (first_position, last_position) =
        positions.fold((first_position, first_position), |(min, max), position| {
            (
                Some(min.map_or(position, |value| value.min(position))),
                Some(max.map_or(position, |value| value.max(position))),
            )
        });
    Ok(GraphDateSelection {
        snapshot: index.snapshot,
        indexed_count: index.indexed_count,
        from_timestamp,
        to_timestamp,
        first_position,
        last_position,
    })
}

pub fn get_commit_heat(
    db: &Database,
    repository_id: &str,
    sha: &str,
) -> Result<Option<CachedCommitHeat>, Error> {
    let key = repository_key(repository_id)?;
    let read = db.begin_read().map_err(failure)?;
    let cache = read.open_table(GRAPH_HEAT_CACHE_TABLE).map_err(failure)?;
    let Some(value) = cache.get((key.as_slice(), sha)).map_err(failure)? else {
        return Ok(None);
    };
    let bytes = value.value();
    if bytes.len() != HEAT_BYTES || bytes[0] != HEAT_ENCODING_VERSION {
        return Err(failure("commit heat cache encoding is invalid"));
    }
    let files = <[u8; HEAT_FIELD_BYTES]>::try_from(&bytes[HEAT_VERSION_BYTES..HEAT_FILES_END])
        .map_err(failure)?;
    let churn =
        <[u8; HEAT_FIELD_BYTES]>::try_from(&bytes[HEAT_FILES_END..HEAT_BYTES]).map_err(failure)?;
    Ok(Some(CachedCommitHeat {
        files_changed: u64::from_le_bytes(files),
        churn: u64::from_le_bytes(churn),
    }))
}

pub fn put_commit_heat(
    db: &Database,
    repository_id: &str,
    entries: &[(String, CachedCommitHeat)],
) -> Result<(), Error> {
    let key = repository_key(repository_id)?;
    let write = db.begin_write().map_err(failure)?;
    {
        let mut cache = write.open_table(GRAPH_HEAT_CACHE_TABLE).map_err(failure)?;
        for (sha, heat) in entries {
            let mut bytes = [0; HEAT_BYTES];
            bytes[0] = HEAT_ENCODING_VERSION;
            bytes[HEAT_VERSION_BYTES..HEAT_FILES_END]
                .copy_from_slice(&heat.files_changed.to_le_bytes());
            bytes[HEAT_FILES_END..HEAT_BYTES].copy_from_slice(&heat.churn.to_le_bytes());
            cache.insert((key.as_slice(), sha.as_str()), bytes.as_slice()).map_err(failure)?;
        }
        let excess = cache.len().map_err(failure)?.saturating_sub(MAX_HEAT_CACHE_ENTRIES);
        let victims = cache
            .iter()
            .map_err(failure)?
            .take(excess as usize)
            .map(|entry| {
                let (candidate, _) = entry.map_err(failure)?;
                let (repository, sha) = candidate.value();
                Ok((repository.to_vec(), sha.to_owned()))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        for (repository, sha) in victims {
            cache
                .remove((repository.as_slice(), sha.as_str()))
                .map_err(failure)?
                .ok_or_else(|| failure("heat cache victim disappeared"))?;
        }
    }
    write.commit().map_err(failure)
}
