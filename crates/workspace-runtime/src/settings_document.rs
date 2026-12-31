use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::durable::{check_keyboard_bindings, check_syntax_colors};
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{
    NumberUnit, SETTING_DESCRIPTORS, SettingDescriptor, SettingKind, SettingScope,
};
use shared_types::{
    AppSettings, Ecosystem, REVIEW_RELATION_KINDS, RepositorySettings, ReviewDerivationRule,
    ReviewOrderRules,
};
use store::SqlStore;

use crate::settings_watch::{EffectiveSettings, effective};
use crate::{operational_settings, repository_settings};

const KEY_SEPARATOR: char = '.';
const POINTER_SEPARATOR: &str = "/";
const DERIVATION_ARROW: &str = "=>";
const DERIVATIONS_POINTER: &str = "/global/derivations";
const AGENTS_POINTER: &str = "/agents";
const GENERAL_POINTER: &str = "/general";
const LANGUAGE_FIELD: &str = "language";
const ASK_BEFORE_PASTE_FIELD: &str = "askBeforeMultilinePaste";
const APPEARANCE_POINTER: &str = "/appearance";
const MARK_AGENT_COMMITS_FIELD: &str = "markAgentCommits";
const CONTINUE_WITH_OTHER_ACCOUNT_FIELD: &str = "continueWithOtherAccountAtLimit";
const ANTIGRAVITY_MODEL_FIELD: &str = "antigravityModel";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    Toggle(bool),
    Choice(SettingChoice),
    Number(u64),
    Text(String),
    Bindings(BTreeMap<String, String>),
    SyntaxColors(BTreeMap<String, String>),
    Ecosystems(Vec<Ecosystem>),
    Derivations(Vec<ReviewDerivationRule>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingChange {
    Set(SettingValue),
    Ecosystems(ListEdit<Ecosystem>),
    Derivations(ListEdit<ReviewDerivationRule>),
    Binding(BindingEdit),
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingEdit {
    pub id: &'static str,
    pub chord: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListEdit<T> {
    Toggle(T),
    Append(T),
    Remove(usize),
    Swap(usize, usize),
}

impl<T: Clone + PartialEq> ListEdit<T> {
    fn apply(&self, key: &'static str, items: Vec<T>) -> Result<Vec<T>> {
        let mut next = items;
        match self {
            Self::Toggle(item) => match next.iter().position(|other| other == item) {
                Some(index) => drop(next.remove(index)),
                None => next.push(item.clone()),
            },
            Self::Append(item) => next.push(item.clone()),
            Self::Remove(index) if *index < next.len() => drop(next.remove(*index)),
            Self::Swap(first, second) if *first < next.len() && *second < next.len() => {
                next.swap(*first, *second)
            }
            Self::Remove(_) | Self::Swap(..) => {
                return Err(refusal(key, SettingsEditRejection::MissingSlot));
            }
        }
        Ok(next)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingEdit {
    pub key: &'static str,
    pub change: SettingChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberBounds {
    pub min: u64,
    pub max: u64,
    pub step: u64,
    pub unit: NumberUnit,
    pub default: u64,
}

impl NumberBounds {
    pub fn stepped(&self, value: u64, up: bool) -> u64 {
        if up {
            value.saturating_add(self.step).min(self.max)
        } else {
            value.saturating_sub(self.step).max(self.min)
        }
    }

    pub fn parse(&self, text: &str) -> std::result::Result<u64, SettingsEditRejection> {
        let value = self.unit.parse(text)?;
        (self.min..=self.max)
            .contains(&value)
            .then_some(value)
            .ok_or(SettingsEditRejection::NumberOutOfRange)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingDisplay {
    Toggle(bool),
    UnsetToggle,
    Choice { options: &'static [SettingChoice], current: SettingChoice },
    Number { value: u64, bounds: NumberBounds },
    Text(String),
    UnsetText,
    Bindings(BTreeMap<String, String>),
    SyntaxColors(BTreeMap<String, String>),
    Ecosystems(Vec<Ecosystem>),
    Derivations(Vec<ReviewDerivationRule>),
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
    pub display: SettingDisplay,
    pub origin: Origin,
    pub modified: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsWrite {
    App(Box<AppSettings>),
    Repository { common: PathBuf, settings: RepositorySettings },
}

impl SettingsWrite {
    pub fn apply(self, store: &SqlStore) -> Result<()> {
        match self {
            Self::App(settings) => operational_settings::save_app_settings(store, &settings),
            Self::Repository { common, settings } => {
                repository_settings::update(store, &common, |current| {
                    *current = settings;
                    Ok(())
                })
                .map(drop)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsDocument {
    app: Value,
    repository: Value,
    common: Option<PathBuf>,
    rows: Vec<SettingRow>,
}

fn json(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| Error::Validation { reason: error.to_string() })
}

fn filled(
    document: &mut Value,
    id: SettingId,
    pointer: &str,
    field: &str,
    default: Value,
) -> Result<()> {
    document
        .pointer_mut(pointer)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| refusal(id.key(), SettingsEditRejection::MissingSlot))?
        .entry(field)
        .or_insert(default);
    Ok(())
}

fn app_json(settings: &AppSettings) -> Result<Value> {
    let mut document = json(settings)?;
    let language = Value::from(SettingChoice::System.value());
    for (id, pointer, field, default) in [
        (SettingId::Language, GENERAL_POINTER, LANGUAGE_FIELD, language),
        (
            SettingId::AskBeforeMultilinePaste,
            GENERAL_POINTER,
            ASK_BEFORE_PASTE_FIELD,
            Value::Bool(true),
        ),
        (SettingId::AntigravityModel, AGENTS_POINTER, ANTIGRAVITY_MODEL_FIELD, Value::Null),
        (
            SettingId::MarkAgentCommits,
            APPEARANCE_POINTER,
            MARK_AGENT_COMMITS_FIELD,
            Value::Bool(false),
        ),
        (
            SettingId::ContinueWithOtherAccountAtLimit,
            AGENTS_POINTER,
            CONTINUE_WITH_OTHER_ACCOUNT_FIELD,
            Value::Bool(false),
        ),
    ] {
        filled(&mut document, id, pointer, field, default)?;
    }
    Ok(document)
}

fn invalid(error: serde_json::Error) -> Error {
    Error::Validation { reason: error.to_string() }
}

fn refusal(key: &'static str, reason: SettingsEditRejection) -> Error {
    Error::SettingsEdit { key, reason }
}

pub fn parse_derivation(
    text: &str,
) -> std::result::Result<ReviewDerivationRule, SettingsEditRejection> {
    let rejected = SettingsEditRejection::DerivationNotParsable;
    let (head, derived) = text.split_once(DERIVATION_ARROW).ok_or(rejected)?;
    let (kind, source) = head.trim().split_once(char::is_whitespace).ok_or(rejected)?;
    let (source, derived) = (source.trim(), derived.trim());
    if derived.is_empty() || derived.contains(DERIVATION_ARROW) {
        return Err(rejected);
    }
    let kind = REVIEW_RELATION_KINDS
        .into_iter()
        .find(|candidate| candidate.name() == kind)
        .ok_or(rejected)?;
    Ok(ReviewDerivationRule {
        kind,
        source_glob: source.to_owned(),
        derived_glob: derived.to_owned(),
    })
}

fn stored<T: serde::de::DeserializeOwned>(key: &'static str, value: &Value) -> Result<T> {
    serde_json::from_value(value.clone())
        .map_err(|_| refusal(key, SettingsEditRejection::StoredValueMismatch))
}

fn lookup<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    key.split(KEY_SEPARATOR).try_fold(root, |node, part| node.get(part))
}

fn pointer(key: &str) -> String {
    format!("{POINTER_SEPARATOR}{}", key.replace(KEY_SEPARATOR, POINTER_SEPARATOR))
}

fn default_of(seed: &Value, key: &'static str) -> Result<u64> {
    lookup(seed, key)
        .and_then(Value::as_u64)
        .ok_or_else(|| refusal(key, SettingsEditRejection::StoredNumberInvalid))
}

fn display(
    descriptor: &SettingDescriptor,
    value: Option<&Value>,
    seed: &Value,
) -> Result<SettingDisplay> {
    let key = descriptor.id.key();
    match (descriptor.kind, value) {
        (SettingKind::Toggle | SettingKind::RepositoryToggle { .. }, Some(Value::Bool(on))) => {
            Ok(SettingDisplay::Toggle(*on))
        }
        (SettingKind::Toggle | SettingKind::RepositoryToggle { .. }, None) => {
            Ok(SettingDisplay::UnsetToggle)
        }
        (SettingKind::Choice { options }, Some(Value::String(stored))) => options
            .iter()
            .copied()
            .find(|choice| choice.value() == stored)
            .map(|current| SettingDisplay::Choice { options, current })
            .ok_or_else(|| refusal(key, SettingsEditRejection::StoredValueMismatch)),
        (SettingKind::Number { min, max, step, unit }, Some(Value::Number(number))) => number
            .as_u64()
            .ok_or_else(|| refusal(key, SettingsEditRejection::StoredNumberInvalid))
            .and_then(|value| {
                Ok(SettingDisplay::Number {
                    value,
                    bounds: NumberBounds { min, max, step, unit, default: default_of(seed, key)? },
                })
            }),
        (SettingKind::Text, Some(Value::String(text))) => Ok(SettingDisplay::Text(text.clone())),
        (SettingKind::Text, Some(Value::Null)) => Ok(SettingDisplay::Text(String::new())),
        (SettingKind::Bindings, Some(value)) => stored(key, value).map(SettingDisplay::Bindings),
        (SettingKind::SyntaxColors, Some(value)) => {
            stored(key, value).map(SettingDisplay::SyntaxColors)
        }
        (SettingKind::Ecosystems, Some(value)) => {
            stored(key, value).map(SettingDisplay::Ecosystems)
        }
        (SettingKind::ReviewOrder, Some(value)) => stored::<ReviewOrderRules>(key, value)
            .map(|rules| SettingDisplay::Derivations(rules.global.derivations)),
        (_, None) => Err(refusal(key, SettingsEditRejection::StoredValueMissing)),
        _ => Err(refusal(key, SettingsEditRejection::StoredValueMismatch)),
    }
}

fn written_value(
    descriptor: &SettingDescriptor,
    existing: &Value,
    value: SettingValue,
) -> Result<Value> {
    let key = descriptor.id.key();
    match (descriptor.kind, value) {
        (SettingKind::Bindings, SettingValue::Bindings(bindings)) => {
            check_keyboard_bindings(&bindings).map_err(|reason| refusal(key, reason))?;
            json(&bindings)
        }
        (SettingKind::SyntaxColors, SettingValue::SyntaxColors(colors)) => {
            check_syntax_colors(&colors).map_err(|reason| refusal(key, reason))?;
            json(&colors)
        }
        (SettingKind::Ecosystems, SettingValue::Ecosystems(ecosystems)) => {
            json(&ecosystems.into_iter().collect::<BTreeSet<_>>())
        }
        (SettingKind::ReviewOrder, SettingValue::Derivations(derivations)) => {
            let mut rules = existing.clone();
            let slot = rules
                .pointer_mut(DERIVATIONS_POINTER)
                .ok_or_else(|| refusal(key, SettingsEditRejection::MissingSlot))?;
            *slot = json(&derivations)?;
            Ok(rules)
        }
        (SettingKind::Toggle | SettingKind::RepositoryToggle { .. }, SettingValue::Toggle(on)) => {
            Ok(Value::Bool(on))
        }
        (SettingKind::Choice { options }, SettingValue::Choice(choice))
            if options.contains(&choice) =>
        {
            Ok(Value::String(choice.value().to_owned()))
        }
        (SettingKind::Number { .. }, SettingValue::Number(number)) => Ok(Value::from(number)),
        (SettingKind::Text, SettingValue::Text(text)) if text.is_empty() && existing.is_null() => {
            Ok(Value::Null)
        }
        (SettingKind::Text, SettingValue::Text(text))
            if descriptor.id == SettingId::MicrovmScratchRoot && text.trim().is_empty() =>
        {
            Ok(Value::Null)
        }
        (SettingKind::Text, SettingValue::Text(text)) => Ok(Value::String(text)),
        _ => Err(refusal(key, SettingsEditRejection::ValueKindMismatch)),
    }
}

fn inherited_toggle(effective: &EffectiveSettings, id: SettingId) -> Option<bool> {
    match id {
        SettingId::StructuralMerge => Some(effective.structural_merge.value),
        _ => None,
    }
}

fn build_row(
    descriptor: &'static SettingDescriptor,
    app: &Value,
    repository: &Value,
    effective: &EffectiveSettings,
    seed: &Value,
) -> Result<SettingRow> {
    let key = descriptor.id.key();
    let overridden = lookup(repository, key).filter(|value| !value.is_null());
    let inherited = inherited_toggle(effective, descriptor.id).map(Value::Bool);
    let (value, origin) = match (descriptor.scope, overridden) {
        (SettingScope::Global, _) => (lookup(app, key), Origin::Global),
        (SettingScope::Repository, Some(value)) => (Some(value), Origin::Overridden),
        (SettingScope::Repository, None) => (inherited.as_ref(), Origin::Inherited),
    };
    let modified = match descriptor.scope {
        SettingScope::Global => value != lookup(seed, key),
        SettingScope::Repository => origin == Origin::Overridden,
    };
    Ok(SettingRow { descriptor, display: display(descriptor, value, seed)?, origin, modified })
}

impl SettingsDocument {
    pub fn app_settings(&self) -> Result<AppSettings> {
        serde_json::from_value(self.app.clone()).map_err(invalid)
    }

    pub fn new(
        effective: &EffectiveSettings,
        repository: Option<(&Path, &RepositorySettings)>,
    ) -> Result<Self> {
        let app = app_json(&effective.app)?;
        let (common, overrides) = match repository {
            Some((common, settings)) => (Some(common.to_path_buf()), json(settings)?),
            None => (None, json(&RepositorySettings::default())?),
        };
        let seed = app_json(&AppSettings::default())?;
        let rows = SETTING_DESCRIPTORS
            .iter()
            .map(|descriptor| build_row(descriptor, &app, &overrides, effective, &seed))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { app, repository: overrides, common, rows })
    }

    pub fn load(store: &SqlStore, common: Option<&Path>) -> Result<Self> {
        let effective = effective(store, common)?;
        let repository = match common {
            Some(common) => Some((common, repository_settings::read(store, common)?)),
            None => None,
        };
        Self::new(&effective, repository.as_ref().map(|(common, settings)| (*common, settings)))
    }

    pub fn rows(&self, scope: SettingScope) -> impl Iterator<Item = &SettingRow> {
        self.rows.iter().filter(move |row| row.descriptor.scope == scope)
    }

    fn absorb(&mut self, write: &SettingsWrite) -> Result<()> {
        match write {
            SettingsWrite::App(settings) => self.app = app_json(settings)?,
            SettingsWrite::Repository { settings, .. } => self.repository = json(settings)?,
        }
        Ok(())
    }

    pub fn change(&self, scope: SettingScope, edit: SettingEdit) -> Result<SettingsWrite> {
        let key = edit.key;
        let descriptor = SETTING_DESCRIPTORS
            .iter()
            .find(|descriptor| descriptor.id.key() == key)
            .ok_or_else(|| refusal(key, SettingsEditRejection::UnknownKey))?;
        if descriptor.scope != scope {
            return Err(refusal(key, SettingsEditRejection::WrongScope));
        }
        let mut document = match scope {
            SettingScope::Global => self.app.clone(),
            SettingScope::Repository => self.repository.clone(),
        };
        let slot = document
            .pointer_mut(&pointer(key))
            .ok_or_else(|| refusal(key, SettingsEditRejection::MissingSlot))?;
        *slot = match (edit.change, scope) {
            (SettingChange::Set(value), _) => written_value(descriptor, slot, value)?,
            (SettingChange::Ecosystems(list), _) => {
                let current = list.apply(key, stored(key, slot)?)?;
                written_value(descriptor, slot, SettingValue::Ecosystems(current))?
            }
            (SettingChange::Derivations(list), _) => {
                let current =
                    list.apply(key, stored::<ReviewOrderRules>(key, slot)?.global.derivations)?;
                written_value(descriptor, slot, SettingValue::Derivations(current))?
            }
            (SettingChange::Binding(edit), _) => {
                let mut bindings = stored::<BTreeMap<String, String>>(key, slot)?;
                match edit.chord {
                    Some(chord) => drop(bindings.insert(edit.id.to_owned(), chord)),
                    None => drop(bindings.remove(edit.id)),
                }
                written_value(descriptor, slot, SettingValue::Bindings(bindings))?
            }
            (SettingChange::Reset, SettingScope::Repository) => Value::Null,
            (SettingChange::Reset, SettingScope::Global) => {
                let seed = app_json(&AppSettings::default())?;
                lookup(&seed, key)
                    .cloned()
                    .ok_or_else(|| refusal(key, SettingsEditRejection::MissingSlot))?
            }
        };
        match scope {
            SettingScope::Global => {
                serde_json::from_value(document).map(|app| SettingsWrite::App(Box::new(app)))
            }
            SettingScope::Repository => {
                let common = self
                    .common
                    .clone()
                    .ok_or_else(|| refusal(key, SettingsEditRejection::NoRepository))?;
                serde_json::from_value(document)
                    .map(|settings| SettingsWrite::Repository { common, settings })
            }
        }
        .map_err(invalid)
    }
}

pub fn save_edits(
    store: &SqlStore,
    common: Option<&Path>,
    scope: SettingScope,
    edits: Vec<SettingEdit>,
) -> Result<()> {
    let mut document = SettingsDocument::load(store, common)?;
    let mut pending = None;
    for edit in edits {
        let write = document.change(scope, edit)?;
        document.absorb(&write)?;
        pending = Some(write);
    }
    pending.map(|write| write.apply(store)).transpose().map(drop)
}
