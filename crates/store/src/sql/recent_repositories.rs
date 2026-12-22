use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::remote_connect::{HOST_BYTES, USER_BYTES};
use shared_types::remote_path::MAX_SSH_ABSOLUTE_PATH_BYTES;
use shared_types::remote_protocol::MAX_DETAIL_CHARACTERS;

use crate::engine::{
    Engine, PINNED_REPOSITORIES, RECENT_REPOSITORIES, Record, RecordKey, RecordVersion, Snapshot,
    WriteSet,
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
const ORDER_EXHAUSTED: &str = "recent repository order is exhausted";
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

type StoredRow = (RecordKey, Record<StoredRecentRepository>);

fn stored_rows(snapshot: &Snapshot, profile: RecentRepositoryProfile) -> Result<Vec<StoredRow>> {
    snapshot.scan_prefix(&RECENT_REPOSITORIES, &profile_prefix(profile))
}

fn listed(stored: &[StoredRow]) -> Result<Vec<RecentRepositoryEntry>> {
    let mut entries: Vec<RecentRepositoryEntry> = stored
        .iter()
        .map(|(_, record)| RecentRepositoryEntry {
            path: record.value.path.clone(),
            opened_at: record.value.opened_at,
            availability: None,
            remote: None,
        })
        .collect();
    entries.sort_by(|left, right| {
        right.opened_at.cmp(&left.opened_at).then_with(|| left.path.cmp(&right.path))
    });
    validate(&entries, RECENT_REPOSITORY_LIMIT)?;
    Ok(entries)
}

fn stage_list(
    writes: &mut WriteSet,
    profile: RecentRepositoryProfile,
    stored: &[StoredRow],
    entries: &[RecentRepositoryEntry],
) -> Result<()> {
    for (key, record) in stored {
        if !entries.iter().any(|entry| entry.path == record.value.path) {
            writes.delete_if(&RECENT_REPOSITORIES, key, record.version)?;
        }
    }
    for entry in entries {
        let version = stored
            .iter()
            .find(|(_, record)| record.value.path == entry.path)
            .map_or(RecordVersion::ABSENT, |(_, record)| record.version);
        writes.put_if(
            &RECENT_REPOSITORIES,
            &entry_key(profile, &entry.path),
            version,
            &StoredRecentRepository::new(entry.path.clone(), entry.opened_at),
        )?;
    }
    Ok(())
}

pub fn list_recent_repositories(
    engine: &Engine,
    profile: RecentRepositoryProfile,
) -> Result<Vec<RecentRepositoryEntry>> {
    listed(&stored_rows(&engine.snapshot()?, profile)?)
}

fn stage_replacement(
    snapshot: &Snapshot,
    profile: RecentRepositoryProfile,
    stored: &[StoredRow],
    entries: &[RecentRepositoryEntry],
) -> Result<WriteSet> {
    let mut writes = WriteSet::new();
    stage_list(&mut writes, profile, stored, entries)?;
    for (key, pin) in snapshot.scan_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))? {
        if !entries.iter().any(|entry| entry.path == pin.value) {
            writes.delete(&PINNED_REPOSITORIES, &key)?;
        }
    }
    Ok(writes)
}

pub fn replace_recent_repositories(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    entries: &[RecentRepositoryEntry],
) -> Result<()> {
    validate(entries, RECENT_REPOSITORY_LIMIT)?;
    engine.commit_optimistic(|snapshot| {
        let stored = stored_rows(snapshot, profile)?;
        Ok((stage_replacement(snapshot, profile, &stored, entries)?, ()))
    })
}

pub fn record_recent_repository(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    entry: &RecentRepositoryEntry,
    supersedes: impl Fn(&str) -> Result<bool>,
) -> Result<Option<String>> {
    engine.commit_optimistic(|snapshot| {
        let stored = stored_rows(snapshot, profile)?;
        let mut front = entry.clone();
        let mut kept = Vec::new();
        for existing in listed(&stored)? {
            if existing.path == entry.path || supersedes(&existing.path)? {
                continue;
            }
            let after = existing
                .opened_at
                .checked_add(1)
                .ok_or_else(|| Error::Validation { reason: ORDER_EXHAUSTED.to_string() })?;
            front.opened_at = front.opened_at.max(after);
            kept.push(existing);
        }
        kept.insert(0, front);
        validate(&kept, RECENT_REPOSITORY_LIMIT + FRONT_ENTRY_COUNT)?;
        let mut dropped_pin = None;
        if kept.len() > RECENT_REPOSITORY_LIMIT {
            let pins = snapshot.scan_prefix(&PINNED_REPOSITORIES, &profile_prefix(profile))?;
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
        Ok((stage_replacement(snapshot, profile, &stored, &kept)?, dropped_pin))
    })
}

pub fn remove_recent_repository(
    engine: &Engine,
    profile: RecentRepositoryProfile,
    path: &str,
) -> Result<RecentRepositoryEntry> {
    let key = entry_key(profile, path);
    engine.commit_optimistic(|snapshot| {
        let removed = listed(&stored_rows(snapshot, profile)?)?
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
        let stored = stored_rows(snapshot, profile)?;
        let current = listed(&stored)?;
        let source = current
            .iter()
            .find(|entry| entry.path == from)
            .ok_or_else(|| Error::Validation { reason: RELOCATE_SOURCE_NOT_LISTED.to_string() })?;
        let relocated = RecentRepositoryEntry { opened_at: source.opened_at, ..to.clone() };
        let mut entries = Vec::with_capacity(current.len());
        for entry in &current {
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
        stage_list(&mut writes, profile, &stored, &entries)?;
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
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&entries, &profile))?, move || {
            replace_recent_repositories(durable.handle()?.as_ref(), profile, &entries)
        })
        .await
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
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&from, &to, &profile))?, move || {
            relocate_recent_repository(durable.handle()?.as_ref(), profile, &from, &to)
        })
        .await
    }

    pub async fn record_recent_repository(
        &self,
        profile: RecentRepositoryProfile,
        entry: RecentRepositoryEntry,
        supersedes: impl Fn(&str) -> Result<bool> + Send + 'static,
    ) -> Result<Option<String>> {
        #[cfg(feature = "test-support")]
        if self.recent_repository_writes_are_refused() {
            return Err(Error::Validation { reason: WRITES_REFUSED.to_string() });
        }
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&entry, &profile))?, move || {
            record_recent_repository(durable.handle()?.as_ref(), profile, &entry, supersedes)
        })
        .await
    }
}
