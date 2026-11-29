use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::remote_connect::{HOST_BYTES, USER_BYTES};
use shared_types::remote_path::MAX_SSH_ABSOLUTE_PATH_BYTES;
use shared_types::remote_protocol::MAX_DETAIL_CHARACTERS;

use crate::engine::{
    Engine, PINNED_REPOSITORIES, RECENT_REPOSITORIES, RecordKey, Snapshot, WriteSet,
};
use crate::sql::worker::{SqlStore, payload_bytes_of};

pub const RECENT_REPOSITORY_LIMIT: usize = 9;
const REMOTE_RECENT_SCHEME: &str = "remote:";
const REMOTE_RECENT_AUTHORITY_SEPARATOR: &str = "//";
const REMOTE_RECENT_QUERY_PREFIX: &str = "?user=";
const REMOTE_RECENT_PORT_SEPARATOR: &str = "&port=";
const REMOTE_RECENT_LABEL_SEPARATOR: &str = "&label=";
const REMOTE_RECENT_MAX_PORT_DIGITS: usize = u16::MAX.ilog10() as usize + 1;
const UTF8_MAX_BYTES_PER_CHARACTER: usize = 4;
const PERCENT_ENCODED_BYTE_LENGTH: usize = 3;
const REMOTE_RECENT_LABEL_MAX_BYTES: usize = MAX_DETAIL_CHARACTERS
    * UTF8_MAX_BYTES_PER_CHARACTER
    * PERCENT_ENCODED_BYTE_LENGTH
    * PERCENT_ENCODED_BYTE_LENGTH;
pub const RECENT_REPOSITORY_PATH_MAX_BYTES: usize = MAX_SSH_ABSOLUTE_PATH_BYTES
    + REMOTE_RECENT_SCHEME.len()
    + REMOTE_RECENT_AUTHORITY_SEPARATOR.len()
    + HOST_BYTES
    + REMOTE_RECENT_QUERY_PREFIX.len()
    + USER_BYTES
    + REMOTE_RECENT_PORT_SEPARATOR.len()
    + REMOTE_RECENT_MAX_PORT_DIGITS
    + REMOTE_RECENT_LABEL_SEPARATOR.len()
    + REMOTE_RECENT_LABEL_MAX_BYTES;
const MAX_OPENED_AT_MILLIS: i64 = 8_640_000_000_000_000;
const INVALID_ENTRY: &str = "recent repository entry is invalid";
const TOO_MANY_ENTRIES: &str = "recent repository list exceeds its limit";
#[cfg(feature = "test-support")]
const WRITES_REFUSED: &str = "recent repository writes refused";
const DUPLICATE_PATH: &str = "recent repository path occurs more than once";

fn valid_path(path: &str) -> bool {
    !path.trim().is_empty() && path.len() <= RECENT_REPOSITORY_PATH_MAX_BYTES
}

fn validate(entries: &[RecentRepositoryEntry]) -> Result<()> {
    if entries.len() > RECENT_REPOSITORY_LIMIT {
        return Err(Error::Validation { reason: TOO_MANY_ENTRIES.to_string() });
    }
    let mut paths = HashSet::new();
    for entry in entries {
        if !valid_path(&entry.path) || entry.opened_at < 0 || entry.opened_at > MAX_OPENED_AT_MILLIS
        {
            return Err(Error::Validation { reason: INVALID_ENTRY.to_string() });
        }
        if !paths.insert(entry.path.as_str()) {
            return Err(Error::Validation { reason: DUPLICATE_PATH.to_string() });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRecentRepository {
    path: String,
    opened_at: i64,
}

impl StoredRecentRepository {
    pub fn new(path: String, opened_at: i64) -> Self {
        Self { path, opened_at }
    }
}

fn profile_prefix(profile: RecentRepositoryProfile) -> RecordKey {
    RecordKey::new().text(profile.as_str())
}

fn entry_key(profile: RecentRepositoryProfile, path: &str) -> RecordKey {
    profile_prefix(profile).text(path)
}

fn list(
    snapshot: &Snapshot,
    profile: RecentRepositoryProfile,
) -> Result<Vec<RecentRepositoryEntry>> {
    let mut rows: Vec<StoredRecentRepository> = snapshot
        .scan_prefix(&RECENT_REPOSITORIES, &profile_prefix(profile))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect();
    if rows.len() > RECENT_REPOSITORY_LIMIT {
        return Err(Error::Validation { reason: TOO_MANY_ENTRIES.to_string() });
    }
    rows.sort_by(|left, right| {
        right.opened_at.cmp(&left.opened_at).then_with(|| left.path.cmp(&right.path))
    });
    let entries = rows
        .into_iter()
        .map(|row| RecentRepositoryEntry {
            path: row.path,
            opened_at: row.opened_at,
            availability: None,
            remote: None,
        })
        .collect::<Vec<_>>();
    validate(&entries)?;
    Ok(entries)
}

fn stage_entries(
    writes: &mut WriteSet,
    profile: RecentRepositoryProfile,
    entries: &[RecentRepositoryEntry],
) -> Result<()> {
    for entry in entries {
        writes.put(
            &RECENT_REPOSITORIES,
            &entry_key(profile, &entry.path),
            &StoredRecentRepository { path: entry.path.clone(), opened_at: entry.opened_at },
        )?;
    }
    Ok(())
}

pub fn list_recent_repositories(
    engine: &Engine,
    profile: RecentRepositoryProfile,
) -> Result<Vec<RecentRepositoryEntry>> {
    list(&engine.snapshot()?, profile)
}

pub fn replace_recent_repositories(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    entries: &[RecentRepositoryEntry],
) -> Result<()> {
    validate(entries)?;
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        writes.delete_prefix(&RECENT_REPOSITORIES, &profile_prefix(profile))?;
        stage_entries(&mut writes, profile, entries)?;
        for (key, pin) in snapshot.scan_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))? {
            if !entries.iter().any(|entry| entry.path == pin.value) {
                writes.delete(&PINNED_REPOSITORIES, &key)?;
            }
        }
        Ok((writes, ()))
    })
}

fn validate_pinned(paths: &[String]) -> Result<()> {
    if paths.len() > RECENT_REPOSITORY_LIMIT {
        return Err(Error::Validation { reason: TOO_MANY_ENTRIES.to_string() });
    }
    let mut seen = HashSet::new();
    for path in paths {
        if !valid_path(path) || !seen.insert(path.as_str()) {
            return Err(Error::Validation { reason: INVALID_ENTRY.to_string() });
        }
    }
    Ok(())
}

pub fn list_pinned_repositories(
    engine: &Engine,
    profile: RecentRepositoryProfile,
) -> Result<Vec<String>> {
    let paths: Vec<String> = engine
        .snapshot()?
        .scan_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect();
    validate_pinned(&paths)?;
    Ok(paths)
}

pub fn replace_pinned_repositories(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    paths: &[String],
) -> Result<()> {
    validate_pinned(paths)?;
    engine.commit_optimistic(|_| {
        let mut writes = WriteSet::new();
        writes.delete_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))?;
        for path in paths {
            writes.put(&PINNED_REPOSITORIES, &entry_key(profile, path), path)?;
        }
        Ok((writes, ()))
    })
}

impl SqlStore {
    pub async fn list_pinned_repositories(
        &self,
        profile: RecentRepositoryProfile,
    ) -> Result<Vec<String>> {
        let durable = self.durable_handle();
        self.read(move || list_pinned_repositories(durable.handle()?.as_ref(), profile)).await
    }

    pub async fn replace_pinned_repositories(
        &self,
        profile: RecentRepositoryProfile,
        paths: Vec<String>,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&paths, &profile))?, move || {
            replace_pinned_repositories(durable.handle()?.as_ref(), profile, &paths)
        })
        .await
    }

    pub async fn list_recent_repositories(
        &self,
        profile: RecentRepositoryProfile,
    ) -> Result<Vec<RecentRepositoryEntry>> {
        let durable = self.durable_handle();
        self.read(move || list_recent_repositories(durable.handle()?.as_ref(), profile)).await
    }

    pub async fn replace_recent_repositories(
        &self,
        profile: RecentRepositoryProfile,
        entries: Vec<RecentRepositoryEntry>,
    ) -> Result<()> {
        #[cfg(feature = "test-support")]
        if self.recent_repository_writes_are_refused() {
            return Err(Error::Validation { reason: WRITES_REFUSED.to_string() });
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&entries, &profile))?, move || {
            replace_recent_repositories(durable.handle()?.as_ref(), profile, &entries)
        })
        .await
    }
}
