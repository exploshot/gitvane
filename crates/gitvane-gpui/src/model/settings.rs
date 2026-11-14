use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::copy;
use crate::model::ManagedPage;
use crate::theme::AppearanceDraft;
use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::AgentSettingsStatus;
use shared_types::agent_runtime::IsolationClass;
use shared_types::settings_schema::{
    SETTING_DESCRIPTORS, SettingCategory, SettingDescriptor, SettingScope,
};
use workspace_runtime::settings_document::{Origin, SettingDisplay, SettingRow, SettingsDocument};
use workspace_runtime::signing_rows::SigningRow;

pub const ACCENT_KEY: &str = "appearance.accent";
pub const FONT_SIZE_KEY: &str = "appearance.fontSizePx";
pub const SCALE_PERCENT_KEY: &str = "appearance.scalePercent";
const MICRO_VM_ONLY_KEYS: [&str; 4] = [
    "sandboxing.networkPolicy",
    "sandboxing.cpuCount",
    "sandboxing.memoryBytes",
    "sandboxing.outputBytes",
];
const SEARCH_FIELD_SEPARATOR: &str = "\n";

pub fn setting_enabled(key: &str, status: Option<&AgentSettingsStatus>) -> bool {
    !MICRO_VM_ONLY_KEYS.contains(&key)
        || status.is_some_and(|status| status.effective_backend == Some(IsolationClass::MicroVm))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellPage {
    Dashboard,
    Workspace,
    Agents,
    Settings,
    Review,
}

impl ShellPage {
    fn is_overlay(self) -> bool {
        matches!(self, Self::Settings | Self::Review)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellNavigation {
    page: ShellPage,
    previous: ShellPage,
}

impl ShellNavigation {
    pub fn new() -> Self {
        Self { page: ShellPage::Workspace, previous: ShellPage::Workspace }
    }

    pub fn page(&self) -> ShellPage {
        self.page
    }

    pub fn select(&mut self, page: ShellPage) {
        if page.is_overlay() && self.page != page {
            self.previous = self.page;
        }
        self.page = page;
    }

    pub fn reveal(&mut self, page: ShellPage) {
        if self.page.is_overlay() {
            self.previous = page;
        } else {
            self.page = page;
        }
    }

    pub fn close_overlay(&mut self) {
        self.page = self.previous;
    }
}

impl Default for ShellNavigation {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsDestination {
    Repository,
    Category(SettingCategory),
    Managed(ManagedPage),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryTarget {
    None,
    Unresolved,
    Resolved(PathBuf),
}

impl RepositoryTarget {
    pub fn common(&self) -> Option<&Path> {
        match self {
            Self::Resolved(common) => Some(common),
            Self::None | Self::Unresolved => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsState {
    Loaded(SettingsDocument),
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsGroup {
    Application,
    Git,
    Connections,
    Orchestration,
    System,
}

impl SettingsGroup {
    pub const ALL: [Self; 5] =
        [Self::Application, Self::Git, Self::Connections, Self::Orchestration, Self::System];

    pub const fn of_category(category: SettingCategory) -> Self {
        match category {
            SettingCategory::General | SettingCategory::Appearance | SettingCategory::Keyboard => {
                Self::Application
            }
            SettingCategory::Git
            | SettingCategory::PullRequests
            | SettingCategory::Review
            | SettingCategory::Dependencies
            | SettingCategory::Worktrees => Self::Git,
            SettingCategory::Agents | SettingCategory::Sandboxing => Self::Orchestration,
            SettingCategory::Performance => Self::System,
        }
    }

    pub const fn of_page(page: ManagedPage) -> Self {
        match page {
            ManagedPage::EngineRemotes => Self::Git,
            ManagedPage::GitAccounts => Self::Connections,
            ManagedPage::ModelProviders | ManagedPage::GuestImage | ManagedPage::UserLayers => {
                Self::Orchestration
            }
            ManagedPage::About => Self::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryEntry {
    pub category: SettingCategory,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsPage<'a> {
    pub categories: Vec<CategoryEntry>,
    pub pages: Vec<ManagedPage>,
    pub selected: Option<SettingCategory>,
    pub rows: Vec<&'a SettingRow>,
    pub signing: Vec<&'a SigningRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsModel {
    scope: SettingScope,
    query: String,
    category: Option<SettingCategory>,
    matching: Vec<&'static SettingDescriptor>,
    state: SettingsState,
    target: RepositoryTarget,
    signing: Vec<SigningRow>,
}

static SEARCH_TEXT: OnceLock<Vec<String>> = OnceLock::new();

fn search_text() -> &'static [String] {
    SEARCH_TEXT.get_or_init(|| {
        SETTING_DESCRIPTORS
            .iter()
            .map(|descriptor| {
                [
                    descriptor.label,
                    descriptor.key,
                    descriptor.description,
                    copy::category_label(descriptor.category),
                ]
                .join(SEARCH_FIELD_SEPARATOR)
                .to_lowercase()
            })
            .collect()
    })
}

fn matching_descriptors(scope: SettingScope, query: &str) -> Vec<&'static SettingDescriptor> {
    let needle = query.to_lowercase();
    SETTING_DESCRIPTORS
        .iter()
        .zip(search_text())
        .filter(|(descriptor, text)| descriptor.scope == scope && text.contains(&needle))
        .map(|(descriptor, _)| descriptor)
        .collect()
}

fn signing_matches(row: &SigningRow, needle: &str) -> bool {
    let key = row.key.config_key();
    [copy::signing_label(row.key), copy::signing_description(row.key), key]
        .join(SEARCH_FIELD_SEPARATOR)
        .to_lowercase()
        .contains(needle)
}

impl SettingsModel {
    pub fn new(state: SettingsState, target: RepositoryTarget) -> Self {
        Self {
            scope: SettingScope::Global,
            query: String::new(),
            category: None,
            matching: matching_descriptors(SettingScope::Global, ""),
            state,
            target,
            signing: Vec::new(),
        }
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
        self.matching = matching_descriptors(scope, &self.query);
    }

    pub fn set_query(&mut self, query: String) {
        self.matching = matching_descriptors(self.scope, &query);
        self.query = query;
    }

    pub fn select(&mut self, category: SettingCategory) {
        self.category = Some(category);
    }

    pub fn set_signing(&mut self, signing: Vec<SigningRow>) {
        self.signing = signing;
    }

    pub fn signing(&self) -> &[SigningRow] {
        &self.signing
    }

    pub fn display(&self, key: &str) -> Option<&SettingDisplay> {
        let signing = self.signing.iter().find(|row| row.key.config_key() == key);
        match signing {
            Some(row) => Some(&row.display),
            None => self.row(key).map(|row| &row.display),
        }
    }

    pub fn appearance_draft(
        &self,
        key: &'static str,
        text: &str,
    ) -> Result<Option<AppearanceDraft>> {
        let Some(SettingDisplay::Number { bounds, .. }) = self.display(key) else {
            return Ok(None);
        };
        let reject = |reason| Error::SettingsEdit { key, reason };
        let value = bounds.parse(text).map_err(reject)?;
        let out_of_range = |_| reject(SettingsEditRejection::StoredNumberInvalid);
        match key {
            FONT_SIZE_KEY => u8::try_from(value)
                .map(|px| Some(AppearanceDraft::FontSize(px)))
                .map_err(out_of_range),
            SCALE_PERCENT_KEY => u16::try_from(value)
                .map(|percent| Some(AppearanceDraft::ScalePercent(percent)))
                .map_err(out_of_range),
            _ => Ok(None),
        }
    }

    pub fn row(&self, key: &str) -> Option<&SettingRow> {
        match &self.state {
            SettingsState::Loaded(document) => {
                document.rows(self.scope).find(|row| row.descriptor.key == key)
            }
            SettingsState::Unavailable => None,
        }
    }

    pub fn overridden_keys(&self) -> Vec<&'static str> {
        match &self.state {
            SettingsState::Loaded(document) => document
                .rows(SettingScope::Repository)
                .filter(|row| row.origin == Origin::Overridden)
                .map(|row| row.descriptor.key)
                .collect(),
            SettingsState::Unavailable => Vec::new(),
        }
    }

    pub fn global_rows(&self, category: SettingCategory) -> impl Iterator<Item = &SettingRow> {
        match &self.state {
            SettingsState::Loaded(document) => Some(document),
            SettingsState::Unavailable => None,
        }
        .into_iter()
        .flat_map(|document| document.rows(SettingScope::Global))
        .filter(move |row| row.descriptor.category == category)
    }

    pub fn bindings(&self) -> Result<(&'static str, BTreeMap<String, String>)> {
        let missing = Error::SettingsEdit {
            key: copy::SETTINGS_BINDINGS_SUBJECT,
            reason: SettingsEditRejection::StoredValueMissing,
        };
        match &self.state {
            SettingsState::Loaded(document) => document
                .rows(SettingScope::Global)
                .find_map(|row| match &row.display {
                    SettingDisplay::Bindings(bindings) => {
                        Some((row.descriptor.key, bindings.clone()))
                    }
                    _ => None,
                })
                .ok_or(missing),
            SettingsState::Unavailable => Err(missing),
        }
    }

    pub fn page(&self) -> SettingsPage<'_> {
        let matching = &self.matching;
        let mut categories: Vec<CategoryEntry> = Vec::new();
        for descriptor in matching {
            match categories.iter_mut().find(|entry| entry.category == descriptor.category) {
                Some(entry) => entry.count += 1,
                None => categories.push(CategoryEntry { category: descriptor.category, count: 1 }),
            }
        }
        let needle = self.query.to_lowercase();
        let signing: Vec<&SigningRow> = match self.scope {
            SettingScope::Global => {
                self.signing.iter().filter(|row| signing_matches(row, &needle)).collect()
            }
            SettingScope::Repository => Vec::new(),
        };
        if !signing.is_empty() {
            match categories.iter_mut().find(|entry| entry.category == SettingCategory::Git) {
                Some(entry) => entry.count += signing.len(),
                None => categories
                    .push(CategoryEntry { category: SettingCategory::Git, count: signing.len() }),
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
            SettingsState::Unavailable => Vec::new(),
        };
        let signing = if selected == Some(SettingCategory::Git) { signing } else { Vec::new() };
        let pages = ManagedPage::ALL
            .into_iter()
            .filter(|page| copy::page_label(*page).to_lowercase().contains(&needle))
            .collect();
        SettingsPage { categories, pages, selected, rows, signing }
    }
}
