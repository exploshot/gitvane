use std::collections::{HashMap, HashSet};

use super::PillCardBody;

#[derive(Debug, Default)]
pub struct IssuePill {
    generation: u64,
    resolved: HashMap<String, PillCardBody>,
    pending: HashSet<String>,
    clicked: HashSet<String>,
}

impl IssuePill {
    pub fn begin(&mut self, key: &str) -> Option<u64> {
        (!self.resolved.contains_key(key) && self.pending.insert(key.to_owned()))
            .then_some(self.generation)
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.pending.clear();
        self.clicked.clear();
    }

    pub fn mark_clicked(&mut self, key: &str) {
        if self.pending.contains(key) {
            self.clicked.insert(key.to_owned());
        }
    }

    pub fn take_clicked(&mut self, generation: u64, key: &str) -> bool {
        self.generation == generation && self.clicked.remove(key)
    }

    pub fn refresh(&mut self) {
        self.clear();
        self.resolved.clear();
    }

    pub fn resolve(&mut self, generation: u64, key: String, body: PillCardBody) -> bool {
        let current = self.generation == generation;
        if current {
            self.pending.remove(&key);
            self.clicked.remove(&key);
            self.resolved.insert(key, body);
        }
        current
    }

    pub fn fail(&mut self, generation: u64, key: &str) -> bool {
        let current = self.generation == generation;
        if current {
            self.pending.remove(key);
            self.clicked.remove(key);
        }
        current
    }

    pub fn ready(&self, key: &str) -> Option<&PillCardBody> {
        self.resolved.get(key)
    }
}
