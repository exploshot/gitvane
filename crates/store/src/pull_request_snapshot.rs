use shared_errors::{Error, Result};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotResource, SnapshotResourceState,
};

use crate::SqlStore;
use crate::engine::{
    Keyspace, PULL_REQUEST_SNAPSHOT_BODY_BYTES, PULL_REQUEST_SNAPSHOT_CHECKS,
    PULL_REQUEST_SNAPSHOT_COMMENTS, PULL_REQUEST_SNAPSHOT_COMMITS, PULL_REQUEST_SNAPSHOT_FILES,
    PULL_REQUEST_SNAPSHOT_MANIFESTS, Record, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::pull_request_snapshot_bodies::invalidate_checks;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotEvictionOutcome {
    Evicted,
    AlreadyEvicted,
    Protected,
}

pub const PULL_REQUEST_SNAPSHOT_TABLE: &str = "pull_request_snapshot_manifests";
const NEGATIVE_PINNED_AT: &str = "pinned_at must not be negative";
const NOT_CACHED: &str = "pull request snapshot is not cached";
const EMPTY_REPOSITORY: &str = "provider repository id must not be empty";

pub(crate) fn body_keyspaces() -> [&'static Keyspace<String>; 4] {
    [
        &PULL_REQUEST_SNAPSHOT_COMMENTS,
        &PULL_REQUEST_SNAPSHOT_CHECKS,
        &PULL_REQUEST_SNAPSHOT_FILES,
        &PULL_REQUEST_SNAPSHOT_COMMITS,
    ]
}

fn delete_bodies(writes: &mut WriteSet, key: &RecordKey) -> Result<()> {
    for keyspace in body_keyspaces() {
        writes.delete_prefix(keyspace, key)?;
    }
    writes.delete(&PULL_REQUEST_SNAPSHOT_BODY_BYTES, key)
}

pub(crate) fn repository_prefix(provider_repository_id: &str) -> RecordKey {
    RecordKey::new().text(provider_repository_id)
}

pub(crate) fn pinned_manifest(
    snapshot: &Snapshot,
    key: &PullRequestSnapshotKey,
    expected_head: &str,
) -> Result<Record<PullRequestSnapshotManifest>> {
    let existing =
        snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &manifest_key(key))?.ok_or_else(|| {
            Error::RecordNotFound {
                table: PULL_REQUEST_SNAPSHOT_TABLE,
                detail: NOT_CACHED.to_owned(),
            }
        })?;
    if existing.value.head_oid != expected_head {
        return Err(Error::SnapshotHeadMismatch {
            expected: expected_head.to_owned(),
            found: existing.value.head_oid,
        });
    }
    Ok(existing)
}

pub(crate) fn manifest_key(key: &PullRequestSnapshotKey) -> RecordKey {
    repository_prefix(&key.provider_repository_id).u64(key.number)
}

pub(crate) fn require_repository(provider_repository_id: &str) -> Result<()> {
    if provider_repository_id.is_empty() {
        return Err(Error::Validation { reason: EMPTY_REPOSITORY.to_owned() });
    }
    Ok(())
}

impl SqlStore {
    pub async fn cache_pull_request_snapshot(
        &self,
        manifest: PullRequestSnapshotManifest,
    ) -> Result<PullRequestSnapshotManifest> {
        require_repository(&manifest.key.provider_repository_id)?;
        if manifest.pinned_at < 0 {
            return Err(Error::Validation {
                reason: format!("{NEGATIVE_PINNED_AT}: {}", manifest.pinned_at),
            });
        }
        self.durable().commit_optimistic(|snapshot| {
            let key = manifest_key(&manifest.key);
            let existing = snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &key)?;
            let version = existing.as_ref().map_or(RecordVersion::ABSENT, |record| record.version);
            let was_pinned = existing.as_ref().is_some_and(|record| record.value.pinned);
            let mut writes = WriteSet::new();
            let mut next = match &existing {
                Some(record)
                    if record.value.head_oid == manifest.head_oid
                        && record.value.base_oid == manifest.base_oid =>
                {
                    record.value.clone()
                }
                _ => {
                    invalidate_checks(snapshot, &mut writes, &key)?;
                    manifest.clone()
                }
            };
            next.pinned = was_pinned;
            if existing.as_ref().is_none_or(|record| record.value != next) {
                writes.put_if(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &key, version, &next)?;
            }
            Ok((writes, next))
        })
    }

    pub async fn evict_pull_request_snapshot(
        &self,
        key: PullRequestSnapshotKey,
        planned_opened_at: i64,
    ) -> Result<SnapshotEvictionOutcome> {
        require_repository(&key.provider_repository_id)?;
        self.durable().commit_optimistic(|snapshot| {
            let record_key = manifest_key(&key);
            let Some(existing) = snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &record_key)?
            else {
                return Ok((WriteSet::new(), SnapshotEvictionOutcome::AlreadyEvicted));
            };
            if existing.value.pinned || existing.value.opened_at != planned_opened_at {
                return Ok((WriteSet::new(), SnapshotEvictionOutcome::Protected));
            }
            let mut writes = WriteSet::new();
            delete_bodies(&mut writes, &record_key)?;
            writes.delete_if(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &record_key, existing.version)?;
            Ok((writes, SnapshotEvictionOutcome::Evicted))
        })
    }

    async fn update_manifest(
        &self,
        key: &PullRequestSnapshotKey,
        change: impl Fn(&mut PullRequestSnapshotManifest),
    ) -> Result<PullRequestSnapshotManifest> {
        require_repository(&key.provider_repository_id)?;
        self.durable().commit_optimistic(|snapshot| {
            let record_key = manifest_key(key);
            let existing = snapshot
                .get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &record_key)?
                .ok_or_else(|| Error::RecordNotFound {
                    table: PULL_REQUEST_SNAPSHOT_TABLE,
                    detail: NOT_CACHED.to_owned(),
                })?;
            let mut manifest = existing.value;
            change(&mut manifest);
            let mut writes = WriteSet::new();
            writes.put_if(
                &PULL_REQUEST_SNAPSHOT_MANIFESTS,
                &record_key,
                existing.version,
                &manifest,
            )?;
            Ok((writes, manifest))
        })
    }

    pub async fn clear_pull_request_snapshot_sweep(
        &self,
        key: PullRequestSnapshotKey,
        resource: SnapshotResource,
    ) -> Result<()> {
        let cleared = self
            .update_manifest(&key, |manifest| {
                for state in
                    manifest.resources.iter_mut().filter(|state| state.resource == resource)
                {
                    state.swept_at = None;
                }
            })
            .await;
        match cleared {
            Ok(_) | Err(Error::RecordNotFound { .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub async fn set_pull_request_snapshot_pinned(
        &self,
        key: PullRequestSnapshotKey,
        pinned: bool,
    ) -> Result<PullRequestSnapshotManifest> {
        self.update_manifest(&key, |manifest| manifest.pinned = pinned).await
    }

    pub async fn touch_pull_request_snapshot(
        &self,
        key: PullRequestSnapshotKey,
        opened_at: i64,
    ) -> Result<PullRequestSnapshotManifest> {
        self.update_manifest(&key, |manifest| manifest.opened_at = opened_at).await
    }

    pub async fn record_pull_request_snapshot_resource(
        &self,
        key: PullRequestSnapshotKey,
        state: SnapshotResourceState,
        expected_head: String,
    ) -> Result<PullRequestSnapshotManifest> {
        require_repository(&key.provider_repository_id)?;
        self.durable().commit_optimistic(|snapshot| {
            let record_key = manifest_key(&key);
            let existing = pinned_manifest(snapshot, &key, &expected_head)?;
            let mut manifest = existing.value;
            manifest.resources.retain(|current| current.resource != state.resource);
            manifest.resources.push(state.clone());
            let mut writes = WriteSet::new();
            writes.put_if(
                &PULL_REQUEST_SNAPSHOT_MANIFESTS,
                &record_key,
                existing.version,
                &manifest,
            )?;
            Ok((writes, manifest))
        })
    }

    pub async fn read_pull_request_snapshot(
        &self,
        key: PullRequestSnapshotKey,
    ) -> Result<Option<PullRequestSnapshotManifest>> {
        require_repository(&key.provider_repository_id)?;
        let durable = self.durable_handle();
        self.read(move || {
            Ok(durable
                .snapshot()?
                .get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &manifest_key(&key))?
                .map(|record| record.value))
        })
        .await
    }

    pub async fn list_all_pull_request_snapshots(
        &self,
    ) -> Result<Vec<PullRequestSnapshotManifest>> {
        let durable = self.durable_handle();
        self.read(move || {
            Ok(durable
                .snapshot()?
                .scan_prefix(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &RecordKey::new())?
                .into_iter()
                .map(|(_, record)| record.value)
                .collect())
        })
        .await
    }

    pub async fn list_pull_request_snapshots(
        &self,
        provider_repository_id: String,
    ) -> Result<Vec<PullRequestSnapshotManifest>> {
        require_repository(&provider_repository_id)?;
        let durable = self.durable_handle();
        self.read(move || {
            Ok(durable
                .snapshot()?
                .scan_prefix(
                    &PULL_REQUEST_SNAPSHOT_MANIFESTS,
                    &repository_prefix(&provider_repository_id),
                )?
                .into_iter()
                .map(|(_, record)| record.value)
                .collect())
        })
        .await
    }
}
