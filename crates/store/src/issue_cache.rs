use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderIssuePage, ProviderIssueState};
use shared_types::{TrackerConnection, TrackerIssueListOutcome};

use crate::durable_engine::DurableEngine;
use crate::engine::{ISSUE_MARKS, RecordKey, WriteSet};
use crate::error::{store_err, store_failure};
use crate::issue_cache_store::{self, Fence, cache_key, scope};
use crate::issue_tracker::list_tracker_connections;
use crate::{SqlStore, StoreHandle, TrackerPreviewVersion};

const OPERATION: &str = "issue_cache";
const SUBJECT: &str = "issue_cache_v1";
const OVERSIZED: &str = "issue page exceeds the cache budget";
const INVALID: &str = "issue page does not match cache scope";
const STALE: &str = "issue tracker connection changed";
const TRACKER: &str = issue_cache_store::TRACKER_SCOPE;
const FORGE: &str = "forge";
const FORGE_PAGE_FORMAT: u8 = 2;
const READ: &str = "read";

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

fn account_scope(account: &str) -> Vec<u8> {
    scope(&[FORGE, account])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stored<T> {
    pub fetched_at_millis: i64,
    pub value: T,
}

fn read_key(account: &str, remote_id: &str, item: &str) -> Vec<u8> {
    cache_key(&[READ, account, remote_id, item].map(str::as_bytes))
}

async fn blocking<T: Send + 'static>(
    store: &SqlStore,
    work: impl FnOnce(&StoreHandle) -> Result<T> + Send + 'static,
) -> Result<T> {
    let cache = store.issue_cache()?;
    tokio::task::spawn_blocking(move || work(&cache))
        .await
        .map_err(store_err(OPERATION, SUBJECT))?
}

pub async fn load_read<T: DeserializeOwned + Send + 'static>(
    store: &SqlStore,
    account: &str,
    remote_id: &str,
    item: &str,
) -> Result<Option<Stored<T>>> {
    let key = read_key(account, remote_id, item);
    blocking(store, move |cache| {
        issue_cache_store::get(cache, &key)?
            .map(|bytes| issue_cache_store::decode(&bytes))
            .transpose()
    })
    .await
}

pub async fn save_read<T: Serialize>(
    store: &SqlStore,
    account: &str,
    remote_id: &str,
    item: &str,
    stored: &Stored<T>,
) -> Result<()> {
    let value = issue_cache_store::encode(stored)?;
    let key = read_key(account, remote_id, item);
    let scope = account_scope(account);
    blocking(store, move |cache| issue_cache_store::put(cache, &scope, None, &key, &value)).await
}

pub async fn retain_accounts(store: &SqlStore, accounts: Vec<String>) -> Result<()> {
    let mut keep: Vec<Vec<u8>> = accounts.iter().map(|account| account_scope(account)).collect();
    for connection in list_tracker_connections(store)? {
        keep.extend(issue_cache_store::tracker_scopes(&connection.connection_id));
    }
    blocking(store, move |cache| issue_cache_store::retain(cache, &keep)).await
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
        match self {
            Self::Tracker { connection, .. } => scope(&[TRACKER, &connection.connection_id]),
            Self::Forge { account, .. } => account_scope(account),
        }
    }

    async fn access<T: Send + 'static>(
        &self,
        store: &SqlStore,
        work: impl FnOnce(&StoreHandle, PageKeys, Option<String>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (version, version_bytes, fence) = match self {
            Self::Tracker { version, connection, .. } => {
                let stamp = version.key_bytes().to_vec();
                let fence =
                    Fence { connection_id: connection.connection_id.clone(), stamp: stamp.clone() };
                (Some(*version), stamp, Some(fence))
            }
            Self::Forge { .. } => (None, vec![FORGE_PAGE_FORMAT], None),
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
                let keys =
                    PageKeys { scope, fence, query: cache_key(&[query.as_bytes()]), version_bytes };
                work(&cache, keys, cursor)
            })
            .await
    }
}

struct PageKeys {
    scope: Vec<u8>,
    fence: Option<Fence>,
    query: Vec<u8>,
    version_bytes: Vec<u8>,
}

impl PageKeys {
    fn key(&self, cursor: Option<&str>) -> Vec<u8> {
        let cursor_bytes = cursor.map_or(&[][..], str::as_bytes);
        let page = cache_key(&[&self.version_bytes, &[u8::from(cursor.is_some())], cursor_bytes]);
        [self.query.as_slice(), page.as_slice()].concat()
    }
}

pub async fn load<T: IssuePage>(store: &SqlStore, key: &CacheKey) -> Result<Option<T>> {
    let source = key.clone();
    key.access(store, move |cache, keys, cursor| {
        issue_cache_store::get(cache, &keys.key(cursor.as_deref()))?
            .map(|bytes| {
                let page: T = issue_cache_store::decode(&bytes)?;
                page.next(&source)?;
                Ok(page)
            })
            .transpose()
    })
    .await
}

pub async fn save<T: IssuePage>(store: &SqlStore, key: &CacheKey, page: &T) -> Result<()> {
    let next = page.next(key)?;
    let value = issue_cache_store::encode(page)?;
    let source = key.clone();
    key.access(store, move |cache, keys, cursor| {
        let page_key = keys.key(cursor.as_deref());
        let fence = keys.fence.as_ref();
        let chain_kept = match (cursor.is_some(), issue_cache_store::get(cache, &page_key)?) {
            (true, _) => true,
            (false, Some(bytes)) => issue_cache_store::decode::<T>(&bytes)?.next(&source)? == next,
            (false, None) => false,
        };
        if chain_kept {
            return issue_cache_store::put(cache, &keys.scope, fence, &page_key, &value);
        }
        issue_cache_store::replace(cache, &keys.scope, fence, &keys.query, &[(page_key, value)])?
            .then_some(())
            .ok_or_else(|| store_failure(OPERATION, SUBJECT, OVERSIZED))
    })
    .await
}

pub async fn revise<T: IssuePage>(
    store: &SqlStore,
    key: &CacheKey,
    change: impl FnOnce(&mut T) -> bool + Send + 'static,
) -> Result<Option<Option<String>>> {
    let source = key.clone();
    key.access(store, move |cache, keys, cursor| {
        let page_key = keys.key(cursor.as_deref());
        let Some(bytes) = issue_cache_store::get(cache, &page_key)? else {
            return Ok(None);
        };
        let mut page: T = issue_cache_store::decode(&bytes)?;
        if change(&mut page) {
            let value = issue_cache_store::encode(&page)?;
            issue_cache_store::put(cache, &keys.scope, keys.fence.as_ref(), &page_key, &value)?;
        }
        page.next(&source).map(Some)
    })
    .await
}

pub async fn invalidate(store: &SqlStore, key: &CacheKey) -> Result<()> {
    key.access(store, |cache, keys, _| issue_cache_store::remove(cache, &keys.scope, &keys.query))
        .await
}

pub async fn marks(store: &SqlStore, scope: &MarkScope) -> Result<BTreeMap<String, i64>> {
    scope
        .access(store, None, |durable, prefix| {
            Ok(durable.snapshot()?.scan_values(&ISSUE_MARKS, &prefix)?.into_iter().collect())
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
