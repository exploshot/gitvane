use shared_errors::Error;
use shared_types::{DiffFileStats, DiffTarget};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

pub const DIFF_STATS_CACHE_CAPACITY: usize = 64;
const DIFF_STATS_CACHE_ENTRY_LOST: &str = "diff stats cache entry vanished under lock";
const DIFF_STATS_CACHE_POISONED: &str = "diff stats cache lock is poisoned";

type CacheEntries = VecDeque<(ImmutableTarget, Vec<DiffFileStats>)>;

#[derive(Clone, PartialEq, Eq)]
struct ImmutableTarget {
    repository: String,
    old_sha: Option<String>,
    new_sha: String,
    paths: Vec<String>,
}

impl ImmutableTarget {
    fn of(repository: &str, target: &DiffTarget, paths: &[String]) -> Option<Self> {
        let (old_sha, new_sha) = match target {
            DiffTarget::TreeToTree { old_sha, new_sha } => (Some(old_sha.clone()), new_sha.clone()),
            DiffTarget::EmptyTreeToTree { new_sha } => (None, new_sha.clone()),
            DiffTarget::WorkdirToIndex
            | DiffTarget::IndexToHead
            | DiffTarget::TreeToWorkdir { .. }
            | DiffTarget::TreeToIndex { .. } => return None,
        };
        Some(Self { repository: repository.to_owned(), old_sha, new_sha, paths: paths.to_vec() })
    }
}

#[derive(Clone, Default)]
pub struct DiffStatsCache {
    entries: Arc<Mutex<CacheEntries>>,
}

impl DiffStatsCache {
    pub fn get_or_compute(
        &self,
        repository: &str,
        target: &DiffTarget,
        paths: &[String],
        compute: impl FnOnce() -> Result<Vec<DiffFileStats>, Error>,
    ) -> Result<Vec<DiffFileStats>, Error> {
        let Some(key) = ImmutableTarget::of(repository, target, paths) else {
            return compute();
        };
        if let Some(hit) = self.touch(&key)? {
            return Ok(hit);
        }
        let computed = compute()?;
        if computed.iter().any(|stats| matches!(stats, DiffFileStats::Unavailable { .. })) {
            return Ok(computed);
        }
        let mut entries = self.lock()?;
        if entries.len() == DIFF_STATS_CACHE_CAPACITY {
            entries.pop_back();
        }
        entries.push_front((key, computed.clone()));
        Ok(computed)
    }

    fn touch(&self, key: &ImmutableTarget) -> Result<Option<Vec<DiffFileStats>>, Error> {
        let mut entries = self.lock()?;
        let Some(position) = entries.iter().position(|(cached, _)| cached == key) else {
            return Ok(None);
        };
        let entry = entries
            .remove(position)
            .ok_or_else(|| Error::Ipc { detail: DIFF_STATS_CACHE_ENTRY_LOST.to_owned() })?;
        let stats = entry.1.clone();
        entries.push_front(entry);
        Ok(Some(stats))
    }

    fn lock(&self) -> Result<MutexGuard<'_, CacheEntries>, Error> {
        self.entries.lock().map_err(|_| Error::Ipc { detail: DIFF_STATS_CACHE_POISONED.to_owned() })
    }
}
