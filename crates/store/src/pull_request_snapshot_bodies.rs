use std::collections::BTreeMap;

use serde::{Serialize, de::DeserializeOwned};
use shared_errors::{Error, Result};
use shared_types::{
    CommitNode,
    provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment},
    pull_request_snapshot::{
        PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotDelta, SnapshotResource,
        SnapshotResourceState,
    },
};

use crate::SqlStore;
use crate::engine::{
    Keyspace, PULL_REQUEST_SNAPSHOT_BODY_BYTES, PULL_REQUEST_SNAPSHOT_CHECKS,
    PULL_REQUEST_SNAPSHOT_COMMENTS, PULL_REQUEST_SNAPSHOT_COMMITS, PULL_REQUEST_SNAPSHOT_FILES,
    PULL_REQUEST_SNAPSHOT_MANIFESTS, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::error::store_err;
use crate::pull_request_snapshot::{
    manifest_key, pinned_manifest, put_manifest, require_repository,
};

const BODY_BYTES_OVERFLOW: &str = "snapshot body bytes overflow";
const BODY_BYTES_UNDERFLOW: &str = "snapshot body bytes underflow";
const DELTA_RESOURCE_MISMATCH: &str = "snapshot delta resource does not match its body type";
const DELTA_ID_MISMATCH: &str = "snapshot delta upsert id does not match its body stable id";

pub trait SnapshotBody: Serialize + DeserializeOwned {
    const KEYSPACE: Keyspace<String>;
    const RESOURCE: SnapshotResource;

    fn stable_id(&self) -> &str;

    fn provider_version(&self) -> Option<String> {
        None
    }
}

impl SnapshotBody for ProviderReviewComment {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_COMMENTS;
    const RESOURCE: SnapshotResource = SnapshotResource::Threads;

    fn stable_id(&self) -> &str {
        &self.id
    }
}

impl SnapshotBody for ProviderCheck {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_CHECKS;
    const RESOURCE: SnapshotResource = SnapshotResource::CiChecks;

    fn stable_id(&self) -> &str {
        &self.id
    }
}

impl SnapshotBody for ProviderChangedFile {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_FILES;
    const RESOURCE: SnapshotResource = SnapshotResource::FilesAndDiff;

    fn stable_id(&self) -> &str {
        &self.path
    }

    fn provider_version(&self) -> Option<String> {
        self.blob_oid.clone()
    }
}

impl SnapshotBody for CommitNode {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_COMMITS;
    const RESOURCE: SnapshotResource = SnapshotResource::Commits;

    fn stable_id(&self) -> &str {
        &self.sha
    }
}

fn body_key(key: &PullRequestSnapshotKey, stable_id: &str) -> RecordKey {
    manifest_key(key).text(stable_id)
}

fn encode_body<T: SnapshotBody>(body: &T) -> Result<String> {
    serde_json::to_string(body).map_err(store_err("encode", T::KEYSPACE.name()))
}

fn decode_body<T: SnapshotBody>(encoded: &str) -> Result<T> {
    serde_json::from_str(encoded).map_err(store_err("decode", T::KEYSPACE.name()))
}

fn body_size(key: &RecordKey, value_len: usize) -> u64 {
    (key.as_bytes().len() + value_len) as u64
}

fn grow(total: u64, bytes: u64) -> Result<u64> {
    total
        .checked_add(bytes)
        .ok_or_else(|| Error::Validation { reason: BODY_BYTES_OVERFLOW.to_owned() })
}

fn shrink(total: u64, bytes: u64) -> Result<u64> {
    total
        .checked_sub(bytes)
        .ok_or_else(|| Error::Validation { reason: BODY_BYTES_UNDERFLOW.to_owned() })
}

fn stored_body_size<T: SnapshotBody>(snapshot: &Snapshot, key: &RecordKey) -> Result<u64> {
    Ok(match snapshot.get(&T::KEYSPACE, key)? {
        Some(record) => body_size(key, record.value.len()),
        None => 0,
    })
}

fn replaced_bytes<T: SnapshotBody>(snapshot: &Snapshot, prefix: &RecordKey) -> Result<u64> {
    snapshot
        .scan_prefix(&T::KEYSPACE, prefix)?
        .iter()
        .try_fold(0u64, |sum, (key, record)| grow(sum, body_size(key, record.value.len())))
}

struct BodyTotal {
    version: RecordVersion,
    bytes: u64,
}

fn stored_total(snapshot: &Snapshot, key: &RecordKey) -> Result<BodyTotal> {
    Ok(snapshot.get(&PULL_REQUEST_SNAPSHOT_BODY_BYTES, key)?.map_or(
        BodyTotal { version: RecordVersion::ABSENT, bytes: 0 },
        |record| BodyTotal { version: record.version, bytes: record.value },
    ))
}

pub(crate) fn invalidate_checks(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    key: &RecordKey,
) -> Result<()> {
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_CHECKS, key)?;
    let total = stored_total(snapshot, key)?;
    let retained = shrink(total.bytes, replaced_bytes::<ProviderCheck>(snapshot, key)?)?;
    writes.put_if(&PULL_REQUEST_SNAPSHOT_BODY_BYTES, key, total.version, &retained)
}

impl SqlStore {
    pub async fn commit_snapshot_delta<T: SnapshotBody>(
        &self,
        key: PullRequestSnapshotKey,
        delta: SnapshotDelta<T>,
        swept_at: Option<i64>,
    ) -> Result<PullRequestSnapshotManifest> {
        require_repository(&key.provider_repository_id)?;
        if delta.resource != T::RESOURCE {
            return Err(Error::Validation { reason: DELTA_RESOURCE_MISMATCH.to_owned() });
        }
        let upserted = delta
            .upserts
            .iter()
            .map(|upsert| {
                if upsert.id != upsert.body.stable_id() {
                    return Err(Error::Validation { reason: DELTA_ID_MISMATCH.to_owned() });
                }
                Ok((body_key(&key, upsert.body.stable_id()), encode_body(&upsert.body)?))
            })
            .collect::<Result<Vec<_>>>()?;
        self.durable().commit_optimistic(|snapshot| {
            let record_key = manifest_key(&key);
            let existing = pinned_manifest(snapshot, &key, &delta.synced_head)?;
            let mut writes = WriteSet::new();
            let stored = stored_total(snapshot, &record_key)?;
            let mut total = stored.bytes;
            let mut current: BTreeMap<RecordKey, u64> = BTreeMap::new();
            if delta.replace {
                total = shrink(total, replaced_bytes::<T>(snapshot, &record_key)?)?;
                writes.delete_prefix(&T::KEYSPACE, &record_key)?;
            }
            for id in &delta.deletes {
                let body_record_key = body_key(&key, id);
                let before = match current.get(&body_record_key) {
                    Some(size) => *size,
                    None if delta.replace => 0,
                    None => stored_body_size::<T>(snapshot, &body_record_key)?,
                };
                total = shrink(total, before)?;
                writes.delete(&T::KEYSPACE, &body_record_key)?;
                current.insert(body_record_key, 0);
            }
            for (body_record_key, value) in &upserted {
                let before = match current.get(body_record_key) {
                    Some(size) => *size,
                    None if delta.replace => 0,
                    None => stored_body_size::<T>(snapshot, body_record_key)?,
                };
                let after = body_size(body_record_key, value.len());
                total = grow(shrink(total, before)?, after)?;
                current.insert(body_record_key.clone(), after);
                writes.put(&T::KEYSPACE, body_record_key, value)?;
            }
            writes.put_if(
                &PULL_REQUEST_SNAPSHOT_BODY_BYTES,
                &record_key,
                stored.version,
                &total,
            )?;
            let mut manifest = existing.value;
            let kept_sweep = manifest
                .resources
                .iter()
                .find(|state| state.resource == delta.resource)
                .and_then(|state| state.swept_at);
            manifest.resources.retain(|state| state.resource != delta.resource);
            manifest.resources.push(SnapshotResourceState {
                resource: delta.resource,
                complete: delta.mark.cursor.is_none(),
                cursor: delta.mark.cursor.clone(),
                validator: delta.mark.validator.clone(),
                fetched_at: Some(delta.mark.server_at),
                synced_head: Some(delta.synced_head.clone()),
                server_cursor_at: Some(delta.mark.server_at),
                swept_at: swept_at.or(kept_sweep),
            });
            put_manifest(&mut writes, &record_key, existing.version, &manifest)?;
            Ok((writes, manifest))
        })
    }

    pub async fn pull_request_snapshot_body_bytes(
        &self,
        key: PullRequestSnapshotKey,
    ) -> Result<u64> {
        require_repository(&key.provider_repository_id)?;
        let durable = self.durable_handle();
        self.read(move || {
            let snapshot = durable.snapshot()?;
            let prefix = manifest_key(&key);
            let manifest_bytes = match snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &prefix)? {
                Some(record) => {
                    let encoded = serde_json::to_vec(&record.value)
                        .map_err(store_err("encode", PULL_REQUEST_SNAPSHOT_MANIFESTS.name()))?;
                    body_size(&prefix, encoded.len())
                }
                None => 0,
            };
            let bodies = stored_total(&snapshot, &prefix)?.bytes;
            grow(manifest_bytes, bodies)
        })
        .await
    }

    pub async fn read_pull_request_snapshot_bodies<T: SnapshotBody + Send + 'static>(
        &self,
        key: PullRequestSnapshotKey,
    ) -> Result<Vec<T>> {
        self.read_pull_request_snapshot_bodies_when(key, |_| true).await
    }

    pub async fn read_pull_request_snapshot_bodies_when<T: SnapshotBody + Send + 'static>(
        &self,
        key: PullRequestSnapshotKey,
        admits: impl Fn(Option<&PullRequestSnapshotManifest>) -> bool + Send + 'static,
    ) -> Result<Vec<T>> {
        let admitted = self.read_admitted_pull_request_snapshot_bodies(key, admits).await?;
        Ok(admitted.into_iter().flatten().collect())
    }

    pub async fn read_admitted_pull_request_snapshot_bodies<T: SnapshotBody + Send + 'static>(
        &self,
        key: PullRequestSnapshotKey,
        admits: impl Fn(Option<&PullRequestSnapshotManifest>) -> bool + Send + 'static,
    ) -> Result<Option<Vec<T>>> {
        require_repository(&key.provider_repository_id)?;
        let durable = self.durable_handle();
        self.read(move || {
            let snapshot = durable.snapshot()?;
            let prefix = manifest_key(&key);
            let manifest = snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &prefix)?;
            if !admits(manifest.as_ref().map(|record| &record.value)) {
                return Ok(None);
            }
            snapshot
                .scan_prefix(&T::KEYSPACE, &prefix)?
                .into_iter()
                .map(|(_, record)| decode_body(&record.value))
                .collect::<Result<Vec<_>>>()
                .map(Some)
        })
        .await
    }

    pub async fn read_admitted_pull_request_snapshot_body<T: SnapshotBody + Send + 'static>(
        &self,
        key: PullRequestSnapshotKey,
        stable_id: String,
        admits: impl Fn(Option<&PullRequestSnapshotManifest>) -> bool + Send + 'static,
    ) -> Result<Option<Option<T>>> {
        require_repository(&key.provider_repository_id)?;
        let durable = self.durable_handle();
        self.read(move || {
            let snapshot = durable.snapshot()?;
            let manifest = snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &manifest_key(&key))?;
            if !admits(manifest.as_ref().map(|record| &record.value)) {
                return Ok(None);
            }
            snapshot
                .get(&T::KEYSPACE, &body_key(&key, &stable_id))?
                .map(|record| decode_body(&record.value))
                .transpose()
                .map(Some)
        })
        .await
    }
}
