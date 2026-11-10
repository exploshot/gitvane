use std::path::{Path, PathBuf};

use shared_types::settings_schema::{
    SETTING_DESCRIPTORS, SettingCategory, SettingDescriptor, SettingScope,
};
use workspace_runtime::settings_document::{SettingRow, SettingsDocument};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellPage {
    Workspace,
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryTarget {
    None,
    Unresolved(String),
    Resolved(PathBuf),
}

impl RepositoryTarget {
    pub fn common(&self) -> Option<&Path> {
        match self {
            Self::Resolved(common) => Some(common),
            Self::None | Self::Unresolved(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsState {
    Loaded(SettingsDocument),
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryEntry {
    pub category: SettingCategory,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsPage<'a> {
    pub categories: Vec<CategoryEntry>,
    pub selected: Option<SettingCategory>,
    pub rows: Vec<&'a SettingRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsModel {
    scope: SettingScope,
    query: String,
    category: Option<SettingCategory>,
    state: SettingsState,
    target: RepositoryTarget,
}

fn matches(descriptor: &SettingDescriptor, needle: &str) -> bool {
    [descriptor.label, descriptor.key, descriptor.description]
        .iter()
        .any(|field| field.to_lowercase().contains(needle))
}

impl SettingsModel {
    pub fn new(state: SettingsState, target: RepositoryTarget) -> Self {
        Self { scope: SettingScope::Global, query: String::new(), category: None, state, target }
    }

    pub fn scope(&self) -> SettingScope {
        self.scope
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn state(&self) -> &SettingsState {
        &self.state
    }

    pub fn target(&self) -> &RepositoryTarget {
        &self.target
    }

    pub fn common(&self) -> Option<&Path> {
        self.target.common()
    }

    pub fn replace(&mut self, state: SettingsState, target: RepositoryTarget) {
        self.state = state;
        self.target = target;
    }

    pub fn reload(&mut self, state: SettingsState) {
        self.state = state;
    }

    pub fn set_scope(&mut self, scope: SettingScope) {
        self.scope = scope;
        self.category = None;
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    pub fn select(&mut self, category: SettingCategory) {
        self.category = Some(category);
    }

    pub fn row(&self, key: &str) -> Option<&SettingRow> {
        match &self.state {
            SettingsState::Loaded(document) => {
                document.rows(self.scope).find(|row| row.descriptor.key == key)
            }
            SettingsState::Unavailable(_) => None,
        }
    }

    pub fn page(&self) -> SettingsPage<'_> {
        let needle = self.query.to_lowercase();
        let matching: Vec<&'static SettingDescriptor> = SETTING_DESCRIPTORS
            .iter()
            .filter(|descriptor| descriptor.scope == self.scope && matches(descriptor, &needle))
            .collect();
        let mut categories: Vec<CategoryEntry> = Vec::new();
        for descriptor in &matching {
            match categories.iter_mut().find(|entry| entry.category == descriptor.category) {
                Some(entry) => entry.count += 1,
                None => categories.push(CategoryEntry { category: descriptor.category, count: 1 }),
            }
        }
        let selected = categories
            .iter()
            .find(|entry| Some(entry.category) == self.category)
            .or_else(|| categories.first())
            .map(|entry| entry.category);
        let rows = match &self.state {
            SettingsState::Loaded(document) => document
                .rows(self.scope)
                .filter(|row| {
                    Some(row.descriptor.category) == selected
                        && matching.iter().any(|descriptor| descriptor.key == row.descriptor.key)
                })
                .collect(),
            SettingsState::Unavailable(_) => Vec::new(),
        };
        SettingsPage { categories, selected, rows }
    }
}
