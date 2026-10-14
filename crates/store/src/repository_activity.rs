use std::collections::{BTreeMap, HashSet};

use redb::{Database, ReadableTable, WriteTransaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::CommitNode;
use shared_types::repository_insights::{ActivityCommit, ActivityMatches, ActivitySelection};

use crate::schema::{
    REPOSITORY_ACTIVITY_COMMITS as COMMITS, REPOSITORY_ACTIVITY_DAYS as DAYS,
    REPOSITORY_ACTIVITY_LINE_META as LINE_META, REPOSITORY_ACTIVITY_LINE_STATS as LINE_STATS,
    REPOSITORY_ACTIVITY_META as META, REPOSITORY_ACTIVITY_RANK as RANK,
};

const OPERATION: &str = "repository_activity";
const SUBJECT: &str = "repository_activity_v1";
const COUNT_CACHE_VERSION: &str = "activity_counts_v1";
const LEGACY_LINE_CACHE_VERSION: &str = "non_merge_lines_v2";
const LINE_STATISTICS_CACHE_VERSION: &str = "non_merge_lines_v3";
const MAX_META_BYTES: u64 = 4096;
const MAX_DAY_BYTES: u64 = 65536;
const MAX_COMMIT_BYTES: u64 = 4096;
const MAX_LINE_STAT_BYTES: u64 = 128;
const LAST_LINE_STAT_KEY: &str = "\u{10ffff}";
const SHA1_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;
const MAX_SNAPSHOT_BYTES: usize = 1024;
const MAX_REPOSITORY_BYTES: usize = 16384;
const MAX_BATCH: usize = 10000;
const LINE_DAY_BATCH: usize = 128;
const LARGEST_PER_DAY: usize = 20;
const SUMMARY_CHARS: usize = 160;
const HOURS_PER_DAY: usize = 24;
const SECONDS_PER_HOUR: i64 = 3600;
const SECONDS_PER_DAY: i64 = 86400;
const DAY_KEY_BIAS: u64 = 1_u64 << 63;
const WEEKDAY_EPOCH_OFFSET: i64 = 3;
const DAYS_PER_WEEK: i64 = 7;
const MAX_SELECTION_LIMIT: u32 = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActivityMeta {
    snapshot: String,
    indexed_count: u64,
    cached_count: u64,
    ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LineMeta {
    snapshot: String,
    indexed_count: u64,
    ready: bool,
}

pub struct ActivityCoverage {
    pub indexed_count: u64,
    pub counts_complete: bool,
    pub line_indexed_count: u64,
    pub lines_complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityCachedDay {
    pub day: i64,
    pub commits: u64,
    pub additions: u64,
    pub deletions: u64,
    pub hours: [u64; HOURS_PER_DAY],
    pub largest: Vec<ActivityCommit>,
}

fn failure(error: impl std::fmt::Display) -> Error {
    crate::error::store_err(OPERATION, SUBJECT)(error)
}

fn key(repository: &str) -> Result<[u8; 32], Error> {
    if repository.is_empty() || repository.len() > MAX_REPOSITORY_BYTES {
        return Err(failure("invalid repository identity length"));
    }
    Ok(Sha256::digest(repository.as_bytes()).into())
}

fn validate_snapshot(snapshot: &str) -> Result<(), Error> {
    if snapshot.is_empty() || snapshot.len() > MAX_SNAPSHOT_BYTES {
        return Err(failure("invalid activity snapshot length"));
    }
    Ok(())
}

fn validate_oid(oid: &str) -> Result<(), Error> {
    if !matches!(oid.len(), SHA1_HEX_LENGTH | SHA256_HEX_LENGTH)
        || !oid.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(failure("invalid activity commit OID"));
    }
    Ok(())
}

fn cache_identity(snapshot: &str) -> String {
    format!("{COUNT_CACHE_VERSION}:{snapshot}")
}

fn rebuilding_identity(snapshot: &str) -> String {
    format!("{COUNT_CACHE_VERSION}:rebuilding:{snapshot}")
}

fn line_identity(snapshot: &str) -> String {
    format!("{LINE_STATISTICS_CACHE_VERSION}:{snapshot}")
}

fn legacy_identity(snapshot: &str) -> String {
    format!("{LEGACY_LINE_CACHE_VERSION}:{snapshot}")
}

fn active_identity(current: &str, snapshot: &str) -> bool {
    current == cache_identity(snapshot) || current == rebuilding_identity(snapshot)
}

fn line_status(
    read: &redb::ReadTransaction,
    repository_key: &[u8; 32],
    snapshot: &str,
) -> Result<(u64, bool), Error> {
    let lines = read.open_table(LINE_META).map_err(failure)?;
    let current = lines
        .get(repository_key.as_slice())
        .map_err(failure)?
        .map(|value| decode::<LineMeta>(value.value(), MAX_META_BYTES))
        .transpose()?;
    Ok(match current {
        Some(value) if value.snapshot == line_identity(snapshot) => {
            (value.indexed_count, value.ready)
        }
        _ => (0, false),
    })
}

pub fn begin_repository_activity_lines(
    db: &Database,
    repository: &str,
    snapshot: &str,
    indexed_count: u64,
) -> Result<(u64, bool), Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    let write = db.begin_write().map_err(failure)?;
    let mut lines = write.open_table(LINE_META).map_err(failure)?;
    let previous = lines
        .get(repository_key.as_slice())
        .map_err(failure)?
        .map(|value| decode::<LineMeta>(value.value(), MAX_META_BYTES))
        .transpose()?;
    let result = match previous {
        Some(current)
            if current.snapshot == line_identity(snapshot)
                && current.indexed_count <= indexed_count =>
        {
            let ready = current.ready && current.indexed_count == indexed_count;
            if current.ready && !ready {
                lines
                    .insert(
                        repository_key.as_slice(),
                        encode(&LineMeta { ready: false, ..current.clone() }, MAX_META_BYTES)?
                            .as_slice(),
                    )
                    .map_err(failure)?;
            }
            (current.indexed_count, ready)
        }
        _ => {
            lines
                .insert(
                    repository_key.as_slice(),
                    encode(
                        &LineMeta {
                            snapshot: line_identity(snapshot),
                            indexed_count: 0,
                            ready: false,
                        },
                        MAX_META_BYTES,
                    )?
                    .as_slice(),
                )
                .map_err(failure)?;
            (0, false)
        }
    };
    drop(lines);
    write.commit().map_err(failure)?;
    Ok(result)
}

pub fn get_repository_activity_line_statistics(
    db: &Database,
    repository: &str,
    nodes: &[CommitNode],
) -> Result<Vec<Option<(u64, u64)>>, Error> {
    let repository_key = key(repository)?;
    let read = db.begin_read().map_err(failure)?;
    let statistics = read.open_table(LINE_STATS).map_err(failure)?;
    nodes
        .iter()
        .map(|node| {
            validate_oid(&node.sha)?;
            statistics
                .get((repository_key.as_slice(), node.sha.as_str()))
                .map_err(failure)?
                .map(|value| decode(value.value(), MAX_LINE_STAT_BYTES))
                .transpose()
        })
        .collect()
}

pub fn append_repository_activity_lines(
    db: &Database,
    repository: &str,
    snapshot: &str,
    start: u64,
    commits: &[ActivityCommit],
) -> Result<u64, Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    if commits.is_empty() || commits.len() > MAX_BATCH {
        return Err(failure("activity line batch is outside the supported range"));
    }
    let end = start
        .checked_add(commits.len() as u64)
        .ok_or_else(|| failure("activity line coverage overflow"))?;
    let write = db.begin_write().map_err(failure)?;
    let mut lines = write.open_table(LINE_META).map_err(failure)?;
    let mut current: LineMeta = decode(
        lines
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("activity lines have not begun"))?
            .value(),
        MAX_META_BYTES,
    )?;
    if current.snapshot != line_identity(snapshot)
        || current.indexed_count != start
        || current.ready
    {
        return Err(failure("activity line append does not follow the current snapshot"));
    }
    let mut stored = write.open_table(COMMITS).map_err(failure)?;
    let mut statistics = write.open_table(LINE_STATS).map_err(failure)?;
    let mut rank = write.open_table(RANK).map_err(failure)?;
    for commit in commits {
        validate_oid(&commit.sha)?;
        let value = (commit.additions, commit.deletions);
        let existing = statistics
            .get((repository_key.as_slice(), commit.sha.as_str()))
            .map_err(failure)?
            .map(|record| decode::<(u64, u64)>(record.value(), MAX_LINE_STAT_BYTES))
            .transpose()?;
        match existing {
            Some(existing) if existing != value => {
                return Err(failure("immutable commit line statistics changed"));
            }
            Some(_) => {}
            None => {
                statistics
                    .insert(
                        (repository_key.as_slice(), commit.sha.as_str()),
                        encode(&value, MAX_LINE_STAT_BYTES)?.as_slice(),
                    )
                    .map_err(failure)?;
            }
        }
        let commit_key = commit_key(commit.timestamp, &commit.sha);
        let existing: ActivityCommit = decode(
            stored
                .get((repository_key.as_slice(), commit_key.as_slice()))
                .map_err(failure)?
                .ok_or_else(|| failure("activity line commit is missing"))?
                .value(),
            MAX_COMMIT_BYTES,
        )?;
        if existing.sha != commit.sha || existing.timestamp != commit.timestamp {
            return Err(failure("activity line commit identity changed"));
        }
        let updated =
            ActivityCommit { additions: commit.additions, deletions: commit.deletions, ..existing };
        if updated.additions > 0 || updated.deletions > 0 {
            let rank_key = rank_key(&updated);
            rank.insert((repository_key.as_slice(), rank_key.as_slice()), commit_key.as_slice())
                .map_err(failure)?;
        }
        stored
            .insert(
                (repository_key.as_slice(), commit_key.as_slice()),
                encode(&updated, MAX_COMMIT_BYTES)?.as_slice(),
            )
            .map_err(failure)?;
    }
    current.indexed_count = end;
    lines
        .insert(repository_key.as_slice(), encode(&current, MAX_META_BYTES)?.as_slice())
        .map_err(failure)?;
    drop(stored);
    drop(statistics);
    drop(rank);
    drop(lines);
    write.commit().map_err(failure)?;
    Ok(end)
}

pub fn finish_repository_activity_lines<C>(
    db: &Database,
    repository: &str,
    snapshot: &str,
    indexed_count: u64,
    mut checkpoint: C,
) -> Result<(), Error>
where
    C: FnMut() -> Result<(), Error>,
{
    checkpoint()?;
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    let read = db.begin_read().map_err(failure)?;
    let lines = read.open_table(LINE_META).map_err(failure)?;
    let current: LineMeta = decode(
        lines
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("activity lines have not begun"))?
            .value(),
        MAX_META_BYTES,
    )?;
    if current.snapshot != line_identity(snapshot) || current.indexed_count != indexed_count {
        return Err(failure("activity line coverage is incomplete"));
    }
    let commits = read.open_table(COMMITS).map_err(failure)?;
    let first = [0_u8; std::mem::size_of::<u64>()];
    let last = [u8::MAX; std::mem::size_of::<u64>() + 1];
    let mut grouped = BTreeMap::<i64, (u64, u64, Vec<ActivityCommit>)>::new();
    let mut count = 0_u64;
    for record in commits
        .range(
            (repository_key.as_slice(), first.as_slice())
                ..=(repository_key.as_slice(), last.as_slice()),
        )
        .map_err(failure)?
    {
        if count.is_multiple_of(LINE_DAY_BATCH as u64) {
            checkpoint()?;
        }
        let (_, value) = record.map_err(failure)?;
        let commit: ActivityCommit = decode(value.value(), MAX_COMMIT_BYTES)?;
        count = count.checked_add(1).ok_or_else(|| failure("activity line count overflow"))?;
        let entry = grouped.entry(commit.timestamp.div_euclid(SECONDS_PER_DAY)).or_insert((
            0,
            0,
            Vec::new(),
        ));
        entry.0 = entry
            .0
            .checked_add(commit.additions)
            .ok_or_else(|| failure("activity additions overflow"))?;
        entry.1 = entry
            .1
            .checked_add(commit.deletions)
            .ok_or_else(|| failure("activity deletions overflow"))?;
        if commit.additions > 0 || commit.deletions > 0 {
            entry.2.push(commit);
            entry.2.sort_by(|left, right| {
                (u128::from(right.additions) + u128::from(right.deletions))
                    .cmp(&(u128::from(left.additions) + u128::from(left.deletions)))
                    .then_with(|| left.sha.cmp(&right.sha))
            });
            entry.2.truncate(LARGEST_PER_DAY);
        }
    }
    if count != indexed_count {
        return Err(failure("activity line population differs from indexed history"));
    }
    drop(commits);
    drop(lines);
    drop(read);
    let grouped = grouped.into_iter().collect::<Vec<_>>();
    for batch in grouped.chunks(LINE_DAY_BATCH) {
        checkpoint()?;
        let write = db.begin_write().map_err(failure)?;
        let mut days = write.open_table(DAYS).map_err(failure)?;
        for (day, (additions, deletions, largest)) in batch {
            let mut cached: ActivityCachedDay = decode(
                days.get((repository_key.as_slice(), day_key(*day)))
                    .map_err(failure)?
                    .ok_or_else(|| failure("activity line day is missing"))?
                    .value(),
                MAX_DAY_BYTES,
            )?;
            if cached.day != *day {
                return Err(failure("activity line day key is inconsistent"));
            }
            cached.additions = *additions;
            cached.deletions = *deletions;
            cached.largest = largest.clone();
            days.insert(
                (repository_key.as_slice(), day_key(*day)),
                encode(&cached, MAX_DAY_BYTES)?.as_slice(),
            )
            .map_err(failure)?;
        }
        drop(days);
        write.commit().map_err(failure)?;
    }
    checkpoint()?;
    let write = db.begin_write().map_err(failure)?;
    let mut lines = write.open_table(LINE_META).map_err(failure)?;
    let mut current: LineMeta = decode(
        lines
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("activity lines disappeared"))?
            .value(),
        MAX_META_BYTES,
    )?;
    if current.snapshot != line_identity(snapshot) || current.indexed_count != indexed_count {
        return Err(failure("activity line snapshot changed"));
    }
    current.ready = true;
    lines
        .insert(repository_key.as_slice(), encode(&current, MAX_META_BYTES)?.as_slice())
        .map_err(failure)?;
    drop(lines);
    write.commit().map_err(failure)
}

fn encode<T: Serialize>(value: &T, limit: u64) -> Result<Vec<u8>, Error> {
    crate::bounded_record_codec::encode(value, limit, OPERATION, SUBJECT)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8], limit: u64) -> Result<T, Error> {
    crate::bounded_record_codec::decode(
        bytes,
        limit,
        OPERATION,
        SUBJECT,
        "activity cache record exceeds decode budget",
    )
}

fn day_key(day: i64) -> u64 {
    (day as u64) ^ DAY_KEY_BIAS
}

fn commit_key(timestamp: i64, sha: &str) -> Vec<u8> {
    let mut value = Vec::with_capacity(std::mem::size_of::<u64>() + sha.len());
    value.extend_from_slice(&day_key(timestamp.div_euclid(SECONDS_PER_DAY)).to_be_bytes());
    value.extend_from_slice(sha.as_bytes());
    value
}

fn rank_key(commit: &ActivityCommit) -> Vec<u8> {
    let mut value = Vec::with_capacity(
        std::mem::size_of::<u64>() + std::mem::size_of::<u128>() + commit.sha.len(),
    );
    value.extend_from_slice(&day_key(commit.timestamp.div_euclid(SECONDS_PER_DAY)).to_be_bytes());
    let score = u128::from(commit.additions) + u128::from(commit.deletions);
    value.extend_from_slice(&(!score).to_be_bytes());
    value.extend_from_slice(commit.sha.as_bytes());
    value
}

fn rank_bounds(day: i64) -> (Vec<u8>, Vec<u8>) {
    let first = day_key(day).to_be_bytes().to_vec();
    let mut last = first.clone();
    last.extend(std::iter::repeat_n(u8::MAX, std::mem::size_of::<u128>() + SHA256_HEX_LENGTH));
    (first, last)
}

pub(crate) fn migrate_activity_rank(write: &WriteTransaction) -> Result<(), Error> {
    let commits = write.open_table(COMMITS).map_err(failure)?;
    let mut records = Vec::new();
    for record in commits.iter().map_err(failure)? {
        let (record_key, value) = record.map_err(failure)?;
        let (repository, commit_key) = record_key.value();
        if repository.len() != 32 {
            return Err(failure("activity repository key is invalid"));
        }
        let commit: ActivityCommit = decode(value.value(), MAX_COMMIT_BYTES)?;
        if commit.additions > 0 || commit.deletions > 0 {
            records.push((repository.to_vec(), rank_key(&commit), commit_key.to_vec()));
        }
    }
    drop(commits);
    let mut rank = write.open_table(RANK).map_err(failure)?;
    for (repository, key, commit) in records {
        rank.insert((repository.as_slice(), key.as_slice()), commit.as_slice()).map_err(failure)?;
    }
    Ok(())
}

fn clear_activity(write: &WriteTransaction, repository_key: &[u8; 32]) -> Result<(), Error> {
    let mut days = write.open_table(DAYS).map_err(failure)?;
    let existing = days
        .range((repository_key.as_slice(), 0)..=(repository_key.as_slice(), u64::MAX))
        .map_err(failure)?
        .map(|record| record.map(|(key, _)| key.value().1).map_err(failure))
        .collect::<Result<Vec<_>, _>>()?;
    for day in existing {
        days.remove((repository_key.as_slice(), day)).map_err(failure)?;
    }
    let mut commits = write.open_table(COMMITS).map_err(failure)?;
    let first = [0_u8; std::mem::size_of::<u64>()];
    let last = [u8::MAX; std::mem::size_of::<u64>() + 1];
    let existing = commits
        .range(
            (repository_key.as_slice(), first.as_slice())
                ..=(repository_key.as_slice(), last.as_slice()),
        )
        .map_err(failure)?
        .map(|record| record.map(|(key, _)| key.value().1.to_vec()).map_err(failure))
        .collect::<Result<Vec<_>, _>>()?;
    for commit in existing {
        commits.remove((repository_key.as_slice(), commit.as_slice())).map_err(failure)?;
    }
    let mut rank = write.open_table(RANK).map_err(failure)?;
    let last_rank =
        vec![u8::MAX; std::mem::size_of::<u64>() + std::mem::size_of::<u128>() + SHA256_HEX_LENGTH];
    let existing = rank
        .range(
            (repository_key.as_slice(), first.as_slice())
                ..=(repository_key.as_slice(), last_rank.as_slice()),
        )
        .map_err(failure)?
        .map(|record| record.map(|(key, _)| key.value().1.to_vec()).map_err(failure))
        .collect::<Result<Vec<_>, _>>()?;
    for key in existing {
        rank.remove((repository_key.as_slice(), key.as_slice())).map_err(failure)?;
    }
    Ok(())
}

pub(crate) fn evict_repository_activity(
    write: &WriteTransaction,
    repository_key: &[u8; 32],
) -> Result<(), Error> {
    clear_activity(write, repository_key)?;
    let mut statistics = write.open_table(LINE_STATS).map_err(failure)?;
    let existing = statistics
        .range((repository_key.as_slice(), "")..=(repository_key.as_slice(), LAST_LINE_STAT_KEY))
        .map_err(failure)?
        .map(|record| {
            let (record_key, _) = record.map_err(failure)?;
            Ok(record_key.value().1.to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    for oid in existing {
        statistics.remove((repository_key.as_slice(), oid.as_str())).map_err(failure)?;
    }
    write.open_table(META).map_err(failure)?.remove(repository_key.as_slice()).map_err(failure)?;
    write
        .open_table(LINE_META)
        .map_err(failure)?
        .remove(repository_key.as_slice())
        .map_err(failure)?;
    Ok(())
}

fn reset_activity(db: &Database, repository_key: &[u8; 32], snapshot: &str) -> Result<(), Error> {
    let write = db.begin_write().map_err(failure)?;
    clear_activity(&write, repository_key)?;
    write
        .open_table(META)
        .map_err(failure)?
        .insert(
            repository_key.as_slice(),
            encode(
                &ActivityMeta {
                    snapshot: cache_identity(snapshot),
                    indexed_count: 0,
                    cached_count: 0,
                    ready: false,
                },
                MAX_META_BYTES,
            )?
            .as_slice(),
        )
        .map_err(failure)?;
    write.commit().map_err(failure)
}

pub fn begin_repository_activity(
    db: &Database,
    repository: &str,
    snapshot: &str,
    indexed_count: u64,
) -> Result<(u64, bool), Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    let write = db.begin_write().map_err(failure)?;
    let coverage;
    {
        let mut metadata = write.open_table(META).map_err(failure)?;
        let previous = metadata
            .get(repository_key.as_slice())
            .map_err(failure)?
            .map(|value| decode::<ActivityMeta>(value.value(), MAX_META_BYTES))
            .transpose()?;
        coverage = match previous {
            Some(previous)
                if previous.snapshot == cache_identity(snapshot)
                    && previous.indexed_count <= indexed_count =>
            {
                (previous.indexed_count, previous.ready)
            }
            Some(previous)
                if previous.snapshot == legacy_identity(snapshot)
                    || previous.snapshot == snapshot && previous.indexed_count <= indexed_count =>
            {
                metadata
                    .insert(
                        repository_key.as_slice(),
                        encode(
                            &ActivityMeta {
                                snapshot: cache_identity(snapshot),
                                ..previous.clone()
                            },
                            MAX_META_BYTES,
                        )?
                        .as_slice(),
                    )
                    .map_err(failure)?;
                (previous.indexed_count, previous.ready)
            }
            Some(previous) if previous.snapshot != cache_identity(snapshot) => {
                let compatible = previous.snapshot.starts_with(COUNT_CACHE_VERSION);
                if !compatible {
                    clear_activity(&write, &repository_key)?;
                }
                metadata
                    .insert(
                        repository_key.as_slice(),
                        encode(
                            &ActivityMeta {
                                snapshot: if compatible {
                                    rebuilding_identity(snapshot)
                                } else {
                                    cache_identity(snapshot)
                                },
                                indexed_count: 0,
                                cached_count: if compatible { previous.cached_count } else { 0 },
                                ready: false,
                            },
                            MAX_META_BYTES,
                        )?
                        .as_slice(),
                    )
                    .map_err(failure)?;
                (0, false)
            }
            _ => {
                clear_activity(&write, &repository_key)?;
                metadata
                    .insert(
                        repository_key.as_slice(),
                        encode(
                            &ActivityMeta {
                                snapshot: cache_identity(snapshot),
                                indexed_count: 0,
                                cached_count: 0,
                                ready: false,
                            },
                            MAX_META_BYTES,
                        )?
                        .as_slice(),
                    )
                    .map_err(failure)?;
                (0, false)
            }
        };
    }
    write.commit().map_err(failure)?;
    Ok(coverage)
}

pub fn rebind_repository_activity_snapshot(
    db: &Database,
    repository: &str,
    previous: &str,
    snapshot: &str,
    indexed_count: u64,
) -> Result<bool, Error> {
    validate_snapshot(previous)?;
    validate_snapshot(snapshot)?;
    let repository_key = key(repository)?;
    let write = db.begin_write().map_err(failure)?;
    {
        let mut counts = write.open_table(META).map_err(failure)?;
        let mut lines = write.open_table(LINE_META).map_err(failure)?;
        let current = counts
            .get(repository_key.as_slice())
            .map_err(failure)?
            .map(|value| decode::<ActivityMeta>(value.value(), MAX_META_BYTES))
            .transpose()?;
        let line = lines
            .get(repository_key.as_slice())
            .map_err(failure)?
            .map(|value| decode::<LineMeta>(value.value(), MAX_META_BYTES))
            .transpose()?;
        let (Some(mut current), Some(mut line)) = (current, line) else {
            return Ok(false);
        };
        if current.snapshot != cache_identity(previous)
            || current.indexed_count != indexed_count
            || !current.ready
            || line.snapshot != line_identity(previous)
            || line.indexed_count != indexed_count
            || !line.ready
        {
            return Ok(false);
        }
        current.snapshot = cache_identity(snapshot);
        line.snapshot = line_identity(snapshot);
        counts
            .insert(repository_key.as_slice(), encode(&current, MAX_META_BYTES)?.as_slice())
            .map_err(failure)?;
        lines
            .insert(repository_key.as_slice(), encode(&line, MAX_META_BYTES)?.as_slice())
            .map_err(failure)?;
    }
    write.commit().map_err(failure)?;
    Ok(true)
}

pub fn repository_activity_ready(
    db: &Database,
    repository: &str,
    snapshot: &str,
    indexed_count: u64,
) -> Result<bool, Error> {
    let repository_key = key(repository)?;
    let read = db.begin_read().map_err(failure)?;
    let counts = read.open_table(META).map_err(failure)?;
    let lines = read.open_table(LINE_META).map_err(failure)?;
    let count = counts
        .get(repository_key.as_slice())
        .map_err(failure)?
        .map(|value| decode::<ActivityMeta>(value.value(), MAX_META_BYTES))
        .transpose()?;
    let line = lines
        .get(repository_key.as_slice())
        .map_err(failure)?
        .map(|value| decode::<LineMeta>(value.value(), MAX_META_BYTES))
        .transpose()?;
    Ok(matches!((count, line), (Some(count), Some(line))
        if count.snapshot == cache_identity(snapshot)
            && count.indexed_count == indexed_count
            && count.cached_count == indexed_count
            && count.ready
            && line.snapshot == line_identity(snapshot)
            && line.indexed_count == indexed_count
            && line.ready))
}

pub struct ActivityDeltaWrites {
    pub commit_reads: usize,
    pub commit_writes: usize,
}

pub fn replace_repository_activity_prefix(
    db: &Database,
    repository: &str,
    previous: &str,
    snapshot: &str,
    old_count: u64,
    removed: &[CommitNode],
    added: &[ActivityCommit],
) -> Result<ActivityDeltaWrites, Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    let new_count = old_count
        .checked_sub(removed.len() as u64)
        .and_then(|count| count.checked_add(added.len() as u64))
        .ok_or_else(|| failure("activity delta count overflow"))?;
    let write = db.begin_write().map_err(failure)?;
    let mut counts = write.open_table(META).map_err(failure)?;
    let mut lines = write.open_table(LINE_META).map_err(failure)?;
    let mut count: ActivityMeta = decode(
        counts
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("activity cache has not begun"))?
            .value(),
        MAX_META_BYTES,
    )?;
    let mut line: LineMeta = decode(
        lines
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("activity lines have not begun"))?
            .value(),
        MAX_META_BYTES,
    )?;
    if count.snapshot != cache_identity(previous)
        || count.indexed_count != old_count
        || count.cached_count != old_count
        || !count.ready
        || line.snapshot != line_identity(previous)
        || line.indexed_count != old_count
        || !line.ready
    {
        return Err(failure("activity delta requires a complete previous snapshot"));
    }
    let mut commits = write.open_table(COMMITS).map_err(failure)?;
    let mut statistics = write.open_table(LINE_STATS).map_err(failure)?;
    let mut days = write.open_table(DAYS).map_err(failure)?;
    let mut changed = BTreeMap::<i64, ActivityCachedDay>::new();
    let mut rank = write.open_table(RANK).map_err(failure)?;
    let mut commit_reads = 0;
    let mut commit_writes = 0;
    for node in removed {
        validate_oid(&node.sha)?;
        let record_key = commit_key(node.committer.timestamp, &node.sha);
        let old = commits
            .remove((repository_key.as_slice(), record_key.as_slice()))
            .map_err(failure)?
            .ok_or_else(|| failure("activity delta removed commit is missing"))?;
        let old: ActivityCommit = decode(old.value(), MAX_COMMIT_BYTES)?;
        if old.sha != node.sha || old.timestamp != node.committer.timestamp {
            return Err(failure("activity delta removed commit differs"));
        }
        commit_reads += 1;
        commit_writes += 1;
        let day = old.timestamp.div_euclid(SECONDS_PER_DAY);
        if let std::collections::btree_map::Entry::Vacant(entry) = changed.entry(day) {
            let cached = days
                .get((repository_key.as_slice(), day_key(day)))
                .map_err(failure)?
                .ok_or_else(|| failure("activity delta day is missing"))?;
            entry.insert(decode(cached.value(), MAX_DAY_BYTES)?);
        }
        let cached =
            changed.get_mut(&day).ok_or_else(|| failure("activity delta day disappeared"))?;
        cached.commits =
            cached.commits.checked_sub(1).ok_or_else(|| failure("activity day underflow"))?;
        cached.additions = cached
            .additions
            .checked_sub(old.additions)
            .ok_or_else(|| failure("activity additions underflow"))?;
        cached.deletions = cached
            .deletions
            .checked_sub(old.deletions)
            .ok_or_else(|| failure("activity deletions underflow"))?;
        let hour = old.timestamp.rem_euclid(SECONDS_PER_DAY) / SECONDS_PER_HOUR;
        cached.hours[hour as usize] = cached.hours[hour as usize]
            .checked_sub(1)
            .ok_or_else(|| failure("activity hour underflow"))?;
        if old.additions > 0 || old.deletions > 0 {
            let rank_key = rank_key(&old);
            rank.remove((repository_key.as_slice(), rank_key.as_slice()))
                .map_err(failure)?
                .ok_or_else(|| failure("activity rank removed commit is missing"))?;
        }
    }
    for commit in added {
        validate_oid(&commit.sha)?;
        let record_key = commit_key(commit.timestamp, &commit.sha);
        if commits
            .get((repository_key.as_slice(), record_key.as_slice()))
            .map_err(failure)?
            .is_some()
        {
            return Err(failure("activity delta duplicates a commit"));
        }
        commit_reads += 1;
        let value = (commit.additions, commit.deletions);
        let prior = statistics
            .get((repository_key.as_slice(), commit.sha.as_str()))
            .map_err(failure)?
            .map(|record| decode::<(u64, u64)>(record.value(), MAX_LINE_STAT_BYTES))
            .transpose()?;
        if let Some(prior) = prior {
            if prior != value {
                return Err(failure("immutable commit line statistics changed"));
            }
        } else {
            statistics
                .insert(
                    (repository_key.as_slice(), commit.sha.as_str()),
                    encode(&value, MAX_LINE_STAT_BYTES)?.as_slice(),
                )
                .map_err(failure)?;
        }
        let mut bounded = commit.clone();
        bounded.summary = bounded.summary.chars().take(SUMMARY_CHARS).collect();
        commits
            .insert(
                (repository_key.as_slice(), record_key.as_slice()),
                encode(&bounded, MAX_COMMIT_BYTES)?.as_slice(),
            )
            .map_err(failure)?;
        if bounded.additions > 0 || bounded.deletions > 0 {
            let rank_key = rank_key(&bounded);
            rank.insert((repository_key.as_slice(), rank_key.as_slice()), record_key.as_slice())
                .map_err(failure)?;
        }
        commit_writes += 1;
        let day = commit.timestamp.div_euclid(SECONDS_PER_DAY);
        if let std::collections::btree_map::Entry::Vacant(entry) = changed.entry(day) {
            let cached = days
                .get((repository_key.as_slice(), day_key(day)))
                .map_err(failure)?
                .map(|value| decode::<ActivityCachedDay>(value.value(), MAX_DAY_BYTES))
                .transpose()?;
            let cached = match cached {
                Some(cached) => cached,
                None => ActivityCachedDay {
                    day,
                    commits: 0,
                    additions: 0,
                    deletions: 0,
                    hours: [0; HOURS_PER_DAY],
                    largest: Vec::new(),
                },
            };
            entry.insert(cached);
        }
        let cached =
            changed.get_mut(&day).ok_or_else(|| failure("activity delta day disappeared"))?;
        cached.commits =
            cached.commits.checked_add(1).ok_or_else(|| failure("activity day overflow"))?;
        cached.additions = cached
            .additions
            .checked_add(commit.additions)
            .ok_or_else(|| failure("activity additions overflow"))?;
        cached.deletions = cached
            .deletions
            .checked_add(commit.deletions)
            .ok_or_else(|| failure("activity deletions overflow"))?;
        let hour = commit.timestamp.rem_euclid(SECONDS_PER_DAY) / SECONDS_PER_HOUR;
        cached.hours[hour as usize] = cached.hours[hour as usize]
            .checked_add(1)
            .ok_or_else(|| failure("activity hour overflow"))?;
    }
    for (day, mut cached) in changed {
        let (first, last) = rank_bounds(day);
        cached.largest.clear();
        for record in rank
            .range(
                (repository_key.as_slice(), first.as_slice())
                    ..=(repository_key.as_slice(), last.as_slice()),
            )
            .map_err(failure)?
            .take(LARGEST_PER_DAY)
        {
            let (_, commit_key) = record.map_err(failure)?;
            let candidate = commits
                .get((repository_key.as_slice(), commit_key.value()))
                .map_err(failure)?
                .ok_or_else(|| failure("activity ranked commit is missing"))?;
            cached.largest.push(decode(candidate.value(), MAX_COMMIT_BYTES)?);
            commit_reads += 1;
        }
        if cached.commits == 0 {
            days.remove((repository_key.as_slice(), day_key(day))).map_err(failure)?;
        } else {
            days.insert(
                (repository_key.as_slice(), day_key(day)),
                encode(&cached, MAX_DAY_BYTES)?.as_slice(),
            )
            .map_err(failure)?;
        }
    }
    count.snapshot = cache_identity(snapshot);
    count.indexed_count = new_count;
    count.cached_count = new_count;
    line.snapshot = line_identity(snapshot);
    line.indexed_count = new_count;
    counts
        .insert(repository_key.as_slice(), encode(&count, MAX_META_BYTES)?.as_slice())
        .map_err(failure)?;
    lines
        .insert(repository_key.as_slice(), encode(&line, MAX_META_BYTES)?.as_slice())
        .map_err(failure)?;
    drop(days);
    drop(rank);
    drop(statistics);
    drop(commits);
    drop(lines);
    drop(counts);
    write.commit().map_err(failure)?;
    Ok(ActivityDeltaWrites { commit_reads, commit_writes })
}

pub fn missing_repository_activity(
    db: &Database,
    repository: &str,
    snapshot: &str,
    nodes: &[CommitNode],
) -> Result<Vec<bool>, Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(META).map_err(failure)?;
    let current: ActivityMeta = decode(
        metadata
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("activity cache has not begun"))?
            .value(),
        MAX_META_BYTES,
    )?;
    if !active_identity(&current.snapshot, snapshot) {
        return Err(failure("activity cache snapshot changed"));
    }
    let commits = read.open_table(COMMITS).map_err(failure)?;
    nodes
        .iter()
        .map(|node| {
            let key = commit_key(node.committer.timestamp, &node.sha);
            Ok(commits.get((repository_key.as_slice(), key.as_slice())).map_err(failure)?.is_none())
        })
        .collect()
}

pub fn append_repository_activity(
    db: &Database,
    repository: &str,
    snapshot: &str,
    start: u64,
    span: usize,
    commits: &[ActivityCommit],
) -> Result<u64, Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    if span == 0 || span > MAX_BATCH || commits.len() > span {
        return Err(failure("activity batch is outside the supported range"));
    }
    let end =
        start.checked_add(span as u64).ok_or_else(|| failure("activity coverage overflow"))?;
    let mut grouped = BTreeMap::<i64, Vec<&ActivityCommit>>::new();
    for commit in commits {
        grouped.entry(commit.timestamp.div_euclid(SECONDS_PER_DAY)).or_default().push(commit);
    }
    let write = db.begin_write().map_err(failure)?;
    {
        let mut metadata = write.open_table(META).map_err(failure)?;
        let mut current: ActivityMeta = decode(
            metadata
                .get(repository_key.as_slice())
                .map_err(failure)?
                .ok_or_else(|| failure("activity cache has not begun"))?
                .value(),
            MAX_META_BYTES,
        )?;
        if !active_identity(&current.snapshot, snapshot) || current.indexed_count != start {
            return Err(failure("activity append does not follow the current snapshot"));
        }
        let mut days = write.open_table(DAYS).map_err(failure)?;
        for (day, batch) in grouped {
            let cached = days
                .get((repository_key.as_slice(), day_key(day)))
                .map_err(failure)?
                .map(|value| decode::<ActivityCachedDay>(value.value(), MAX_DAY_BYTES))
                .transpose()?;
            let mut cached = match cached {
                Some(cached) if cached.day == day => cached,
                Some(_) => return Err(failure("activity cache day key is inconsistent")),
                None => ActivityCachedDay {
                    day,
                    commits: 0,
                    additions: 0,
                    deletions: 0,
                    hours: [0; HOURS_PER_DAY],
                    largest: Vec::new(),
                },
            };
            for commit in batch {
                cached.commits = cached
                    .commits
                    .checked_add(1)
                    .ok_or_else(|| failure("activity commit count overflow"))?;
                cached.additions = cached
                    .additions
                    .checked_add(commit.additions)
                    .ok_or_else(|| failure("activity additions overflow"))?;
                cached.deletions = cached
                    .deletions
                    .checked_add(commit.deletions)
                    .ok_or_else(|| failure("activity deletions overflow"))?;
                let hour = commit.timestamp.rem_euclid(SECONDS_PER_DAY) / SECONDS_PER_HOUR;
                let slot = &mut cached.hours[hour as usize];
                *slot = slot.checked_add(1).ok_or_else(|| failure("activity hour overflow"))?;
                let mut candidate = commit.clone();
                candidate.summary = candidate.summary.chars().take(SUMMARY_CHARS).collect();
                if candidate.additions > 0 || candidate.deletions > 0 {
                    cached.largest.push(candidate);
                }
            }
            cached.largest.sort_by(|left, right| {
                (u128::from(right.additions) + u128::from(right.deletions))
                    .cmp(&(u128::from(left.additions) + u128::from(left.deletions)))
                    .then_with(|| left.sha.cmp(&right.sha))
            });
            cached.largest.truncate(LARGEST_PER_DAY);
            days.insert(
                (repository_key.as_slice(), day_key(day)),
                encode(&cached, MAX_DAY_BYTES)?.as_slice(),
            )
            .map_err(failure)?;
        }
        let mut indexed_commits = write.open_table(COMMITS).map_err(failure)?;
        for commit in commits {
            let commit_key = commit_key(commit.timestamp, &commit.sha);
            if indexed_commits
                .get((repository_key.as_slice(), commit_key.as_slice()))
                .map_err(failure)?
                .is_some()
            {
                return Err(failure("activity commit was already cached"));
            }
            let mut bounded = commit.clone();
            bounded.summary = bounded.summary.chars().take(SUMMARY_CHARS).collect();
            indexed_commits
                .insert(
                    (repository_key.as_slice(), commit_key.as_slice()),
                    encode(&bounded, MAX_COMMIT_BYTES)?.as_slice(),
                )
                .map_err(failure)?;
        }
        current.indexed_count = end;
        current.cached_count = current
            .cached_count
            .checked_add(commits.len() as u64)
            .ok_or_else(|| failure("activity cached count overflow"))?;
        current.ready = false;
        metadata
            .insert(repository_key.as_slice(), encode(&current, MAX_META_BYTES)?.as_slice())
            .map_err(failure)?;
    }
    write.commit().map_err(failure)?;
    Ok(end)
}

pub fn finish_repository_activity(
    db: &Database,
    repository: &str,
    snapshot: &str,
    indexed_count: u64,
    membership: &HashSet<String>,
) -> Result<(), Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    if membership.len() as u64 != indexed_count {
        return Err(failure("activity membership differs from indexed history"));
    }
    let read = db.begin_read().map_err(failure)?;
    let metadata = read.open_table(META).map_err(failure)?;
    let current: ActivityMeta = decode(
        metadata
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("activity cache has not begun"))?
            .value(),
        MAX_META_BYTES,
    )?;
    if !active_identity(&current.snapshot, snapshot) || current.indexed_count != indexed_count {
        return Err(failure("activity coverage differs from indexed history"));
    }
    let retained = if current.cached_count != indexed_count
        || current.snapshot == rebuilding_identity(snapshot)
    {
        let commits = read.open_table(COMMITS).map_err(failure)?;
        let first = [0_u8; std::mem::size_of::<u64>()];
        let last = [u8::MAX; std::mem::size_of::<u64>() + 1];
        let retained = commits
            .range(
                (repository_key.as_slice(), first.as_slice())
                    ..=(repository_key.as_slice(), last.as_slice()),
            )
            .map_err(failure)?
            .map(|record| {
                record.map_err(failure).and_then(|(_, value)| {
                    decode::<ActivityCommit>(value.value(), MAX_COMMIT_BYTES)
                })
            })
            .filter_map(|result| match result {
                Ok(commit) if membership.contains(&commit.sha) => Some(Ok(commit)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect::<Result<Vec<_>, _>>()?;
        if retained.len() as u64 != indexed_count {
            return Err(failure("activity cache is missing an indexed commit"));
        }
        Some(retained)
    } else {
        None
    };
    drop(metadata);
    drop(read);
    if let Some(retained) = retained {
        reset_activity(db, &repository_key, snapshot)?;
        let mut coverage = 0_u64;
        for chunk in retained.chunks(MAX_BATCH) {
            coverage =
                append_repository_activity(db, repository, snapshot, coverage, chunk.len(), chunk)?;
        }
        if coverage != indexed_count {
            return Err(failure("activity cache rebuild coverage is incomplete"));
        }
    }
    let write = db.begin_write().map_err(failure)?;
    let mut metadata = write.open_table(META).map_err(failure)?;
    let mut current: ActivityMeta = decode(
        metadata
            .get(repository_key.as_slice())
            .map_err(failure)?
            .ok_or_else(|| failure("activity cache has not begun"))?
            .value(),
        MAX_META_BYTES,
    )?;
    if !active_identity(&current.snapshot, snapshot)
        || current.indexed_count != indexed_count
        || current.cached_count != indexed_count
    {
        return Err(failure("activity cache completion is inconsistent"));
    }
    current.snapshot = cache_identity(snapshot);
    current.ready = true;
    metadata
        .insert(repository_key.as_slice(), encode(&current, MAX_META_BYTES)?.as_slice())
        .map_err(failure)?;
    drop(metadata);
    write.commit().map_err(failure)
}

pub fn get_repository_activity_days(
    db: &Database,
    repository: &str,
    snapshot: &str,
    from_day: i64,
    through_day: i64,
) -> Result<Option<(ActivityCoverage, Vec<ActivityCachedDay>)>, Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    if from_day > through_day {
        return Err(failure("activity day range is reversed"));
    }
    let read = db.begin_read().map_err(failure)?;
    let metadata = match read.open_table(META) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => return Err(failure(error)),
    };
    let current = metadata
        .get(repository_key.as_slice())
        .map_err(failure)?
        .map(|value| decode::<ActivityMeta>(value.value(), MAX_META_BYTES))
        .transpose()?;
    let Some(current) = current.filter(|value| value.snapshot == cache_identity(snapshot)) else {
        return Ok(None);
    };
    let days = read.open_table(DAYS).map_err(failure)?;
    let mut selected = days
        .range(
            (repository_key.as_slice(), day_key(from_day))
                ..=(repository_key.as_slice(), day_key(through_day)),
        )
        .map_err(failure)?
        .map(|record| {
            record
                .map_err(failure)
                .and_then(|(_, value)| decode::<ActivityCachedDay>(value.value(), MAX_DAY_BYTES))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (line_indexed_count, lines_complete) = line_status(&read, &repository_key, snapshot)?;
    if !lines_complete {
        for day in &mut selected {
            day.additions = 0;
            day.deletions = 0;
            day.largest.clear();
        }
    }
    Ok(Some((
        ActivityCoverage {
            indexed_count: current.indexed_count,
            counts_complete: current.ready,
            line_indexed_count,
            lines_complete,
        },
        selected,
    )))
}

pub fn get_repository_activity_commits(
    db: &Database,
    repository: &str,
    snapshot: &str,
    selection: &ActivitySelection,
) -> Result<Option<ActivityMatches>, Error> {
    let repository_key = key(repository)?;
    validate_snapshot(snapshot)?;
    if selection.from_day > selection.through_day
        || selection.limit == 0
        || selection.limit > MAX_SELECTION_LIMIT
        || selection.weekday.is_some_and(|weekday| weekday >= DAYS_PER_WEEK as u8)
        || selection.hour.is_some_and(|hour| hour as usize >= HOURS_PER_DAY)
    {
        return Err(failure("activity selection is invalid"));
    }
    let read = db.begin_read().map_err(failure)?;
    let metadata = match read.open_table(META) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => return Err(failure(error)),
    };
    let current = metadata
        .get(repository_key.as_slice())
        .map_err(failure)?
        .map(|value| decode::<ActivityMeta>(value.value(), MAX_META_BYTES))
        .transpose()?;
    if !current.is_some_and(|value| value.snapshot == cache_identity(snapshot)) {
        return Ok(None);
    }
    let lower = day_key(selection.from_day).to_be_bytes().to_vec();
    let mut upper = day_key(selection.through_day).to_be_bytes().to_vec();
    upper.push(u8::MAX);
    let commits = read.open_table(COMMITS).map_err(failure)?;
    let (_, lines_complete) = line_status(&read, &repository_key, snapshot)?;
    let records = commits
        .range(
            (repository_key.as_slice(), lower.as_slice())
                ..=(repository_key.as_slice(), upper.as_slice()),
        )
        .map_err(failure)?;
    let mut matches = Vec::new();
    let mut skipped = 0_u64;
    let mut has_more = false;
    for record in records {
        let (_, value) = record.map_err(failure)?;
        let commit: ActivityCommit = decode(value.value(), MAX_COMMIT_BYTES)?;
        let day = commit.timestamp.div_euclid(SECONDS_PER_DAY);
        if day < selection.from_day || day > selection.through_day {
            return Err(failure("activity commit is outside its day key"));
        }
        let weekday = (day + WEEKDAY_EPOCH_OFFSET).rem_euclid(DAYS_PER_WEEK) as u8;
        let hour = (commit.timestamp.rem_euclid(SECONDS_PER_DAY) / SECONDS_PER_HOUR) as u8;
        if selection.weekday.is_some_and(|selected| selected != weekday)
            || selection.hour.is_some_and(|selected| selected != hour)
        {
            continue;
        }
        if skipped < selection.offset {
            skipped += 1;
            continue;
        }
        if matches.len() == selection.limit as usize {
            has_more = true;
            break;
        }
        let mut commit = commit;
        if !lines_complete {
            commit.additions = 0;
            commit.deletions = 0;
        }
        matches.push(commit);
    }
    Ok(Some(ActivityMatches { commits: matches, has_more }))
}
