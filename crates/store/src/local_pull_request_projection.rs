use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::{
    LocalCommitOid, LocalPullRequestId, LocalPullRequestRecord, LocalPullRequestRevisionOid,
    LocalPullRequestState, LocalRepositoryIdentity,
};

use crate::SqlStore;
use crate::engine::{
    LOCAL_PULL_REQUEST_PROJECTION_GENERATION, LOCAL_PULL_REQUEST_PROJECTIONS, RecordKey,
    RecordVersion, Snapshot, WriteSet,
};
use crate::sql::{LOCAL_PULL_REQUEST_PROJECTION_LIST_LIMIT, LocalPullRequestProjectionRecord};

const FIRST_GENERATION: i64 = 1;
const MISSING_GENERATION: &str = "local pull request projection snapshot has no generation";
const LIST_LIMIT_UNREPRESENTABLE: &str =
    "local pull request projection page bound is unrepresentable";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredLocalPullRequestState {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredLocalPullRequestProjection {
    pub generation: i64,
    pub repository_identity: String,
    pub local_pull_request_id: String,
    pub title: String,
    pub state: StoredLocalPullRequestState,
    pub base_oid: String,
    pub head_oid: String,
    pub revision: u64,
    pub revision_oid: String,
    pub projected_at: i64,
}

fn projection_key(repository_identity: &str, id: &str) -> RecordKey {
    RecordKey::new().text(repository_identity).text(id)
}

fn repository_key(repository_identity: &str) -> RecordKey {
    RecordKey::new().text(repository_identity)
}

impl StoredLocalPullRequestProjection {
    fn from_projection(projection: &LocalPullRequestProjectionRecord, generation: i64) -> Self {
        let record = &projection.record;
        Self {
            generation,
            repository_identity: record.repository_identity.as_str().to_owned(),
            local_pull_request_id: record.id.as_str().to_owned(),
            title: record.title.clone(),
            state: match record.state {
                LocalPullRequestState::Open => StoredLocalPullRequestState::Open,
                LocalPullRequestState::Closed => StoredLocalPullRequestState::Closed,
            },
            base_oid: record.base_oid.as_str().to_owned(),
            head_oid: record.head_oid.as_str().to_owned(),
            revision: record.revision,
            revision_oid: record.revision_oid.as_str().to_owned(),
            projected_at: projection.projected_at,
        }
    }

    fn into_projection(self) -> LocalPullRequestProjectionRecord {
        LocalPullRequestProjectionRecord {
            record: LocalPullRequestRecord {
                repository_identity: LocalRepositoryIdentity::new(self.repository_identity),
                id: LocalPullRequestId::new(self.local_pull_request_id),
                title: self.title,
                state: match self.state {
                    StoredLocalPullRequestState::Open => LocalPullRequestState::Open,
                    StoredLocalPullRequestState::Closed => LocalPullRequestState::Closed,
                },
                base_oid: LocalCommitOid::new(self.base_oid),
                head_oid: LocalCommitOid::new(self.head_oid),
                revision: self.revision,
                revision_oid: LocalPullRequestRevisionOid::new(self.revision_oid),
            },
            projected_at: self.projected_at,
            generation: Some(self.generation),
        }
    }
}

fn load(
    snapshot: &Snapshot,
    repository_identity: &LocalRepositoryIdentity,
    id: &LocalPullRequestId,
) -> Result<Option<(RecordVersion, LocalPullRequestProjectionRecord)>> {
    Ok(snapshot
        .get(
            &LOCAL_PULL_REQUEST_PROJECTIONS,
            &projection_key(repository_identity.as_str(), id.as_str()),
        )?
        .map(|record| (record.version, record.value.into_projection())))
}

fn next_generation(snapshot: &Snapshot, writes: &mut WriteSet) -> Result<i64> {
    let key = RecordKey::new();
    match snapshot.get(&LOCAL_PULL_REQUEST_PROJECTION_GENERATION, &key)? {
        Some(record) => {
            let next = record.value.saturating_add(1);
            writes.put_if(
                &LOCAL_PULL_REQUEST_PROJECTION_GENERATION,
                &key,
                record.version,
                &next,
            )?;
            Ok(next)
        }
        None => {
            writes.put_if(
                &LOCAL_PULL_REQUEST_PROJECTION_GENERATION,
                &key,
                RecordVersion::ABSENT,
                &FIRST_GENERATION,
            )?;
            Ok(FIRST_GENERATION)
        }
    }
}

fn stage_upsert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    projection: &LocalPullRequestProjectionRecord,
) -> Result<()> {
    let generation = next_generation(snapshot, writes)?;
    let stored = StoredLocalPullRequestProjection::from_projection(projection, generation);
    writes.put(
        &LOCAL_PULL_REQUEST_PROJECTIONS,
        &projection_key(&stored.repository_identity, &stored.local_pull_request_id),
        &stored,
    )
}

pub fn upsert_local_pull_request_projection(
    store: &SqlStore,
    projection: &LocalPullRequestProjectionRecord,
) -> Result<()> {
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_upsert(snapshot, &mut writes, projection)?;
        Ok((writes, ()))
    })
}

pub fn upsert_local_pull_request_projection_if_unchanged(
    store: &SqlStore,
    projection: &LocalPullRequestProjectionRecord,
    expected: Option<&LocalPullRequestProjectionRecord>,
) -> Result<bool> {
    store.durable().commit_optimistic(|snapshot| {
        let current =
            load(snapshot, &projection.record.repository_identity, &projection.record.id)?
                .map(|(_, current)| current);
        let mut writes = WriteSet::new();
        if current.as_ref() != expected {
            return Ok((writes, false));
        }
        stage_upsert(snapshot, &mut writes, projection)?;
        Ok((writes, true))
    })
}

pub fn get_local_pull_request_projection(
    store: &SqlStore,
    repository_identity: &LocalRepositoryIdentity,
    id: &LocalPullRequestId,
) -> Result<Option<LocalPullRequestProjectionRecord>> {
    Ok(load(&store.durable().snapshot()?, repository_identity, id)?.map(|(_, current)| current))
}

pub fn list_local_pull_request_projections(
    store: &SqlStore,
    repository_identity: &LocalRepositoryIdentity,
) -> Result<Vec<LocalPullRequestProjectionRecord>> {
    let page = usize::try_from(LOCAL_PULL_REQUEST_PROJECTION_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: LIST_LIMIT_UNREPRESENTABLE.to_owned() })?;
    Ok(store
        .durable()
        .snapshot()?
        .scan_prefix(
            &LOCAL_PULL_REQUEST_PROJECTIONS,
            &repository_key(repository_identity.as_str()),
        )?
        .into_iter()
        .take(page)
        .map(|(_, record)| record.value.into_projection())
        .collect())
}

pub fn delete_local_pull_request_projection(
    store: &SqlStore,
    repository_identity: &LocalRepositoryIdentity,
    id: &LocalPullRequestId,
) -> Result<bool> {
    store.durable().delete_if_present(
        &LOCAL_PULL_REQUEST_PROJECTIONS,
        &projection_key(repository_identity.as_str(), id.as_str()),
    )
}

pub fn delete_local_pull_request_projection_if_unchanged(
    store: &SqlStore,
    projection: &LocalPullRequestProjectionRecord,
) -> Result<bool> {
    projection
        .generation
        .ok_or_else(|| Error::Validation { reason: MISSING_GENERATION.to_owned() })?;
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let Some((version, current)) =
            load(snapshot, &projection.record.repository_identity, &projection.record.id)?
        else {
            return Ok((writes, false));
        };
        if &current != projection {
            return Ok((writes, false));
        }
        writes.delete_if(
            &LOCAL_PULL_REQUEST_PROJECTIONS,
            &projection_key(
                projection.record.repository_identity.as_str(),
                projection.record.id.as_str(),
            ),
            version,
        )?;
        Ok((writes, true))
    })
}
