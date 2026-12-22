// see NGG-4162
use serde::{Deserialize, Serialize};
use shared_errors::Result;

use crate::SqlStore;
use crate::engine::{PULL_REQUEST_DEFER_LAST_MINUTES, PULL_REQUEST_DEFERRALS, RecordKey, WriteSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPullRequestDeferral {
    pub pull_request_key: String,
    pub deferred_at_ms: i64,
    pub until_ms: i64,
}

fn deferral_key(pull_request_key: &str) -> RecordKey {
    RecordKey::new().text(pull_request_key)
}

pub fn defer_pull_request(
    store: &SqlStore,
    deferral: &StoredPullRequestDeferral,
    minutes: u64,
) -> Result<()> {
    store.durable().commit_optimistic(|_| {
        let mut writes = WriteSet::new();
        writes.put(&PULL_REQUEST_DEFERRALS, &deferral_key(&deferral.pull_request_key), deferral)?;
        writes.put(&PULL_REQUEST_DEFER_LAST_MINUTES, &RecordKey::new(), &minutes)?;
        Ok((writes, ()))
    })
}

pub fn undefer_pull_request(store: &SqlStore, pull_request_key: &str) -> Result<()> {
    store
        .durable()
        .delete_if_present(&PULL_REQUEST_DEFERRALS, &deferral_key(pull_request_key))
        .map(drop)
}

pub fn list_pull_request_deferrals(store: &SqlStore) -> Result<Vec<StoredPullRequestDeferral>> {
    Ok(store
        .durable()
        .scan(&PULL_REQUEST_DEFERRALS)?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect())
}

pub fn last_pull_request_defer_minutes(store: &SqlStore) -> Result<Option<u64>> {
    Ok(store
        .durable()
        .get(&PULL_REQUEST_DEFER_LAST_MINUTES, &RecordKey::new())?
        .map(|record| record.value))
}
