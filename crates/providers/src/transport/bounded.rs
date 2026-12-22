use std::collections::{HashMap, VecDeque};

use shared_errors::{Error, Result};

const EMPTY_CAPACITY: &str = "a bounded provider cache needs a positive capacity";

pub(crate) async fn read_capped<E>(
    response: &mut reqwest::Response,
    max_bytes: usize,
    on_chunk_error: impl Fn(reqwest::Error) -> E,
    on_oversize: impl Fn() -> E,
) -> std::result::Result<Vec<u8>, E> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(&on_chunk_error)? {
        if chunk.len() > max_bytes.saturating_sub(bytes.len()) {
            return Err(on_oversize());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub struct BoundedFifoMap<V> {
    capacity: usize,
    order: VecDeque<String>,
    entries: HashMap<String, V>,
}

impl<V> BoundedFifoMap<V> {
    pub fn new(capacity: usize) -> Result<Self> {
        if capacity == 0 {
            return Err(Error::Validation { reason: EMPTY_CAPACITY.to_owned() });
        }
        Ok(Self { capacity, order: VecDeque::new(), entries: HashMap::new() })
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.entries.get(key)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.values()
    }

    pub fn insert(&mut self, key: &str, value: V) {
        if self.entries.insert(key.to_owned(), value).is_none() {
            self.order.push_back(key.to_owned());
        }
        let excess = self.entries.len().saturating_sub(self.capacity);
        for evicted in self.order.drain(..excess) {
            self.entries.remove(&evicted);
        }
    }

    pub fn insert_evicting_expired(
        &mut self,
        key: &str,
        value: V,
        is_expired: impl Fn(&V) -> bool,
    ) -> bool {
        if self.entries.contains_key(key) {
            self.entries.insert(key.to_owned(), value);
            return true;
        }
        if self.entries.len() == self.capacity {
            let expired_index = self
                .order
                .iter()
                .position(|candidate| self.entries.get(candidate).is_some_and(&is_expired));
            let Some(index) = expired_index else {
                return false;
            };
            if let Some(evicted) = self.order.remove(index) {
                self.entries.remove(&evicted);
            }
        }
        self.order.push_back(key.to_owned());
        self.entries.insert(key.to_owned(), value);
        true
    }
}

impl<V> BoundedFifoMap<V> {
    pub fn remove(&mut self, key: &str) -> Option<V> {
        let removed = self.entries.remove(key)?;
        self.order.retain(|candidate| candidate != key);
        Some(removed)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn ordered(&self) -> impl Iterator<Item = (&str, &V)> {
        self.order.iter().filter_map(|key| self.entries.get(key).map(|value| (key.as_str(), value)))
    }
}
