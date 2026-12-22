use std::sync::{Mutex, MutexGuard};

use reqwest::Url;
use shared_errors::Result;

use crate::transport::{
    bounded::BoundedFifoMap, conditional::RequestKey, pagination::DEFAULT_PAGE_SIZE,
};
use crate::wire::invalid;

const MAX_CACHED_LIST_PAGE_SETS: usize = 256;
const LIST_VALIDATOR_PREFIX: &str = "gitvane-list";
const POISONED_LIST_PAGE_CACHE: &str = "the list page validator cache lock is poisoned";

#[derive(Debug, Clone)]
pub struct ListPageSet {
    sweep: String,
    pub pages: Vec<(Url, String)>,
    next: Option<Url>,
}

struct ListPageSets {
    entries: BoundedFifoMap<ListPageSet>,
    sweeps: u64,
}

pub struct ListPageCache {
    sets: Mutex<ListPageSets>,
}

impl ListPageCache {
    pub fn new() -> Result<Self> {
        let entries = BoundedFifoMap::new(MAX_CACHED_LIST_PAGE_SETS)?;
        Ok(Self { sets: Mutex::new(ListPageSets { entries, sweeps: 0 }) })
    }

    fn locked(&self) -> Result<MutexGuard<'_, ListPageSets>> {
        self.sets.lock().map_err(|_| invalid(POISONED_LIST_PAGE_CACHE))
    }

    pub fn begin(
        &self,
        key: &RequestKey,
        url: &Url,
        etag: String,
        next: &Url,
        stored_at: i64,
    ) -> Result<String> {
        let mut sets = self.locked()?;
        sets.sweeps += 1;
        let sweep = format!("{LIST_VALIDATOR_PREFIX}-{stored_at}-{}", sets.sweeps);
        let validator = format!("\"{sweep}\"");
        let set = ListPageSet { sweep, pages: vec![(url.clone(), etag)], next: Some(next.clone()) };
        sets.entries.insert(key.as_str(), set);
        Ok(validator)
    }

    pub fn extend(
        &self,
        sweep: &str,
        url: &Url,
        etag: Option<String>,
        next: Option<&Url>,
        items: usize,
    ) -> Result<()> {
        let mut sets = self.locked()?;
        let Some(key) = sets
            .entries
            .ordered()
            .find(|(_, set)| set.sweep == sweep && set.next.as_ref() == Some(url))
            .map(|(key, _)| key.to_owned())
        else {
            return Ok(());
        };
        let Some(mut set) = sets.entries.remove(&key) else {
            return Ok(());
        };
        if let Some(etag) = etag
            && (next.is_some() || !is_full_page(items))
        {
            set.pages.push((url.clone(), etag));
            set.next = next.cloned();
            sets.entries.insert(&key, set);
        }
        Ok(())
    }

    pub fn complete(&self, key: &RequestKey, validator: &str) -> Result<Option<ListPageSet>> {
        Ok(self
            .locked()?
            .entries
            .get(key.as_str())
            .filter(|set| set.sweep == validator.trim_matches('"') && set.next.is_none())
            .cloned())
    }
}

pub fn is_full_page(items: usize) -> bool {
    items >= DEFAULT_PAGE_SIZE as usize
}
