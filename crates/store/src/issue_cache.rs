use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderIssuePage, ProviderIssueState};
use shared_types::{TrackerConnection, TrackerIssueListOutcome};

use crate::durable_engine::DurableEngine;
use crate::engine::{ISSUE_MARKS, RecordKey, WriteSet};
use crate::error::{store_err, store_failure};
use crate::issue_cache_store::{self, Entry, cache_key};
use crate::{SqlStore, StoreHandle, TrackerPreviewVersion};

const OPERATION: &str = "issue_cache";
const SUBJECT: &str = "issue_cache_v1";
const SCOPE_SEPARATOR: u8 = 0;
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

pub trait IssuePage: Serialize + DeserializeOwned + Send + 'static {
    fn next(&self, key: &CacheKey) -> Result<Option<String>>;
}

fn invalid() -> Error {
    store_failure(OPERATION, SUBJECT, INVALID)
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
                let stale = || store_failure(OPERATION, SUBJECT, STALE);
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
                Err(store_failure(OPERATION, SUBJECT, STALE))
            }
        })
        .await
        .map_err(store_err(OPERATION, SUBJECT))?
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

    fn cache_scope(&self) -> Vec<u8> {
        let (kind, parts): (&str, [&str; 2]) = match self {
            Self::Tracker { connection, .. } => (TRACKER, [&connection.connection_id, ""]),
            Self::Forge { account, remote_id, .. } => (FORGE, [account, remote_id]),
        };
        let mut scope = kind.as_bytes().to_vec();
        for part in parts {
            scope.push(SCOPE_SEPARATOR);
            scope.extend_from_slice(part.as_bytes());
        }
        scope
    }

    async fn access<T: Send + 'static>(
        &self,
        store: &SqlStore,
        work: impl FnOnce(&StoreHandle, PageKeys, Option<String>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (version, version_bytes) = match self {
            Self::Tracker { version, .. } => (Some(*version), version.key_bytes().to_vec()),
            Self::Forge { .. } => (None, Vec::new()),
        };
        let cache = store.issue_cache()?;
        let scope = self.cache_scope();
        let key = self.clone();
        self.scope()
            .access(store, version, move |_, prefix| {
                let (query, cursor) = match key {
                    Self::Tracker { prefix: project, assigned, offset, .. } => (
                        prefix.text(&project).u32(u32::from(assigned)),
                        (offset != 0).then(|| offset.to_string()),
                    ),
                    Self::Forge { state, cursor, .. } => {
                        (prefix.u32(u32::from(state == ProviderIssueState::Closed)), cursor)
                    }
                };
                let keys = PageKeys { scope, query: query.as_bytes().to_vec(), version_bytes };
                work(&cache, keys, cursor)
            })
            .await
    }
}

struct PageKeys {
    scope: Vec<u8>,
    query: Vec<u8>,
    version_bytes: Vec<u8>,
}

impl PageKeys {
    fn key(&self, cursor: Option<&str>) -> Vec<u8> {
        let cursor_bytes = cursor.map_or(&[][..], str::as_bytes);
        cache_key(&[&self.query, &self.version_bytes, &[u8::from(cursor.is_some())], cursor_bytes])
    }

    fn chain(&self, cache: &StoreHandle, first: Option<&str>) -> Result<Vec<Vec<u8>>> {
        let mut keys = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cursor = first.map(str::to_owned);
        loop {
            let key = self.key(cursor.as_deref());
            if !seen.insert(key.clone()) {
                return Ok(keys);
            }
            let Some(bytes) = issue_cache_store::get(cache, &key)? else {
                return Ok(keys);
            };
            let (next, _): (Option<String>, IgnoredAny) = issue_cache_store::decode(&bytes)?;
            keys.push(key);
            match next {
                Some(token) => cursor = Some(token),
                None => return Ok(keys),
            }
        }
    }
}

pub async fn load<T: IssuePage>(store: &SqlStore, key: &CacheKey) -> Result<Option<T>> {
    let source = key.clone();
    key.access(store, move |cache, keys, cursor| {
        issue_cache_store::get(cache, &keys.key(cursor.as_deref()))?
            .map(|bytes| {
                let (next, page): (Option<String>, T) = issue_cache_store::decode(&bytes)?;
                if page.next(&source)? != next {
                    return Err(invalid());
                }
                Ok(page)
            })
            .transpose()
    })
    .await
}

pub async fn save<T: IssuePage>(store: &SqlStore, key: &CacheKey, page: &T) -> Result<()> {
    let next = page.next(key)?;
    let value = issue_cache_store::encode(&(&next, page))?;
    key.access(store, move |cache, keys, cursor| {
        if cursor.is_none() {
            let previous = issue_cache_store::get(cache, &keys.key(None))?
                .map(|bytes| issue_cache_store::decode::<(Option<String>, IgnoredAny)>(&bytes))
                .transpose()?;
            if let Some(previous_next) =
                previous.map(|(previous_next, _)| previous_next).filter(|current| *current != next)
            {
                let tail = keys.chain(cache, previous_next.as_deref())?;
                issue_cache_store::remove_all(cache, &keys.scope, &tail)?;
            }
        }
        let entry = Entry { key: keys.key(cursor.as_deref()), value };
        issue_cache_store::put_all(cache, &keys.scope, &[entry])
    })
    .await
}

pub async fn invalidate(store: &SqlStore, key: &CacheKey) -> Result<()> {
    key.access(store, |cache, keys, _| {
        let chain = keys.chain(cache, None)?;
        issue_cache_store::remove_all(cache, &keys.scope, &chain)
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
