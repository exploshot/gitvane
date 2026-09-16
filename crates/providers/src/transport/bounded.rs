use std::collections::{HashMap, VecDeque};

use shared_errors::{Error, Result};

const EMPTY_CAPACITY: &str = "a bounded provider cache needs a positive capacity";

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
    ) {
        if self.entries.insert(key.to_owned(), value).is_none() {
            self.order.push_back(key.to_owned());
        }
        let excess = self.entries.len().saturating_sub(self.capacity);
        for _ in 0..excess {
            let expired_index = self
                .order
                .iter()
                .position(|candidate| self.entries.get(candidate).is_some_and(&is_expired));
            let victim = expired_index.or(if self.order.is_empty() { None } else { Some(0) });
            let Some(index) = victim else {
                break;
            };
            if let Some(evicted) = self.order.remove(index) {
                self.entries.remove(&evicted);
            }
        }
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
