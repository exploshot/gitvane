use std::path::{Path, PathBuf};

use crate::model::ReviewKey;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TabKey {
    Repository(PathBuf),
    Review(ReviewKey),
}

pub trait TabEntry {
    fn key(&self) -> TabKey;
    fn is(&self, key: &TabKey) -> bool {
        self.key() == *key
    }
}

#[derive(Debug)]
pub struct TabModel<T: TabEntry> {
    tabs: Vec<T>,
    active: Option<usize>,
}

impl<T: TabEntry> Default for TabModel<T> {
    fn default() -> Self {
        Self { tabs: Vec::new(), active: None }
    }
}

impl<T: TabEntry> TabModel<T> {
    pub fn tabs(&self) -> &[T] {
        &self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active(&self) -> Option<&T> {
        self.active.and_then(|index| self.tabs.get(index))
    }

    pub fn active_mut(&mut self) -> Option<&mut T> {
        self.active.and_then(|index| self.tabs.get_mut(index))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.tabs.iter_mut()
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.tabs.get(index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.tabs.get_mut(index)
    }

    pub fn index_of(&self, key: &TabKey) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.is(key))
    }

    pub fn entry_for_path(&self, path: &Path) -> Option<&T> {
        self.index_of_path(path).and_then(|index| self.tabs.get(index))
    }

    pub fn index_of_path(&self, path: &Path) -> Option<usize> {
        self.index_of(&TabKey::Repository(path.to_path_buf()))
    }

    pub fn open(&mut self, entry: T) {
        let index = match self.index_of(&entry.key()) {
            Some(index) => index,
            None => {
                self.tabs.push(entry);
                self.tabs.len() - 1
            }
        };
        self.active = Some(index);
    }

    pub fn deactivate(&mut self) {
        self.active = None;
    }

    pub fn activate(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        self.active = Some(index);
        true
    }

    pub fn close(&mut self, index: usize) -> Option<T> {
        if index >= self.tabs.len() {
            return None;
        }
        let closed = self.tabs.remove(index);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(active) if index < active => Some(active - 1),
            Some(active) if index == active => Some(index.min(self.tabs.len() - 1)),
            other => other,
        };
        Some(closed)
    }

    pub fn move_active(&mut self, delta: isize) -> bool {
        let Some(from) = self.active else {
            return false;
        };
        let Some(to) = from.checked_add_signed(delta) else {
            return false;
        };
        self.move_tab(from, to)
    }

    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tabs.len() {
            return false;
        }
        let target = to.min(self.tabs.len() - 1);
        if target == from {
            return false;
        }
        let moved = self.tabs.remove(from);
        self.tabs.insert(target, moved);
        self.active = self.active.map(|active| {
            if active == from {
                target
            } else if from < active && active <= target {
                active - 1
            } else if target <= active && active < from {
                active + 1
            } else {
                active
            }
        });
        true
    }
}
