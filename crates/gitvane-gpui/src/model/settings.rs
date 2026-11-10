use std::path::{Path, PathBuf};

use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::settings_schema::{
    SETTING_DESCRIPTORS, SettingCategory, SettingDescriptor, SettingKind, SettingScope,
};
use shared_types::{AppSettings, RepositorySettings};
use store::SqlStore;
use workspace_runtime::settings_watch::{EffectiveSettings, effective};
use workspace_runtime::{operational_settings, repository_settings};

const STRUCTURAL_MERGE_KEY: &str = "structuralMergeEnabled";
const OS_SANDBOX_KEY: &str = "osSandboxAgentsEnabled";
const KEY_SEPARATOR: char = '.';
const POINTER_SEPARATOR: &str = "/";
const UNKNOWN_SETTING: &str = "no setting is described by this key";
const READ_ONLY_SETTING: &str = "this setting is edited in the settings file";
const WRONG_SCOPE: &str = "this setting does not belong to the selected scope";
const NO_REPOSITORY: &str = "no repository is selected for repository settings";
const MISSING_SLOT: &str = "the setting has no slot in the stored document";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    Toggle(bool),
    Choice(String),
    Number(u64),
    Text(String),
    Map(String),
    Unset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Global,
    Inherited,
    Overridden,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingRow {
    pub descriptor: &'static SettingDescriptor,
    pub value: SettingValue,
    pub origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingChange {
    Set(SettingValue),
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingEdit {
    pub key: &'static str,
    pub change: SettingChange,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsWrite {
    App(AppSettings),
    Repository(RepositorySettings),
}

impl SettingsWrite {
    pub fn apply(self, store: &SqlStore, common: Option<&Path>) -> Result<()> {
        match self {
            Self::App(settings) => operational_settings::save_app_settings(store, &settings),
            Self::Repository(settings) => {
                let common =
                    common.ok_or_else(|| Error::Validation { reason: NO_REPOSITORY.to_owned() })?;
                repository_settings::write(store, common, settings).map(drop)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsDocument {
    app: Value,
    repository: Value,
    effective_repository: Value,
}

fn json(value: &impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| Error::Validation { reason: error.to_string() })
}

fn lookup<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    key.split(KEY_SEPARATOR).try_fold(root, |node, part| node.get(part))
}

fn pointer(key: &str) -> String {
    format!("{POINTER_SEPARATOR}{}", key.replace(KEY_SEPARATOR, POINTER_SEPARATOR))
}

fn read_value(kind: SettingKind, value: Option<&Value>) -> SettingValue {
    let Some(value) = value else {
        return SettingValue::Unset;
    };
    match (kind, value) {
        (SettingKind::Toggle, Value::Bool(on)) => SettingValue::Toggle(*on),
        (SettingKind::Choice { .. }, Value::String(choice)) => SettingValue::Choice(choice.clone()),
        (SettingKind::Number { .. }, Value::Number(number)) => {
            number.as_u64().map_or(SettingValue::Unset, SettingValue::Number)
        }
        (SettingKind::Text, Value::String(text)) => SettingValue::Text(text.clone()),
        (SettingKind::Text, Value::Null) => SettingValue::Text(String::new()),
        (SettingKind::Map, other) => SettingValue::Map(other.to_string()),
        _ => SettingValue::Unset,
    }
}

fn written_value(existing: &Value, value: SettingValue) -> Result<Value> {
    match value {
        SettingValue::Toggle(on) => Ok(Value::Bool(on)),
        SettingValue::Choice(choice) => Ok(Value::String(choice)),
        SettingValue::Number(number) => Ok(Value::from(number)),
        SettingValue::Text(text) if text.is_empty() && existing.is_null() => Ok(Value::Null),
        SettingValue::Text(text) => Ok(Value::String(text)),
        SettingValue::Map(_) | SettingValue::Unset => {
            Err(Error::Validation { reason: READ_ONLY_SETTING.to_owned() })
        }
    }
}

pub fn stepped(value: u64, kind: SettingKind, up: bool) -> u64 {
    let SettingKind::Number { min, max, step, .. } = kind else {
        return value;
    };
    if up { value.saturating_add(step).min(max) } else { value.saturating_sub(step).max(min) }
}

impl SettingsDocument {
    pub fn new(
        effective: &EffectiveSettings,
        repository: Option<&RepositorySettings>,
    ) -> Result<Self> {
        let mut inherited = serde_json::Map::new();
        inherited
            .insert(STRUCTURAL_MERGE_KEY.to_owned(), Value::Bool(effective.structural_merge.value));
        inherited.insert(OS_SANDBOX_KEY.to_owned(), Value::Bool(effective.os_sandbox_agents.value));
        let overrides = match repository {
            Some(repository) => json(repository)?,
            None => json(&RepositorySettings::default())?,
        };
        Ok(Self {
            app: json(&effective.app)?,
            repository: overrides,
            effective_repository: Value::Object(inherited),
        })
    }

    pub fn load(store: &SqlStore, common: Option<&Path>) -> Result<Self> {
        let effective = effective(store, common)?;
        let repository =
            common.map(|common| repository_settings::read(store, common)).transpose()?;
        Self::new(&effective, repository.as_ref())
    }

    fn row(&self, descriptor: &'static SettingDescriptor) -> SettingRow {
        match descriptor.scope {
            SettingScope::Global => SettingRow {
                descriptor,
                value: read_value(descriptor.kind, lookup(&self.app, descriptor.key)),
                origin: Origin::Global,
            },
            SettingScope::Repository => {
                let overridden =
                    lookup(&self.repository, descriptor.key).filter(|value| !value.is_null());
                let (value, origin) = match overridden {
                    Some(value) => (Some(value), Origin::Overridden),
                    None => (lookup(&self.effective_repository, descriptor.key), Origin::Inherited),
                };
                SettingRow { descriptor, value: read_value(descriptor.kind, value), origin }
            }
        }
    }

    fn change(&self, scope: SettingScope, edit: SettingEdit) -> Result<SettingsWrite> {
        let descriptor = SETTING_DESCRIPTORS
            .iter()
            .find(|descriptor| descriptor.key == edit.key)
            .ok_or_else(|| Error::Validation { reason: UNKNOWN_SETTING.to_owned() })?;
        if descriptor.scope != scope {
            return Err(Error::Validation { reason: WRONG_SCOPE.to_owned() });
        }
        let mut document = match scope {
            SettingScope::Global => self.app.clone(),
            SettingScope::Repository => self.repository.clone(),
        };
        let slot = document
            .pointer_mut(&pointer(edit.key))
            .ok_or_else(|| Error::Validation { reason: MISSING_SLOT.to_owned() })?;
        *slot = match edit.change {
            SettingChange::Set(value) => written_value(slot, value)?,
            SettingChange::Reset => Value::Null,
        };
        let invalid = |error: serde_json::Error| Error::Validation { reason: error.to_string() };
        match scope {
            SettingScope::Global => {
                serde_json::from_value(document).map(SettingsWrite::App).map_err(invalid)
            }
            SettingScope::Repository => {
                serde_json::from_value(document).map(SettingsWrite::Repository).map_err(invalid)
            }
        }
    }
}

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
pub struct SettingsModel {
    scope: SettingScope,
    query: String,
    category: Option<SettingCategory>,
    state: SettingsState,
    target: RepositoryTarget,
}

fn matches(descriptor: &SettingDescriptor, query: &str) -> bool {
    let needle = query.to_lowercase();
    [descriptor.label, descriptor.key, descriptor.description]
        .iter()
        .any(|field| field.to_lowercase().contains(&needle))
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
        match &self.target {
            RepositoryTarget::Resolved(common) => Some(common),
            RepositoryTarget::None | RepositoryTarget::Unresolved(_) => None,
        }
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

    fn matching(&self) -> impl Iterator<Item = &'static SettingDescriptor> + '_ {
        SETTING_DESCRIPTORS
            .iter()
            .filter(|descriptor| descriptor.scope == self.scope)
            .filter(|descriptor| matches(descriptor, &self.query))
    }

    pub fn categories(&self) -> Vec<CategoryEntry> {
        let mut entries: Vec<CategoryEntry> = Vec::new();
        for descriptor in self.matching() {
            match entries.iter_mut().find(|entry| entry.category == descriptor.category) {
                Some(entry) => entry.count += 1,
                None => entries.push(CategoryEntry { category: descriptor.category, count: 1 }),
            }
        }
        entries
    }

    pub fn visible_category(&self) -> Option<SettingCategory> {
        let categories = self.categories();
        categories
            .iter()
            .find(|entry| Some(entry.category) == self.category)
            .or_else(|| categories.first())
            .map(|entry| entry.category)
    }

    pub fn rows(&self) -> Vec<SettingRow> {
        let SettingsState::Loaded(document) = &self.state else {
            return Vec::new();
        };
        let visible = self.visible_category();
        self.matching()
            .filter(|descriptor| Some(descriptor.category) == visible)
            .map(|descriptor| document.row(descriptor))
            .collect()
    }

    pub fn change(&self, edit: SettingEdit) -> Result<SettingsWrite> {
        match &self.state {
            SettingsState::Loaded(document) => document.change(self.scope, edit),
            SettingsState::Unavailable(reason) => Err(Error::Validation { reason: reason.clone() }),
        }
    }
}
