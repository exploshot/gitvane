use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use serde_json::Value;
use tokio::sync::Mutex;

use crate::contract::sync::{MAX_CACHED_PAGE_AGE, MAX_CACHED_PAGES, MAX_HEAVY_FETCH_AGE};

const MARKER_FIELDS: [&str; 13] = [
    "/number",
    "/state",
    "/isDraft",
    "/headRefOid",
    "/baseRefOid",
    "/headRefName",
    "/baseRefName",
    "/mergeable",
    "/reviewDecision",
    "/updatedAt",
    "/statusCheckRollup",
    "/stackEntry",
    "/repository",
];
const NODES: &str = "/nodes";
const PAGE_INFO: &str = "/pageInfo";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChangeMarker(u64);

impl ChangeMarker {
    pub(crate) fn from_connection(response: &Value, connection: &str) -> Self {
        let connection = response.pointer(connection);
        let nodes = connection.and_then(|found| found.pointer(NODES)).and_then(Value::as_array);
        let mut hasher = DefaultHasher::new();
        nodes.map(Vec::len).hash(&mut hasher);
        for node in nodes.into_iter().flatten() {
            for field in MARKER_FIELDS {
                node.pointer(field).map(Value::to_string).hash(&mut hasher);
            }
        }
        connection
            .and_then(|found| found.pointer(PAGE_INFO))
            .map(Value::to_string)
            .hash(&mut hasher);
        Self(hasher.finish())
    }
}

struct Entry<K, P> {
    key: K,
    marker: ChangeMarker,
    page: P,
    fetched: Instant,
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
            .find(|entry| {
                entry.key == *key
                    && entry.stored.elapsed() < MAX_CACHED_PAGE_AGE
                    && entry.fetched.elapsed() < MAX_HEAVY_FETCH_AGE
            })
            .map(|entry| (entry.marker, entry.page.clone()))
    }

    pub(crate) async fn renew(&self, key: &K) {
        let mut entries = self.entries.lock().await;
        if let Some(entry) = entries.iter_mut().find(|entry| entry.key == *key) {
            entry.stored = Instant::now();
        }
    }

    pub(crate) async fn store(&self, key: K, marker: ChangeMarker, page: P) {
        let mut entries = self.entries.lock().await;
        entries.retain(|entry| entry.key != key);
        if entries.len() >= MAX_CACHED_PAGES {
            entries.remove(0);
        }
        let now = Instant::now();
        entries.push(Entry { key, marker, page, fetched: now, stored: now });
    }

    pub(crate) async fn clear(&self) {
        self.entries.lock().await.clear();
    }
}
