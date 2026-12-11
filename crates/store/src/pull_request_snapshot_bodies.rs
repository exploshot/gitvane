use std::collections::HashSet;

use serde::{Serialize, de::DeserializeOwned};
use shared_errors::{Error, Result};
use shared_types::{
    CommitNode,
    provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment},
    pull_request_snapshot::PullRequestSnapshotKey,
};

use crate::SqlStore;
use crate::engine::{
    Keyspace, PULL_REQUEST_SNAPSHOT_CHECKS, PULL_REQUEST_SNAPSHOT_COMMENTS,
    PULL_REQUEST_SNAPSHOT_COMMITS, PULL_REQUEST_SNAPSHOT_FILES, PULL_REQUEST_SNAPSHOT_MANIFESTS,
    RecordKey, Snapshot, WriteSet,
};
use crate::error::store_err;
use crate::pull_request_snapshot::{manifest_key, pinned_manifest, require_repository};

const BODY_BYTES_OVERFLOW: &str = "snapshot body bytes overflow";
const INVALID_BODY_KEY: &str = "snapshot body key is shorter than its manifest prefix";

pub trait SnapshotBody: Serialize + DeserializeOwned {
    const KEYSPACE: Keyspace<String>;

    fn stable_id(&self) -> &str;
}

impl SnapshotBody for ProviderReviewComment {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_COMMENTS;

    fn stable_id(&self) -> &str {
        &self.id
    }
}

impl SnapshotBody for ProviderCheck {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_CHECKS;

    fn stable_id(&self) -> &str {
        &self.id
    }
}

impl SnapshotBody for ProviderChangedFile {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_FILES;

    fn stable_id(&self) -> &str {
        &self.path
    }
}

impl SnapshotBody for CommitNode {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_COMMITS;

    fn stable_id(&self) -> &str {
        &self.sha
    }
}

fn body_key(key: &PullRequestSnapshotKey, stable_id: &str) -> RecordKey {
    manifest_key(key).text(stable_id)
}

fn stable_id_of(record_key: &RecordKey, prefix: &RecordKey) -> Result<String> {
    let suffix = record_key
        .as_bytes()
        .get(prefix.as_bytes().len()..)
        .ok_or_else(|| Error::Validation { reason: INVALID_BODY_KEY.to_owned() })?;
    RecordKey::from_encoded(suffix).single_text()
}

fn fence(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    key: &PullRequestSnapshotKey,
    expected_head: &str,
) -> Result<()> {
    let manifest = pinned_manifest(snapshot, key, expected_head)?;
    writes.put_if(
        &PULL_REQUEST_SNAPSHOT_MANIFESTS,
        &manifest_key(key),
        manifest.version,
        &manifest.value,
    )
}

fn encode_body<T: SnapshotBody>(body: &T) -> Result<String> {
    serde_json::to_string(body).map_err(store_err("encode", T::KEYSPACE.name()))
}

fn decode_body<T: SnapshotBody>(encoded: &str) -> Result<T> {
    serde_json::from_str(encoded).map_err(store_err("decode", T::KEYSPACE.name()))
}

pub(crate) fn stage_snapshot_body_deletion(
    writes: &mut WriteSet,
    key: &PullRequestSnapshotKey,
) -> Result<()> {
    let prefix = manifest_key(key);
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_COMMENTS, &prefix)?;
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_CHECKS, &prefix)?;
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_FILES, &prefix)?;
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_COMMITS, &prefix)
}

impl SqlStore {
    pub async fn upsert_pull_request_snapshot_bodies<T: SnapshotBody>(
        &self,
        key: PullRequestSnapshotKey,
        expected_head: String,
        bodies: Vec<T>,
    ) -> Result<()> {
        require_repository(&key.provider_repository_id)?;
        let encoded = bodies
            .iter()
            .map(|body| Ok((body_key(&key, body.stable_id()), encode_body(body)?)))
            .collect::<Result<Vec<_>>>()?;
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            fence(snapshot, &mut writes, &key, &expected_head)?;
            for (record_key, value) in &encoded {
                writes.put(&T::KEYSPACE, record_key, value)?;
            }
            Ok((writes, ()))
        })
    }

    pub async fn prune_pull_request_snapshot_bodies<T: SnapshotBody>(
        &self,
        key: PullRequestSnapshotKey,
        expected_head: String,
        listed_ids: HashSet<String>,
    ) -> Result<usize> {
        require_repository(&key.provider_repository_id)?;
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            fence(snapshot, &mut writes, &key, &expected_head)?;
            let prefix = manifest_key(&key);
            let mut pruned = 0;
            for (record_key, _) in snapshot.scan_prefix(&T::KEYSPACE, &prefix)? {
                if !listed_ids.contains(&stable_id_of(&record_key, &prefix)?) {
                    writes.delete(&T::KEYSPACE, &record_key)?;
                    pruned += 1;
                }
            }
            Ok((writes, pruned))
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
            let mut bytes = 0u64;
            let mut add = |key: &RecordKey, value_len: usize| {
                bytes = bytes
                    .checked_add((key.as_bytes().len() + value_len) as u64)
                    .ok_or_else(|| Error::Validation { reason: BODY_BYTES_OVERFLOW.to_owned() })?;
                Ok::<(), Error>(())
            };
            if let Some(record) = snapshot.get(&PULL_REQUEST_SNAPSHOT_MANIFESTS, &prefix)? {
                let encoded = serde_json::to_vec(&record.value)
                    .map_err(store_err("encode", PULL_REQUEST_SNAPSHOT_MANIFESTS.name()))?;
                add(&prefix, encoded.len())?;
            }
            for keyspace in [
                &PULL_REQUEST_SNAPSHOT_COMMENTS,
                &PULL_REQUEST_SNAPSHOT_CHECKS,
                &PULL_REQUEST_SNAPSHOT_FILES,
                &PULL_REQUEST_SNAPSHOT_COMMITS,
            ] {
                for (record_key, record) in snapshot.scan_prefix(keyspace, &prefix)? {
                    add(&record_key, record.value.len())?;
                }
            }
            Ok(bytes)
        })
        .await
    }

    pub async fn read_pull_request_snapshot_bodies<T: SnapshotBody + Send + 'static>(
        &self,
        key: PullRequestSnapshotKey,
    ) -> Result<Vec<T>> {
        require_repository(&key.provider_repository_id)?;
        let durable = self.durable_handle();
        self.read(move || {
            durable
                .snapshot()?
                .scan_prefix(&T::KEYSPACE, &manifest_key(&key))?
                .into_iter()
                .map(|(_, record)| decode_body(&record.value))
                .collect()
        })
        .await
    }
}
