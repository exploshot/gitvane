use std::collections::VecDeque;

pub struct RecencyCache<K, V> {
    entries: VecDeque<(K, V)>,
    protected: Vec<K>,
    capacity: usize,
}

impl<K: PartialEq, V: Clone> RecencyCache<K, V> {
    pub fn new(capacity: usize) -> Self {
        Self { entries: VecDeque::with_capacity(capacity), protected: Vec::new(), capacity }
    }

    pub fn protect(&mut self, keys: Vec<K>) {
        self.protected = keys;
    }

    pub fn get(&mut self, key: &K) -> Option<V> {
        let at = self.entries.iter().position(|(held, _)| held == key)?;
        self.entries.make_contiguous()[at..].rotate_left(1);
        self.entries.back().map(|(_, value)| value.clone())
    }

    pub fn admit(&mut self, key: K, value: V) {
        self.entries.retain(|(held, _)| *held != key);
        if self.entries.len() >= self.capacity {
            let Some(victim) =
                self.entries.iter().position(|(held, _)| !self.protected.contains(held))
            else {
                return;
            };
            self.entries.remove(victim);
        }
        self.entries.push_back((key, value));
    }

    pub fn fill(&mut self, key: K, value: V) {
        if self.entries.len() < self.capacity || self.protected.contains(&key) {
            self.admit(key, value);
        }
    }

    pub fn get_or_admit(&mut self, key: K, build: impl FnOnce() -> V) -> V {
        if let Some(value) = self.get(&key) {
            return value;
        }
        let value = build();
        self.admit(key, value.clone());
        value
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
