use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::jira_outbox::JiraQueue;
use shared_types::{JiraDetails, TrackerConnection, TrackerIssuePreview, TrackerSource};

use crate::engine::{JIRA_PROGRESS, JIRA_QUEUE, RecordKey, RecordVersion, WriteSet};
use crate::error::{store_err, store_failure};
use crate::issue_cache_store::{self, Fence, JIRA_SCOPE, cache_key, scope};
use crate::{SqlStore, StoreHandle, TrackerPreviewVersion};

const OPERATION: &str = "jira_triage";
const INVALID_VIEW: &str = "invalid Jira triage view";
const STALE: &str = "Jira connection changed during triage";
const ISSUE_TAG: &[u8] = b"issue";
const MANIFEST_TAG: &[u8] = b"manifest";

pub const DEFAULT_ISSUE_LIMIT: usize = 1000;
pub const MAX_ISSUE_LIMIT: usize = 10000;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueWindow {
    pub limit: usize,
    pub has_more: bool,
}

impl Default for IssueWindow {
    fn default() -> Self {
        Self { limit: DEFAULT_ISSUE_LIMIT, has_more: false }
    }
}

impl IssueWindow {
    pub fn next_limit(self) -> Option<usize> {
        (self.has_more && self.limit < MAX_ISSUE_LIMIT)
            .then(|| self.limit.saturating_mul(2).min(MAX_ISSUE_LIMIT))
    }
    pub fn valid_limit(limit: usize) -> bool {
        (1..=MAX_ISSUE_LIMIT).contains(&limit)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Freshness {
    #[default]
    Fresh,
    NeedsResync,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    window: IssueWindow,
    ids: Vec<String>,
}

struct ViewKeys {
    connection_id: String,
    scope: Vec<u8>,
    fence: Fence,
    stamp: Vec<u8>,
}

impl ViewKeys {
    fn new(connection: &TrackerConnection, version: TrackerPreviewVersion) -> Self {
        Self {
            connection_id: connection.connection_id.clone(),
            scope: scope(&[JIRA_SCOPE, &connection.connection_id]),
            fence: Fence {
                connection_id: connection.connection_id.clone(),
                stamp: version.key_bytes().to_vec(),
            },
            stamp: cache_key(&[
                &version.key_bytes(),
                &JiraDetails::CURRENT_RENDERING.to_le_bytes(),
                connection.base_url.as_bytes(),
            ]),
        }
    }

    fn view(&self, jql: &str) -> Vec<u8> {
        cache_key(&[self.connection_id.as_bytes(), jql.as_bytes()])
    }

    fn entry(&self, view: &[u8], tag: &[u8], issue_id: &str) -> Vec<u8> {
        [view, cache_key(&[tag, &self.stamp, issue_id.as_bytes()]).as_slice()].concat()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub window: IssueWindow,
    pub jql: String,
    pub issues: Vec<TrackerIssuePreview>,
    pub reviewed: BTreeMap<String, i64>,
    pub selected: Option<String>,
    pub synced_at: i64,
    pub freshness: Freshness,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Progress {
    jql: String,
    keys: BTreeSet<String>,
    reviewed: BTreeMap<String, i64>,
    selected: Option<String>,
    synced_at: i64,
    window: IssueWindow,
}

impl Progress {
    fn snapshot(self, issues: Vec<TrackerIssuePreview>, freshness: Freshness) -> Snapshot {
        Snapshot {
            freshness,
            window: self.window,
            jql: self.jql,
            issues,
            reviewed: self.reviewed,
            selected: self.selected,
            synced_at: self.synced_at,
        }
    }
}

fn invalid() -> Error {
    store_failure(OPERATION, JIRA_PROGRESS.name(), INVALID_VIEW)
}

fn read_queue(
    snapshot: &crate::engine::Snapshot,
    key: &RecordKey,
) -> Result<(RecordVersion, JiraQueue)> {
    Ok(match snapshot.get(&JIRA_QUEUE, key)? {
        Some(record) => (record.version, record.value),
        None => (RecordVersion::ABSENT, JiraQueue::default()),
    })
}

fn next_revision(revision: u64) -> Result<u64> {
    revision
        .checked_add(1)
        .ok_or_else(|| store_failure(OPERATION, JIRA_QUEUE.name(), "Jira queue revision exhausted"))
}

fn jira_queue(
    snapshot: &crate::engine::Snapshot,
    id: &str,
) -> Result<Option<(RecordVersion, JiraQueue)>> {
    if !crate::issue_tracker::stored_connection(snapshot, id)?
        .is_some_and(|connection| connection.source == TrackerSource::Jira)
    {
        return Ok(None);
    }
    let (version, queue) = read_queue(snapshot, &RecordKey::new().text(id))?;
    if queue.entries.iter().any(|entry| !entry.state.is_finished()) {
        return Err(Error::JiraQueuePending);
    }
    Ok(Some((version, queue)))
}

pub(crate) fn refuse_pending_queue(snapshot: &crate::engine::Snapshot, id: &str) -> Result<()> {
    jira_queue(snapshot, id).map(drop)
}

pub(crate) fn clear(
    snapshot: &crate::engine::Snapshot,
    writes: &mut WriteSet,
    id: &str,
) -> Result<()> {
    if let Some((version, previous)) = jira_queue(snapshot, id)? {
        let empty =
            JiraQueue { revision: next_revision(previous.revision)?, ..JiraQueue::default() };
        writes.put_if(&JIRA_QUEUE, &RecordKey::new().text(id), version, &empty)?;
    }
    crate::issue_cache::clear_marks(writes, id)?;
    clear_views(writes, id)
}

pub(crate) fn clear_views(writes: &mut WriteSet, id: &str) -> Result<()> {
    let prefix = RecordKey::new().text(id);
    writes.delete_prefix(&JIRA_PROGRESS, &prefix)
}

async fn access<T: Send + 'static>(
    store: Arc<SqlStore>,
    connection: TrackerConnection,
    expected: Option<TrackerPreviewVersion>,
    work: impl FnOnce(&SqlStore, RecordKey, ViewKeys) -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || {
        let id = &connection.connection_id;
        let stale = || store_failure(OPERATION, JIRA_PROGRESS.name(), STALE);
        #[cfg(unix)]
        let (version, _credentials, _data) =
            crate::tracker_preview_version::lock_version(store.database_path(), id)?
                .ok_or_else(stale)?;
        #[cfg(not(unix))]
        let version = crate::tracker_preview_version(&store, id)?.ok_or_else(stale)?;
        if expected.is_some_and(|prior| prior != version)
            || connection.source != TrackerSource::Jira
            || crate::get_tracker_connection(&store, id)?.as_ref() != Some(&connection)
        {
            return Err(stale());
        }
        let keys = ViewKeys::new(&connection, version);
        work(&store, RecordKey::new().text(id).text(&connection.base_url), keys)
    })
    .await
    .map_err(store_err(OPERATION, JIRA_PROGRESS.name()))?
}

pub async fn queue(store: Arc<SqlStore>, connection: TrackerConnection) -> Result<JiraQueue> {
    let key = RecordKey::new().text(&connection.connection_id);
    access(store, connection, None, move |store, _, _| {
        Ok(read_queue(&store.durable().snapshot()?, &key)?.1)
    })
    .await
}

pub async fn save_queue(
    store: Arc<SqlStore>,
    connection: TrackerConnection,
    mut queue: JiraQueue,
) -> Result<JiraQueue> {
    let key = RecordKey::new().text(&connection.connection_id);
    access(store, connection, None, move |store, _, _| {
        let (version, previous) = read_queue(&store.durable().snapshot()?, &key)?;
        if previous.revision != queue.revision {
            return Err(Error::StoreWriteConflict {
                keyspace: JIRA_QUEUE.name(),
                expected: queue.revision,
                found: previous.revision,
            });
        }
        queue.revision = next_revision(queue.revision)?;
        let mut writes = WriteSet::new();
        writes.put_if(&JIRA_QUEUE, &key, version, &queue)?;
        store.durable().commit(writes)?;
        Ok(queue)
    })
    .await
}

pub async fn load(store: Arc<SqlStore>, connection: TrackerConnection) -> Result<Vec<Snapshot>> {
    access(store, connection, None, |store, prefix, keys| {
        let cache = store.issue_cache()?;
        let snapshot = store.durable().snapshot()?;
        let mut views = snapshot.scan_prefix(&JIRA_PROGRESS, &prefix)?;
        views.sort_by_key(|(_, record)| Reverse(record.version));
        views.into_iter().map(|(_, progress)| load_view(&cache, &keys, progress.value)).collect()
    })
    .await
}

fn load_view(cache: &StoreHandle, keys: &ViewKeys, progress: Progress) -> Result<Snapshot> {
    let view = keys.view(&progress.jql);
    let manifest_key = keys.entry(&view, MANIFEST_TAG, "");
    let Some(bytes) = issue_cache_store::get(cache, &manifest_key)? else {
        return Ok(progress.snapshot(Vec::new(), Freshness::NeedsResync));
    };
    let manifest: Manifest = issue_cache_store::decode(&bytes)?;
    let ids: BTreeSet<_> = manifest.ids.iter().collect();
    if !IssueWindow::valid_limit(manifest.window.limit)
        || manifest.ids.len() > manifest.window.limit
        || ids.len() != manifest.ids.len()
    {
        return Err(invalid());
    }
    let issue_keys: Vec<_> =
        manifest.ids.iter().map(|id| keys.entry(&view, ISSUE_TAG, id)).collect();
    let entries = issue_cache_store::get_many(cache, &issue_keys)?;
    let complete = ids.iter().all(|id| progress.keys.contains(*id))
        && ids.len() == progress.keys.len()
        && entries.iter().all(Option::is_some);
    if !complete {
        return Ok(progress.snapshot(Vec::new(), Freshness::NeedsResync));
    }
    let issues = entries
        .iter()
        .flatten()
        .map(|bytes| issue_cache_store::decode(bytes))
        .collect::<Result<Vec<TrackerIssuePreview>>>()?;
    Ok(progress.snapshot(issues, Freshness::Fresh))
}

pub async fn sync_window(
    store: Arc<SqlStore>,
    connection: TrackerConnection,
    jql: String,
    issues: Vec<TrackerIssuePreview>,
    version: TrackerPreviewVersion,
    window: IssueWindow,
) -> Result<Snapshot> {
    if !IssueWindow::valid_limit(window.limit)
        || issues.len() > window.limit
        || jql.trim().is_empty()
        || issues.iter().any(|issue| issue.connection_id != connection.connection_id)
    {
        return Err(invalid());
    }
    access(store, connection, Some(version), move |store, prefix, keys| {
        let key = prefix.text(&jql);
        let keyset: BTreeSet<_> = issues.iter().map(|issue| issue.issue_id.clone()).collect();
        if keyset.len() != issues.len() {
            return Err(invalid());
        }
        let view = keys.view(&jql);
        let manifest =
            Manifest { window, ids: issues.iter().map(|issue| issue.issue_id.clone()).collect() };
        let mut entries =
            vec![(keys.entry(&view, MANIFEST_TAG, ""), issue_cache_store::encode(&manifest)?)];
        for issue in &issues {
            entries.push((
                keys.entry(&view, ISSUE_TAG, &issue.issue_id),
                issue_cache_store::encode(issue)?,
            ));
        }
        let cache = store.issue_cache()?;
        if !issue_cache_store::replace(&cache, &keys.scope, Some(&keys.fence), &view, &entries)? {
            return Err(Error::JiraResultsTooLarge);
        }
        let progress = store.durable().commit_optimistic(|snapshot| {
            let mut progress = match snapshot.get(&JIRA_PROGRESS, &key)? {
                Some(record) => record.value,
                None => Progress { jql: jql.clone(), ..Progress::default() },
            };
            progress.synced_at = jiff::Timestamp::now().as_millisecond();
            progress.window = window;
            progress.selected = progress.selected.filter(|id| keyset.contains(id));
            progress.keys.clone_from(&keyset);
            let mut writes = WriteSet::new();
            let revision = snapshot.version(&JIRA_PROGRESS, &key)?;
            writes.put_if(&JIRA_PROGRESS, &key, revision, &progress)?;
            Ok((writes, progress))
        })?;
        Ok(progress.snapshot(issues, Freshness::Fresh))
    })
    .await
}

pub async fn mark(
    store: Arc<SqlStore>,
    connection: TrackerConnection,
    jql: String,
    key: String,
    observed_update: Option<i64>,
    selected: Option<String>,
) -> Result<()> {
    access(store, connection, None, move |store, prefix, _| {
        let view = prefix.text(&jql);
        store.durable().commit_optimistic(|snapshot| {
            let record = snapshot.get(&JIRA_PROGRESS, &view)?.ok_or_else(invalid)?;
            let mut progress = record.value;
            if !progress.keys.contains(&key)
                || selected.as_ref().is_some_and(|id| !progress.keys.contains(id))
            {
                return Err(invalid());
            }
            if let Some(updated) = observed_update {
                progress.reviewed.insert(key.clone(), updated);
            } else {
                progress.reviewed.remove(&key);
            }
            progress.selected.clone_from(&selected);
            let mut writes = WriteSet::new();
            writes.put_if(&JIRA_PROGRESS, &view, record.version, &progress)?;
            Ok((writes, ()))
        })
    })
    .await
}
