use std::collections::VecDeque;
use std::time::{Duration, Instant};

struct Entry<K> {
    key: K,
    loaded: Instant,
    bytes: Option<usize>,
    oversized: bool,
}

pub struct ByteLru<K> {
    entries: VecDeque<Entry<K>>,
    max_entries: usize,
    byte_budget: usize,
    ttl: Duration,
}

impl<K: Clone + PartialEq> ByteLru<K> {
    pub fn new(max_entries: usize, byte_budget: usize, ttl: Duration) -> Self {
        Self { entries: VecDeque::new(), max_entries, byte_budget, ttl }
    }

    pub fn total_bytes(&self) -> usize {
        self.entries.iter().filter_map(|entry| entry.bytes).sum()
    }

    pub fn is_oversized(&self, key: &K) -> bool {
        self.entries.iter().any(|entry| entry.oversized && &entry.key == key)
    }

    pub fn touch(&mut self, key: &K) -> Vec<K> {
        let now = Instant::now();
        if let Some(position) = self.entries.iter().position(|entry| &entry.key == key)
            && let Some(entry) = self.entries.remove(position)
        {
            if entry.loaded.elapsed() < self.ttl {
                self.entries.push_back(entry);
                return Vec::new();
            }
            self.push(key, now);
            return vec![entry.key];
        }
        self.push(key, now);
        let mut evicted = Vec::new();
        while self.entries.len() > self.max_entries {
            if let Some(entry) = self.entries.pop_front() {
                evicted.push(entry.key);
            }
        }
        evicted
    }

    pub fn record(&mut self, key: &K, bytes: usize) -> Vec<K> {
        let Some(entry) = self.entries.iter_mut().find(|entry| &entry.key == key) else {
            return Vec::new();
        };
        if entry.bytes.is_some() || entry.oversized {
            return Vec::new();
        }
        if bytes > self.byte_budget {
            entry.oversized = true;
            return vec![key.clone()];
        }
        entry.bytes = Some(bytes);
        let mut evicted = Vec::new();
        while self.total_bytes() > self.byte_budget {
            let Some(oldest) = self.entries.pop_front() else { break };
            evicted.push(oldest.key);
        }
        evicted
    }

    fn push(&mut self, key: &K, loaded: Instant) {
        self.entries.push_back(Entry { key: key.clone(), loaded, bytes: None, oversized: false });
    }
}
