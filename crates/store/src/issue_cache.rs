use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderIssuePage, ProviderIssueState};
use shared_types::{TrackerConnection, TrackerIssueListOutcome};

use crate::durable_engine::DurableEngine;
use crate::engine::{ISSUE_MARKS, ISSUE_PAGES, RecordKey, WriteSet};
use crate::error::{store_err, store_failure};
use crate::{SqlStore, TrackerPreviewVersion};

const OPERATION: &str = "issue_cache";
const INVALID: &str = "issue page does not match cache scope";
const STALE: &str = "issue tracker connection changed";
const TRACKER: &str = "tracker";
const FORGE: &str = "forge";

#[derive(Debug, Clone)]
pub enum MarkScope {
    Tracker { connection: TrackerConnection, repository: String },
    Forge { account: String, remote_id: String },
}

#[derive(Debug, Clone)]
pub enum CacheKey {
    Tracker {
        connection: TrackerConnection,
        repository: String,
        prefix: String,
        assigned: bool,
        offset: u32,
        version: TrackerPreviewVersion,
    },
    Forge {
        account: String,
        remote_id: String,
        state: ProviderIssueState,
        cursor: Option<String>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct StoredPage {
    next: Option<String>,
    json: String,
}

pub trait IssuePage: Serialize + DeserializeOwned + Send + 'static {
    fn next(&self, key: &CacheKey) -> Result<Option<String>>;
}

fn invalid() -> Error {
    store_failure(OPERATION, ISSUE_PAGES.name(), INVALID)
}

impl IssuePage for TrackerIssueListOutcome {
    fn next(&self, key: &CacheKey) -> Result<Option<String>> {
        match (self, key) {
            (Self::Fresh { issues, next_offset, .. }, CacheKey::Tracker { connection, .. })
                if issues.iter().all(|row| row.connection_id == connection.connection_id) =>
            {
                Ok(next_offset.map(|offset| offset.to_string()))
            }
            _ => Err(invalid()),
        }
    }
}

impl IssuePage for ProviderIssuePage {
    fn next(&self, key: &CacheKey) -> Result<Option<String>> {
        match key {
            CacheKey::Forge { .. } => Ok(self.next_cursor.clone()),
            CacheKey::Tracker { .. } => Err(invalid()),
        }
    }
}

fn tracker_prefix(id: &str) -> RecordKey {
    RecordKey::new().text(TRACKER).text(id)
}

pub(crate) fn clear_pages(writes: &mut WriteSet, id: &str) -> Result<()> {
    writes.delete_prefix(&ISSUE_PAGES, &tracker_prefix(id))
}

pub(crate) fn clear_marks(writes: &mut WriteSet, id: &str) -> Result<()> {
    writes.delete_prefix(&ISSUE_MARKS, &tracker_prefix(id))
}

impl MarkScope {
    async fn access<T: Send + 'static>(
        &self,
        store: &SqlStore,
        expected: Option<TrackerPreviewVersion>,
        work: impl FnOnce(&DurableEngine, RecordKey) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let durable = store.durable_handle();
        let scope = self.clone();
        #[cfg(unix)]
        let path = store.database_path().to_owned();
        tokio::task::spawn_blocking(move || match scope {
            MarkScope::Forge { account, remote_id } => {
                if account.is_empty() || remote_id.is_empty() {
                    return Err(invalid());
                }
                work(&durable, RecordKey::new().text(FORGE).text(&account).text(&remote_id))
            }
            #[cfg(unix)]
            MarkScope::Tracker { connection, repository } => {
                let id = &connection.connection_id;
                let stale = || store_failure(OPERATION, ISSUE_PAGES.name(), STALE);
                let (version, _credentials, _data) =
                    crate::tracker_preview_version::lock_version(&path, id)?.ok_or_else(stale)?;
                if expected.is_some_and(|prior| prior != version)
                    || crate::issue_tracker::stored_connection(&durable.snapshot()?, id)?.as_ref()
                        != Some(&connection)
                {
                    return Err(stale());
                }
                crate::issue_tracker::with_repository_key(
                    std::path::Path::new(&repository),
                    |identity| {
                        work(&durable, tracker_prefix(id).text(&connection.base_url).text(identity))
                    },
                )
            }
            #[cfg(not(unix))]
            MarkScope::Tracker { .. } => {
                let _ = expected;
                Err(store_failure(OPERATION, ISSUE_PAGES.name(), STALE))
            }
        })
        .await
        .map_err(store_err(OPERATION, ISSUE_PAGES.name()))?
    }
}

impl CacheKey {
    pub fn scope(&self) -> MarkScope {
        match self {
            Self::Tracker { connection, repository, .. } => MarkScope::Tracker {
                connection: connection.clone(),
                repository: repository.clone(),
            },
            Self::Forge { account, remote_id, .. } => {
                MarkScope::Forge { account: account.clone(), remote_id: remote_id.clone() }
            }
        }
    }

    async fn access<T: Send + 'static>(
        &self,
        store: &SqlStore,
        work: impl FnOnce(&DurableEngine, RecordKey, Option<String>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let version = match self {
            Self::Tracker { version, .. } => Some(*version),
            Self::Forge { .. } => None,
        };
        let key = self.clone();
        self.scope()
            .access(store, version, move |durable, prefix| {
                let (query, cursor) = match key {
                    Self::Tracker { prefix: project, assigned, offset, .. } => (
                        prefix.text(&project).u32(u32::from(assigned)),
                        (offset != 0).then(|| offset.to_string()),
                    ),
                    Self::Forge { state, cursor, .. } => {
                        (prefix.u32(u32::from(state == ProviderIssueState::Closed)), cursor)
                    }
                };
                work(durable, query, cursor)
            })
            .await
    }
}

fn page_key(query: RecordKey, cursor: Option<&str>) -> RecordKey {
    match cursor {
        Some(token) => query.text(token),
        None => query,
    }
}

pub async fn load<T: IssuePage>(store: &SqlStore, key: &CacheKey) -> Result<Option<T>> {
    let source = key.clone();
    key.access(store, move |durable, query, cursor| {
        let key = page_key(query, cursor.as_deref());
        durable
            .get(&ISSUE_PAGES, &key)?
            .map(|record| {
                let page: T = serde_json::from_str(&record.value.json)
                    .map_err(store_err(OPERATION, ISSUE_PAGES.name()))?;
                if page.next(&source)? != record.value.next {
                    return Err(invalid());
                }
                Ok(page)
            })
            .transpose()
    })
    .await
}

pub async fn save<T: IssuePage>(store: &SqlStore, key: &CacheKey, page: &T) -> Result<()> {
    let value = StoredPage {
        next: page.next(key)?,
        json: serde_json::to_string(page).map_err(store_err(OPERATION, ISSUE_PAGES.name()))?,
    };
    key.access(store, move |durable, query, cursor| {
        let key = page_key(query, cursor.as_deref());
        durable.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            if cursor.is_none()
                && snapshot
                    .get(&ISSUE_PAGES, &key)?
                    .is_some_and(|previous| previous.value.next != value.next)
            {
                writes.delete_prefix(&ISSUE_PAGES, &key)?;
            }
            let revision = snapshot.version(&ISSUE_PAGES, &key)?;
            writes.put_if(&ISSUE_PAGES, &key, revision, &value)?;
            Ok((writes, ()))
        })
    })
    .await
}

pub async fn invalidate(store: &SqlStore, key: &CacheKey) -> Result<()> {
    key.access(store, |durable, query, _| {
        let mut writes = WriteSet::new();
        writes.delete_prefix(&ISSUE_PAGES, &query)?;
        durable.commit(writes)
    })
    .await
}

pub async fn marks(store: &SqlStore, scope: &MarkScope) -> Result<BTreeMap<String, i64>> {
    scope
        .access(store, None, |durable, prefix| {
            Ok(durable
                .snapshot()?
                .scan_prefix(&ISSUE_MARKS, &prefix)?
                .into_iter()
                .map(|(_, record)| record.value)
                .collect())
        })
        .await
}

pub async fn mark(
    store: &SqlStore,
    scope: &MarkScope,
    key: String,
    observed_update: Option<i64>,
) -> Result<()> {
    scope
        .access(store, None, move |durable, prefix| {
            let id = prefix.text(&key);
            match observed_update {
                Some(updated) => durable.put(&ISSUE_MARKS, &id, &(key, updated)),
                None => durable.delete_if_present(&ISSUE_MARKS, &id).map(drop),
            }
        })
        .await
}
