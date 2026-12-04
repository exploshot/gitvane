use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::Mutex;

const MAX_CACHED_PAGES: usize = 64;
const MAX_CACHED_PAGE_AGE: Duration = Duration::from_secs(600);
const MARKER_FIELDS: [&str; 10] = [
    "/number",
    "/state",
    "/isDraft",
    "/headRefOid",
    "/baseRefOid",
    "/mergeable",
    "/reviewDecision",
    "/updatedAt",
    "/statusCheckRollup/state",
    "/repository/databaseId",
];
const NODES: &str = "/nodes";
const PAGE_INFO: &str = "/pageInfo";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChangeMarker {
    rows: Vec<Vec<Option<Value>>>,
    page_info: Option<Value>,
}

impl ChangeMarker {
    pub(crate) fn from_connection(response: &Value, connection: &str) -> Self {
        let connection = response.pointer(connection);
        let rows = connection
            .and_then(|found| found.pointer(NODES))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|node| MARKER_FIELDS.iter().map(|field| node.pointer(field).cloned()).collect())
            .collect();
        Self { rows, page_info: connection.and_then(|found| found.pointer(PAGE_INFO)).cloned() }
    }
}

struct Entry<K, P> {
    key: K,
    marker: ChangeMarker,
    page: P,
    stored: Instant,
}

pub(crate) struct ProbeCache<K, P> {
    entries: Mutex<Vec<Entry<K, P>>>,
}

impl<K: PartialEq, P: Clone> ProbeCache<K, P> {
    pub(crate) fn new() -> Self {
        Self { entries: Mutex::new(Vec::new()) }
    }

    pub(crate) async fn fresh(&self, key: &K) -> Option<(ChangeMarker, P)> {
        let entries = self.entries.lock().await;
        entries
            .iter()
            .find(|entry| entry.key == *key && entry.stored.elapsed() < MAX_CACHED_PAGE_AGE)
            .map(|entry| (entry.marker.clone(), entry.page.clone()))
    }

    pub(crate) async fn store(&self, key: K, marker: ChangeMarker, page: P) {
        let mut entries = self.entries.lock().await;
        entries.retain(|entry| entry.key != key);
        if entries.len() >= MAX_CACHED_PAGES {
            entries.remove(0);
        }
        entries.push(Entry { key, marker, page, stored: Instant::now() });
    }
}
