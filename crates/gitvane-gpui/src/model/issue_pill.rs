use std::collections::{HashMap, HashSet};

use super::PillCardBody;

const FIRST_SOURCE: usize = 0;

#[derive(Debug, Default)]
pub struct IssuePill {
    generation: u64,
    resolved: HashMap<String, Vec<PillCardBody>>,
    chosen: HashMap<String, usize>,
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
        self.chosen.clear();
    }

    pub fn resolve(&mut self, generation: u64, key: String, bodies: Vec<PillCardBody>) -> bool {
        let current = self.generation == generation;
        if current {
            self.pending.remove(&key);
            self.clicked.remove(&key);
            self.chosen.remove(&key);
            self.resolved.insert(key, bodies);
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
        self.resolved.get(key)?.get(self.chosen_index(key))
    }

    pub fn choose(&mut self, key: &str, index: usize) {
        if self.resolved.get(key).is_some_and(|bodies| index < bodies.len()) {
            self.chosen.insert(key.to_owned(), index);
        }
    }

    pub fn sources(&self, key: &str) -> Vec<(String, bool)> {
        let chosen = self.chosen_index(key);
        self.resolved
            .get(key)
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(index, body)| (body.source_label(), index == chosen))
            .collect()
    }

    fn chosen_index(&self, key: &str) -> usize {
        self.chosen.get(key).map_or(FIRST_SOURCE, |index| *index)
    }
}
