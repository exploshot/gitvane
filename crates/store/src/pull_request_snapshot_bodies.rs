use std::collections::HashSet;

use serde::{Serialize, de::DeserializeOwned};
use shared_errors::Result;
use shared_types::{
    CommitNode,
    provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment},
    pull_request_snapshot::PullRequestSnapshotKey,
};

use crate::SqlStore;
use crate::engine::{
    Keyspace, PULL_REQUEST_SNAPSHOT_CHECKS, PULL_REQUEST_SNAPSHOT_COMMITS,
    PULL_REQUEST_SNAPSHOT_FILES, PULL_REQUEST_SNAPSHOT_THREADS, RecordKey, WriteSet,
};
use crate::error::store_err;
use crate::pull_request_snapshot::{manifest_key, require_repository};

pub trait SnapshotBody: Serialize + DeserializeOwned {
    const KEYSPACE: Keyspace<String>;

    fn stable_id(&self) -> &str;
}

impl SnapshotBody for ProviderReviewComment {
    const KEYSPACE: Keyspace<String> = PULL_REQUEST_SNAPSHOT_THREADS;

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
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_THREADS, &prefix)?;
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_CHECKS, &prefix)?;
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_FILES, &prefix)?;
    writes.delete_prefix(&PULL_REQUEST_SNAPSHOT_COMMITS, &prefix)
}

impl SqlStore {
    pub async fn upsert_pull_request_snapshot_bodies<T: SnapshotBody>(
        &self,
        key: PullRequestSnapshotKey,
        bodies: Vec<T>,
    ) -> Result<()> {
        require_repository(&key.provider_repository_id)?;
        let encoded = bodies
            .iter()
            .map(|body| Ok((body_key(&key, body.stable_id()), encode_body(body)?)))
            .collect::<Result<Vec<_>>>()?;
        self.durable().commit_optimistic(|_| {
            let mut writes = WriteSet::new();
            for (record_key, value) in &encoded {
                writes.put(&T::KEYSPACE, record_key, value)?;
            }
            Ok((writes, ()))
        })
    }

    pub async fn prune_pull_request_snapshot_bodies<T: SnapshotBody>(
        &self,
        key: PullRequestSnapshotKey,
        listed_ids: HashSet<String>,
    ) -> Result<usize> {
        require_repository(&key.provider_repository_id)?;
        self.durable().commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let mut pruned = 0;
            for (record_key, record) in snapshot.scan_prefix(&T::KEYSPACE, &manifest_key(&key))? {
                let body: T = decode_body(&record.value)?;
                if !listed_ids.contains(body.stable_id()) {
                    writes.delete(&T::KEYSPACE, &record_key)?;
                    pruned += 1;
                }
            }
            Ok((writes, pruned))
        })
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

    pub async fn delete_pull_request_snapshot_bodies(
        &self,
        key: PullRequestSnapshotKey,
    ) -> Result<()> {
        require_repository(&key.provider_repository_id)?;
        self.durable().commit_optimistic(|_| {
            let mut writes = WriteSet::new();
            stage_snapshot_body_deletion(&mut writes, &key)?;
            Ok((writes, ()))
        })
    }
}
