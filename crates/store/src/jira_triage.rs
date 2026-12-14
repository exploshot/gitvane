use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::jira_outbox::JiraQueue;
use shared_types::{JiraDetails, TrackerConnection, TrackerIssuePreview, TrackerSource};

use crate::engine::{JIRA_ISSUES, JIRA_PROGRESS, JIRA_QUEUE, RecordKey, RecordVersion, WriteSet};
use crate::error::{store_err, store_failure};
use crate::{SqlStore, TrackerPreviewVersion};

const OPERATION: &str = "jira_triage";
const INVALID_VIEW: &str = "invalid Jira triage view";
const STALE: &str = "Jira connection changed during triage";
const MALFORMED_RENDERING: &str = "Jira renderingVersion is not an unsigned integer";
const MISSING_WINDOW: &str = "cached Jira issues have no window";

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

#[derive(Serialize, Deserialize)]
struct CachedIssues<T> {
    window: IssueWindow,
    issues: T,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Freshness {
    #[default]
    Fresh,
    StaleRendering,
}

fn has_stale_rendering(body: &serde_json::Value) -> Result<bool> {
    let current = u64::from(JiraDetails::CURRENT_RENDERING);
    let Some(issues) = body.get("issues").and_then(serde_json::Value::as_array) else {
        return Ok(false);
    };
    for jira in issues.iter().filter_map(|issue| issue.pointer("/details/jira")) {
        let stale = match jira.get("renderingVersion") {
            None => jira.is_object(),
            Some(version) => {
                version.as_u64().ok_or_else(|| {
                    store_failure(OPERATION, JIRA_ISSUES.name(), MALFORMED_RENDERING)
                })? < current
            }
        };
        if stale {
            return Ok(true);
        }
    }
    Ok(false)
}

fn decode_issues(body: &str) -> Result<(CachedIssues<Vec<TrackerIssuePreview>>, Freshness)> {
    let failure = || store_err(OPERATION, JIRA_ISSUES.name());
    let mut tree: serde_json::Value = serde_json::from_str(body).map_err(failure())?;
    if has_stale_rendering(&tree)? {
        let window = tree
            .get_mut("window")
            .map(serde_json::Value::take)
            .ok_or_else(|| store_failure(OPERATION, JIRA_ISSUES.name(), MISSING_WINDOW))?;
        let window = serde_json::from_value(window).map_err(failure())?;
        return Ok((CachedIssues { window, issues: Vec::new() }, Freshness::StaleRendering));
    }
    let cached = serde_json::from_value(tree).map_err(failure())?;
    Ok((cached, Freshness::Fresh))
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
}

impl Progress {
    fn snapshot(
        self,
        issues: Vec<TrackerIssuePreview>,
        window: IssueWindow,
        freshness: Freshness,
    ) -> Snapshot {
        Snapshot {
            freshness,
            window,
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

pub(crate) fn clear(
    snapshot: &crate::engine::Snapshot,
    writes: &mut WriteSet,
    id: &str,
) -> Result<()> {
    if crate::issue_tracker::stored_connection(snapshot, id)?
        .is_some_and(|connection| connection.source == TrackerSource::Jira)
    {
        let key = RecordKey::new().text(id);
        let (version, previous) = read_queue(snapshot, &key)?;
        if previous.entries.iter().any(|entry| !entry.state.is_finished()) {
            return Err(Error::JiraQueuePending);
        }
        let empty =
            JiraQueue { revision: next_revision(previous.revision)?, ..JiraQueue::default() };
        writes.put_if(&JIRA_QUEUE, &key, version, &empty)?;
    }
    crate::issue_cache::clear_marks(writes, id)?;
    clear_views(writes, id)
}

pub(crate) fn clear_views(writes: &mut WriteSet, id: &str) -> Result<()> {
    let prefix = RecordKey::new().text(id);
    crate::issue_cache::clear_pages(writes, id)?;
    writes.delete_prefix(&JIRA_PROGRESS, &prefix)?;
    writes.delete_prefix(&JIRA_ISSUES, &prefix)
}

async fn access<T: Send + 'static>(
    store: Arc<SqlStore>,
    connection: TrackerConnection,
    expected: Option<TrackerPreviewVersion>,
    work: impl FnOnce(&SqlStore, RecordKey) -> Result<T> + Send + 'static,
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
        work(&store, RecordKey::new().text(id).text(&connection.base_url))
    })
    .await
    .map_err(store_err(OPERATION, JIRA_PROGRESS.name()))?
}

pub async fn queue(store: Arc<SqlStore>, connection: TrackerConnection) -> Result<JiraQueue> {
    let key = RecordKey::new().text(&connection.connection_id);
    access(store, connection, None, move |store, _| {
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
    access(store, connection, None, move |store, _| {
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
    access(store, connection, None, |store, prefix| {
        let snapshot = store.durable().snapshot()?;
        let mut views = snapshot.scan_prefix(&JIRA_PROGRESS, &prefix)?;
        views.sort_by_key(|(_, record)| Reverse(record.version));
        views
            .into_iter()
            .map(|(key, progress)| {
                let body = snapshot.get(&JIRA_ISSUES, &key)?.ok_or_else(invalid)?;
                let (cached, freshness) = decode_issues(&body.value)?;
                if !IssueWindow::valid_limit(cached.window.limit)
                    || cached.issues.len() > cached.window.limit
                {
                    return Err(invalid());
                }
                Ok(progress.value.snapshot(cached.issues, cached.window, freshness))
            })
            .collect()
    })
    .await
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
    access(store, connection, Some(version), move |store, prefix| {
        let key = prefix.text(&jql);
        let body = serde_json::to_string(&CachedIssues { window, issues: &issues })
            .map_err(store_err(OPERATION, JIRA_ISSUES.name()))?;
        const ENCODING_HEADROOM: usize = 64;
        if body.len() > crate::engine::MAX_RECORD_BYTES - ENCODING_HEADROOM {
            return Err(Error::JiraResultsTooLarge);
        }
        let keys: BTreeSet<_> = issues.iter().map(|issue| issue.issue_id.clone()).collect();
        if keys.len() != issues.len() {
            return Err(invalid());
        }
        let progress = store.durable().commit_optimistic(|snapshot| {
            let mut progress = match snapshot.get(&JIRA_PROGRESS, &key)? {
                Some(record) => record.value,
                None => Progress { jql: jql.clone(), ..Progress::default() },
            };
            progress.synced_at = jiff::Timestamp::now().as_millisecond();
            progress.selected = progress.selected.filter(|id| keys.contains(id));
            progress.keys.clone_from(&keys);
            let mut writes = WriteSet::new();
            let revision = snapshot.version(&JIRA_PROGRESS, &key)?;
            writes.put_if(&JIRA_PROGRESS, &key, revision, &progress)?;
            writes.put(&JIRA_ISSUES, &key, &body)?;
            Ok((writes, progress))
        })?;
        Ok(progress.snapshot(issues, window, Freshness::Fresh))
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
    access(store, connection, None, move |store, prefix| {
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
