use std::collections::HashMap;

use super::PillCardBody;

#[derive(Debug, Default)]
pub struct IssuePill {
    generation: u64,
    resolved: HashMap<String, PillCardBody>,
}

impl IssuePill {
    pub fn begin(&mut self, key: &str) -> Option<u64> {
        self.generation += 1;
        (!self.resolved.contains_key(key)).then_some(self.generation)
    }

    pub fn clear(&mut self) {
        self.generation += 1;
    }

    pub fn refresh(&mut self) {
        self.clear();
        self.resolved.clear();
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub fn resolve(&mut self, generation: u64, key: String, body: PillCardBody) -> bool {
        let current = self.is_current(generation);
        if current {
            self.resolved.insert(key, body);
        }
        current
    }

    pub fn ready(&self, key: &str) -> Option<&PillCardBody> {
        self.resolved.get(key)
    }
}
