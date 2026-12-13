use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::{TrackerConnection, TrackerIssuePreview, TrackerSource};

use crate::engine::{JIRA_ISSUES, JIRA_PROGRESS, RecordKey, WriteSet};
use crate::error::{store_err, store_failure};
use crate::{SqlStore, TrackerPreviewVersion};

const OPERATION: &str = "jira_triage";
const INVALID_VIEW: &str = "invalid Jira triage view";
const STALE: &str = "Jira connection changed during triage";

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub jql: String,
    pub issues: Vec<TrackerIssuePreview>,
    pub reviewed: BTreeMap<String, i64>,
    pub selected: Option<String>,
    pub synced_at: i64,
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
    fn snapshot(self, issues: Vec<TrackerIssuePreview>) -> Snapshot {
        Snapshot {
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

pub(crate) fn clear(writes: &mut WriteSet, id: &str) -> Result<()> {
    let prefix = RecordKey::new().text(id);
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
            crate::tracker_preview_version::lock_version(&store, id)?.ok_or_else(stale)?;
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

pub async fn load(store: Arc<SqlStore>, connection: TrackerConnection) -> Result<Vec<Snapshot>> {
    access(store, connection, None, |store, prefix| {
        let snapshot = store.durable().snapshot()?;
        let mut views = snapshot.scan_prefix(&JIRA_PROGRESS, &prefix)?;
        views.sort_by_key(|(_, record)| Reverse(record.version));
        views
            .into_iter()
            .map(|(key, progress)| {
                let body = snapshot.get(&JIRA_ISSUES, &key)?.ok_or_else(invalid)?;
                let issues = serde_json::from_str(&body.value)
                    .map_err(store_err(OPERATION, JIRA_ISSUES.name()))?;
                Ok(progress.value.snapshot(issues))
            })
            .collect()
    })
    .await
}

pub async fn sync(
    store: Arc<SqlStore>,
    connection: TrackerConnection,
    jql: String,
    issues: Vec<TrackerIssuePreview>,
    version: TrackerPreviewVersion,
) -> Result<Snapshot> {
    if jql.trim().is_empty()
        || issues.iter().any(|issue| issue.connection_id != connection.connection_id)
    {
        return Err(invalid());
    }
    access(store, connection, Some(version), move |store, prefix| {
        let key = prefix.text(&jql);
        let body =
            serde_json::to_string(&issues).map_err(store_err(OPERATION, JIRA_ISSUES.name()))?;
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
        Ok(progress.snapshot(issues))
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
