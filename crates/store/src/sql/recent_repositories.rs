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
const FRONT_ENTRY_COUNT: usize = 1;
const MAX_OPENED_AT_MILLIS: i64 = 8_640_000_000_000_000;
const INVALID_ENTRY: &str = "recent repository entry is invalid";
const TOO_MANY_ENTRIES: &str = "recent repository list exceeds its limit";
#[cfg(feature = "test-support")]
const WRITES_REFUSED: &str = "recent repository writes refused";
const RELOCATE_SOURCE_NOT_LISTED: &str = "relocated repository is not in the recent list";
const NOT_LISTED: &str = "repository is not in the recent list";
const PIN_LIMIT_REACHED: &str = "pinned repositories would fill the recent list";
const DUPLICATE_PATH: &str = "recent repository path occurs more than once";

fn validate(entries: &[RecentRepositoryEntry], limit: usize) -> Result<()> {
    if entries.len() > limit {
        return Err(Error::Validation { reason: TOO_MANY_ENTRIES.to_string() });
    }
    let mut paths = HashSet::new();
    for entry in entries {
        if entry.path.trim().is_empty()
            || entry.path.len() > RECENT_REPOSITORY_PATH_MAX_BYTES
            || entry.opened_at < 0
            || entry.opened_at > MAX_OPENED_AT_MILLIS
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
    validate(&entries, RECENT_REPOSITORY_LIMIT)?;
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
    write_recent_repositories(engine, profile, entries, RECENT_REPOSITORY_LIMIT).map(drop)
}

fn write_recent_repositories(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    entries: &[RecentRepositoryEntry],
    limit: usize,
) -> Result<Option<String>> {
    engine.commit_optimistic(|snapshot| {
        let pins = snapshot.scan_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))?;
        validate(entries, limit)?;
        let mut kept = entries.to_vec();
        let mut dropped_pin = None;
        if kept.len() > RECENT_REPOSITORY_LIMIT {
            let (evicted, _) = kept
                .iter()
                .enumerate()
                .skip(FRONT_ENTRY_COUNT)
                .rev()
                .min_by_key(|(_, entry)| pins.iter().any(|(_, pin)| pin.value == entry.path))
                .ok_or_else(|| Error::Validation { reason: TOO_MANY_ENTRIES.to_string() })?;
            let evicted = kept.remove(evicted);
            dropped_pin =
                pins.iter().any(|(_, pin)| pin.value == evicted.path).then_some(evicted.path);
        }
        let mut writes = WriteSet::new();
        writes.delete_prefix(&RECENT_REPOSITORIES, &profile_prefix(profile))?;
        stage_entries(&mut writes, profile, &kept)?;
        for (key, pin) in pins {
            if !kept.iter().any(|entry| entry.path == pin.value) {
                writes.delete(&PINNED_REPOSITORIES, &key)?;
            }
        }
        Ok((writes, dropped_pin))
    })
}

pub fn remove_recent_repository(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    path: &str,
) -> Result<RecentRepositoryEntry> {
    let key = entry_key(profile, path);
    engine.commit_optimistic(|snapshot| {
        let removed = list(snapshot, profile)?
            .into_iter()
            .find(|entry| entry.path == path)
            .ok_or_else(|| Error::Validation { reason: NOT_LISTED.to_string() })?;
        let mut writes = WriteSet::new();
        writes.delete(&RECENT_REPOSITORIES, &key)?;
        writes.delete(&PINNED_REPOSITORIES, &key)?;
        Ok((writes, removed))
    })
}

pub fn relocate_recent_repository(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    from: &str,
    to: &RecentRepositoryEntry,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let listed = list(snapshot, profile)?;
        let source = listed
            .iter()
            .find(|entry| entry.path == from)
            .ok_or_else(|| Error::Validation { reason: RELOCATE_SOURCE_NOT_LISTED.to_string() })?;
        let relocated = RecentRepositoryEntry { opened_at: source.opened_at, ..to.clone() };
        let mut entries = Vec::with_capacity(listed.len());
        for entry in &listed {
            if entry.path == from {
                entries.push(relocated.clone());
            } else if entry.path != to.path {
                entries.push(entry.clone());
            }
        }
        validate(&entries, RECENT_REPOSITORY_LIMIT)?;
        let pins = snapshot.scan_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))?;
        let was_pinned = pins.iter().any(|(_, pin)| pin.value == from);
        let mut writes = WriteSet::new();
        writes.delete_prefix(&RECENT_REPOSITORIES, &profile_prefix(profile))?;
        stage_entries(&mut writes, profile, &entries)?;
        for (key, pin) in pins {
            if pin.value == from {
                writes.delete(&PINNED_REPOSITORIES, &key)?;
            }
        }
        if was_pinned {
            writes.put(&PINNED_REPOSITORIES, &entry_key(profile, &to.path), &to.path)?;
        }
        Ok((writes, ()))
    })
}

pub fn list_pinned_repositories(
    engine: &Engine,
    profile: RecentRepositoryProfile,
) -> Result<Vec<String>> {
    let pins = engine.snapshot()?.scan_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))?;
    Ok(pins.into_iter().map(|(_, pin)| pin.value).collect())
}

pub fn set_pinned_repository(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    path: &str,
    pinned: bool,
) -> Result<()> {
    let key = entry_key(profile, path);
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if !pinned {
            writes.delete(&PINNED_REPOSITORIES, &key)?;
            return Ok((writes, ()));
        }
        if snapshot.get(&RECENT_REPOSITORIES, &key)?.is_none() {
            return Err(Error::Validation { reason: NOT_LISTED.to_string() });
        }
        let pins = snapshot.scan_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))?;
        if pins.iter().filter(|(_, pin)| pin.value != path).count() + 1 >= RECENT_REPOSITORY_LIMIT {
            return Err(Error::Validation { reason: PIN_LIMIT_REACHED.to_string() });
        }
        writes.put(&PINNED_REPOSITORIES, &key, &path.to_owned())?;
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

    pub async fn set_pinned_repository(
        &self,
        profile: RecentRepositoryProfile,
        path: String,
        pinned: bool,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&path, &pinned, &profile))?, move || {
            set_pinned_repository(durable.handle()?.as_ref(), profile, &path, pinned)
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
        self.write_recent_repositories(profile, entries, RECENT_REPOSITORY_LIMIT).await.map(drop)
    }

    pub async fn remove_recent_repository(
        &self,
        profile: RecentRepositoryProfile,
        path: String,
    ) -> Result<RecentRepositoryEntry> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&path, &profile))?, move || {
            remove_recent_repository(durable.handle()?.as_ref(), profile, &path)
        })
        .await
    }

    pub async fn relocate_recent_repository(
        &self,
        profile: RecentRepositoryProfile,
        from: String,
        to: RecentRepositoryEntry,
    ) -> Result<()> {
        #[cfg(feature = "test-support")]
        if self.recent_repository_writes_are_refused() {
            return Err(Error::Validation { reason: WRITES_REFUSED.to_string() });
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&from, &to, &profile))?, move || {
            relocate_recent_repository(durable.handle()?.as_ref(), profile, &from, &to)
        })
        .await
    }

    pub async fn record_recent_repositories(
        &self,
        profile: RecentRepositoryProfile,
        entries: Vec<RecentRepositoryEntry>,
    ) -> Result<Option<String>> {
        self.write_recent_repositories(profile, entries, RECENT_REPOSITORY_LIMIT + 1).await
    }

    async fn write_recent_repositories(
        &self,
        profile: RecentRepositoryProfile,
        entries: Vec<RecentRepositoryEntry>,
        limit: usize,
    ) -> Result<Option<String>> {
        #[cfg(feature = "test-support")]
        if self.recent_repository_writes_are_refused() {
            return Err(Error::Validation { reason: WRITES_REFUSED.to_string() });
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&entries, &profile))?, move || {
            write_recent_repositories(durable.handle()?.as_ref(), profile, &entries, limit)
        })
        .await
    }
}
