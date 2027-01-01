use serde::{Deserialize, Serialize};
use shared_errors::Result;
use shared_types::ReleaseAvailability;
use std::path::Path;

use crate::cache_engine::{RebuildableEngine, cache_engine_path, with_existing_engine};
use crate::engine::{Engine, REGISTRY_RELEASES, RecordKey, Snapshot};

const RELEASE_BUDGET: usize = 5000;
const EVICTION_STEP: usize = RELEASE_BUDGET / 10;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct CachedReleases {
    fetched_at_unix: u64,
    releases: ReleaseAvailability,
}

fn record(key_parts: &[&str]) -> RecordKey {
    key_parts.iter().fold(RecordKey::new(), |key, part| key.text(part))
}

pub fn read_saved_releases<T>(
    app_data_dir: &Path,
    read: impl FnOnce(&Snapshot) -> Result<T>,
) -> Result<Option<T>> {
    if !cache_engine_path(app_data_dir).is_file() {
        return Ok(None);
    }
    with_existing_engine(app_data_dir, RebuildableEngine::Cache, |engine| read(&engine.snapshot()?))
        .map(Some)
}

pub fn get_registry_release_cache(
    snapshot: &Snapshot,
    key_parts: &[&str],
    now_unix: u64,
    max_age_seconds: u64,
) -> Result<Option<ReleaseAvailability>> {
    Ok(snapshot
        .get(&REGISTRY_RELEASES, &record(key_parts))?
        .map(|found| found.value)
        .filter(|cached| now_unix.saturating_sub(cached.fetched_at_unix) <= max_age_seconds)
        .map(|cached| cached.releases))
}

pub fn put_registry_release_cache(
    engine: &Engine,
    key_parts: &[&str],
    now_unix: u64,
    releases: &ReleaseAvailability,
) -> Result<()> {
    let written = record(key_parts);
    let held = CachedReleases { fetched_at_unix: now_unix, releases: releases.clone() };
    engine.update(|snapshot, writes| {
        writes.put(&REGISTRY_RELEASES, &written, &held)?;
        let mut others = snapshot.keys_in_prefix(&REGISTRY_RELEASES, &RecordKey::new())?;
        others.retain(|key| key != &written);
        if others.len() < RELEASE_BUDGET {
            return Ok(());
        }
        let mut ranked = Vec::with_capacity(others.len());
        for key in others {
            let saved = snapshot.get(&REGISTRY_RELEASES, &key)?;
            ranked.push((saved.map(|found| found.value.fetched_at_unix), key));
        }
        ranked.sort_by_key(|(saved, _)| *saved);
        for (_, key) in ranked.into_iter().take(EVICTION_STEP) {
            writes.delete(&REGISTRY_RELEASES, &key)?;
        }
        Ok(())
    })
}
