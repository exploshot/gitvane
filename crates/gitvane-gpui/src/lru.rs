use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

pub struct Lru<K, V> {
    entries: HashMap<K, (u64, V)>,
    order: BTreeMap<u64, K>,
    tick: u64,
}

impl<K: Clone + Eq + Hash, V> Default for Lru<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Clone + Eq + Hash, V> Lru<K, V> {
    pub fn new() -> Self {
        Self { entries: HashMap::new(), order: BTreeMap::new(), tick: 0 }
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    pub fn touch<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        let (stored, (previous, _)) = self.entries.get_key_value(key)?;
        let stored = stored.clone();
        let previous = *previous;
        let tick = self.next_tick();
        self.order.remove(&previous);
        self.order.insert(tick, stored);
        let entry = self.entries.get_mut(key)?;
        entry.0 = tick;
        Some(&mut entry.1)
    }

    pub fn contains<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.entries.contains_key(key)
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let replaced = self.remove(&key);
        let tick = self.next_tick();
        self.order.insert(tick, key.clone());
        self.entries.insert(key, (tick, value));
        replaced
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        let (tick, value) = self.entries.remove(key)?;
        self.order.remove(&tick);
        Some(value)
    }

    pub fn pop_oldest(&mut self) -> Option<(K, V)> {
        let (_, key) = self.order.pop_first()?;
        let (_, value) = self.entries.remove(&key)?;
        Some((key, value))
    }

    pub fn trim(&mut self, limit: usize) -> Vec<K> {
        let mut evicted = Vec::new();
        while self.entries.len() > limit
            && let Some((key, _)) = self.pop_oldest()
        {
            evicted.push(key);
        }
        evicted
    }

    pub fn trim_bytes(
        &mut self,
        budget: usize,
        size: impl Fn(&V) -> usize,
        protected: impl Fn(&V) -> bool,
    ) -> Vec<K> {
        let mut total: usize = self.entries.values().map(|(_, value)| size(value)).sum();
        let candidates: Vec<(K, usize)> = self
            .order
            .values()
            .filter_map(|key| {
                self.entries
                    .get(key)
                    .filter(|(_, value)| !protected(value) && size(value) > 0)
                    .map(|(_, value)| (key.clone(), size(value)))
            })
            .collect();
        let mut evicted = Vec::new();
        for (key, bytes) in candidates {
            if total <= budget {
                break;
            }
            self.remove(&key);
            total -= bytes;
            evicted.push(key);
        }
        evicted
    }
}
