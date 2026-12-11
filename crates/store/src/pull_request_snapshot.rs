use shared_errors::{Error, Result};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotResourceState,
};

use crate::SqlStore;
use crate::engine::{
    PULL_REQUEST_SNAPSHOT_MANIFESTS, Record, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::pull_request_snapshot_bodies::stage_snapshot_body_deletion;

pub const PULL_REQUEST_SNAPSHOT_TABLE: &str = "pull_request_snapshot_manifests";
const NEGATIVE_PINNED_AT: &str = "pinned_at must not be negative";
const NOT_PINNED: &str = "pull request snapshot is not pinned";
const EMPTY_REPOSITORY: &str = "provider repository id must not be empty";

fn repository_prefix(provider_repository_id: &str) -> RecordKey {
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
                detail: NOT_PINNED.to_owned(),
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
    pub async fn pin_pull_request_snapshot(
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
            let mut writes = WriteSet::new();
            let version = match snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &key)? {
                Some(existing)
                    if existing.value.head_oid == manifest.head_oid
                        && existing.value.base_oid == manifest.base_oid =>
                {
                    return Ok((writes, existing.value));
                }
                Some(existing) => existing.version,
                None => RecordVersion::ABSENT,
            };
            writes.put_if(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &key, version, &manifest)?;
            let pinned = manifest.clone();
            Ok((writes, pinned))
        })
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

    pub async fn unpin_pull_request_snapshot(&self, key: PullRequestSnapshotKey) -> Result<bool> {
        require_repository(&key.provider_repository_id)?;
        self.durable().commit_optimistic(|snapshot| {
            let record_key = manifest_key(&key);
            let mut writes = WriteSet::new();
            let present = snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &record_key)?.is_some();
            if present {
                writes.delete(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &record_key)?;
                stage_snapshot_body_deletion(&mut writes, &key)?;
            }
            Ok((writes, present))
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
