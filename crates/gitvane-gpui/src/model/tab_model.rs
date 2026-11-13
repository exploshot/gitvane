use std::path::{Path, PathBuf};

pub trait TabEntry {
    fn path(&self) -> &Path;
}

impl TabEntry for PathBuf {
    fn path(&self) -> &Path {
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabOpened {
    Added(usize),
    Activated(usize),
}

impl TabOpened {
    pub fn index(self) -> usize {
        match self {
            Self::Added(index) | Self::Activated(index) => index,
        }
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

    pub fn get(&self, index: usize) -> Option<&T> {
        self.tabs.get(index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.tabs.get_mut(index)
    }

    pub fn index_of(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.path() == path)
    }

    pub fn open(&mut self, entry: T) -> TabOpened {
        if let Some(index) = self.index_of(entry.path()) {
            self.active = Some(index);
            return TabOpened::Activated(index);
        }
        self.tabs.push(entry);
        let index = self.tabs.len() - 1;
        self.active = Some(index);
        TabOpened::Added(index)
    }

    pub fn activate(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        self.active = Some(index);
        true
    }

    pub fn activate_path(&mut self, path: &Path) -> bool {
        match self.index_of(path) {
            Some(index) => self.activate(index),
            None => false,
        }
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
