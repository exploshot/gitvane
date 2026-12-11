use std::collections::hash_map::DefaultHasher;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde_json::Value;
use shared_errors::Result;
use tokio::sync::Mutex;

use crate::contract::sync::{
    MAX_CACHED_PAGE_AGE_SECONDS, MAX_CACHED_PAGE_BYTES, MAX_CACHED_PAGES,
    MAX_HEAVY_FETCH_AGE_SECONDS,
};
use crate::contract::time::Clock;
use crate::transport::GraphQlResponse;

const MARKER_FIELDS: &str = "number state isDraft headRefOid baseRefOid headRefName baseRefName \
    mergeable reviewDecision updatedAt statusCheckRollup stackEntry repository";
const NODES: &str = "nodes";
const PAGE_INFO: &str = "pageInfo";

pub(crate) fn change_marker(response: &Value, connection: &str) -> u64 {
    let connection = response.pointer(connection);
    let nodes = connection.and_then(|found| found.get(NODES)).and_then(Value::as_array);
    let mut hasher = DefaultHasher::new();
    for node in nodes.into_iter().flatten() {
        for field in MARKER_FIELDS.split_ascii_whitespace() {
            node.get(field).map(Value::to_string).hash(&mut hasher);
        }
    }
    connection.and_then(|found| found.get(PAGE_INFO)).map(Value::to_string).hash(&mut hasher);
    hasher.finish()
}

struct Entry<K, P> {
    key: K,
    marker: u64,
    bytes: usize,
    page: P,
    fetched: i64,
    stored: i64,
    probe_due: bool,
}

pub(crate) struct ProbeCache<K, P> {
    entries: Mutex<Vec<Entry<K, P>>>,
    clock: Arc<dyn Clock>,
    min_probe_interval_seconds: i64,
    unprobed: fn(P) -> P,
}

impl<K: PartialEq, P: Clone> ProbeCache<K, P> {
    pub(crate) fn new(
        clock: Arc<dyn Clock>,
        min_probe_interval_seconds: i64,
        unprobed: fn(P) -> P,
    ) -> Self {
        Self { entries: Mutex::new(Vec::new()), clock, min_probe_interval_seconds, unprobed }
    }

    pub(crate) async fn unchanged_or_refetch<Probe, Refresh>(
        &self,
        key: &K,
        connection: &str,
        probe: Probe,
        refresh: Refresh,
    ) -> Result<Option<P>>
    where
        Probe: Future<Output = Result<GraphQlResponse>>,
        Refresh: FnOnce(P, GraphQlResponse) -> Result<P>,
    {
        let now = self.clock.unix_seconds()?;
        let cached = self.entries.lock().await.iter().find_map(|entry| {
            (entry.key == *key
                && (0..MAX_CACHED_PAGE_AGE_SECONDS).contains(&now.saturating_sub(entry.stored))
                && (0..MAX_HEAVY_FETCH_AGE_SECONDS).contains(&now.saturating_sub(entry.fetched)))
            .then(|| (entry.marker, entry.page.clone(), entry.stored, entry.probe_due))
        });
        let Some((marker, page, stored, probe_due)) = cached else {
            return Ok(None);
        };
        if !probe_due && now.saturating_sub(stored) < self.min_probe_interval_seconds {
            return Ok(Some((self.unprobed)(page)));
        }
        match probe.await {
            Ok(response) if change_marker(&response.value, connection) == marker => {
                let renewed = self.clock.unix_seconds()?;
                if let Some(entry) =
                    self.entries.lock().await.iter_mut().find(|entry| entry.key == *key)
                {
                    entry.stored = renewed;
                    entry.probe_due = false;
                }
                refresh(page, response).map(Some)
            }
            Ok(_) | Err(_) => Ok(None),
        }
    }

    pub(crate) async fn store(&self, key: K, marker: u64, bytes: usize, page: P) -> Result<()> {
        let now = self.clock.unix_seconds()?;
        let mut entries = self.entries.lock().await;
        entries.retain(|entry| entry.key != key);
        if bytes > MAX_CACHED_PAGE_BYTES {
            return Ok(());
        }
        let mut held: usize = entries.iter().map(|entry| entry.bytes).sum();
        while entries.len() >= MAX_CACHED_PAGES || held + bytes > MAX_CACHED_PAGE_BYTES {
            held -= entries.remove(0).bytes;
        }
        entries.push(Entry {
            key,
            marker,
            bytes,
            page,
            fetched: now,
            stored: now,
            probe_due: false,
        });
        Ok(())
    }

    pub(crate) async fn force_probe_where(&self, matches: impl Fn(&K) -> bool) {
        self.entries
            .lock()
            .await
            .iter_mut()
            .filter(|entry| matches(&entry.key))
            .for_each(|entry| entry.probe_due = true);
    }

    pub(crate) async fn forget_where(&self, matches: impl Fn(&K) -> bool) {
        self.entries.lock().await.retain(|entry| !matches(&entry.key));
    }
}
