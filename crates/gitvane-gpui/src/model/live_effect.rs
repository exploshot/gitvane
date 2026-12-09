use std::path::Path;

use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::AgentSettingsStatus;
use shared_types::agent_runtime::IsolationClass;
use shared_types::settings_schema::{NumberUnit, SettingCategory, SettingScope};
use workspace_runtime::settings_document::{NumberBounds, SettingDisplay};
use workspace_runtime::signing_rows::SigningKey;

use crate::copy;
use crate::element_ids::{MODEL_CAPACITY_ID, MODEL_COOLING_CAPACITY_ID};
use crate::model::engine::{BRANCH_ROW_ID, REPOSITORY_ROW_ID};
use crate::model::{
    ManagedDetail, ManagedPage, ManagedRow, ManagedState, SettingsModel, SettingsState,
};

const RESTORE_SESSION_KEY: &str = "general.restoreSessionOnLaunch";
const STORAGE_ROW_TITLES: [&str; 4] = [
    copy::STORAGE_GRAPH_ROWS,
    copy::STORAGE_VIEW_ROWS,
    copy::STORAGE_SETTINGS_ROWS,
    copy::STORAGE_SESSION_ROWS,
];

type EffectDescriber = fn(&str) -> Option<&'static str>;

const APPEARANCE_EFFECTS: [(&str, EffectDescriber); 2] =
    [("appearance.density", copy::effect_density), ("appearance.theme", copy::effect_theme)];
const WORKTREE_FALLBACKS: [(&str, &str); 2] = [
    ("worktrees.defaultParentTemplate", copy::EFFECT_WORKTREE_PARENT_DEFAULT),
    ("worktrees.branchPrefix", copy::EFFECT_WORKTREE_PREFIX_NONE),
];

const GENERIC_CATEGORIES: [SettingCategory; 7] = [
    SettingCategory::General,
    SettingCategory::Appearance,
    SettingCategory::Performance,
    SettingCategory::Agents,
    SettingCategory::Sandboxing,
    SettingCategory::Worktrees,
    SettingCategory::Git,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedSession {
    Absent,
    Tabs(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectCard {
    pub heading: &'static str,
    pub lines: Vec<String>,
}

pub struct EffectInputs<'a> {
    pub model: &'a SettingsModel,
    pub selected: Option<SettingCategory>,
    pub managed: Option<(ManagedPage, &'a ManagedState)>,
    pub agent_status: Option<&'a AgentSettingsStatus>,
    pub repository: Option<&'a Path>,
    pub shortcuts: usize,
    pub saved_tabs: Option<SavedSession>,
}

fn missing(key: &'static str) -> Error {
    Error::SettingsEdit { key, reason: SettingsEditRejection::StoredValueMissing }
}

fn row_detail<'a>(rows: &'a [ManagedRow], id: &'static str) -> Result<&'a ManagedDetail> {
    rows.iter().find(|row| row.id == id).map(|row| &row.detail).ok_or(missing(id))
}

fn row_text(rows: &[ManagedRow], id: &'static str) -> Result<String> {
    match row_detail(rows, id)? {
        ManagedDetail::Text(text) => Ok(text.clone()),
        ManagedDetail::Unset => Err(mismatch(id)),
    }
}

fn row_line(rows: &[ManagedRow], id: &'static str) -> Result<String> {
    row_text(rows, id).map(|text| copy::effect_line(id, &text))
}

fn mismatch(key: &'static str) -> Error {
    Error::SettingsEdit { key, reason: SettingsEditRejection::ValueKindMismatch }
}

fn display_text(key: &'static str, display: &SettingDisplay) -> Result<String> {
    match display {
        SettingDisplay::Toggle(true) => Ok(copy::EFFECT_ENABLED.to_owned()),
        SettingDisplay::Toggle(false) => Ok(copy::EFFECT_DISABLED.to_owned()),
        SettingDisplay::Choice { current, .. } => {
            copy::setting_option_label(key, current).map(str::to_owned).ok_or(mismatch(key))
        }
        SettingDisplay::Number { value, bounds } => Ok(copy::number_value(bounds.unit, *value)),
        SettingDisplay::Text(text) => Ok(text.clone()),
        SettingDisplay::UnsetText => Ok(copy::VALUE_UNSET.to_owned()),
        _ => Err(mismatch(key)),
    }
}

fn is_blank(display: &SettingDisplay) -> bool {
    match display {
        SettingDisplay::UnsetToggle | SettingDisplay::UnsetText => true,
        SettingDisplay::Text(text) => text.is_empty(),
        _ => false,
    }
}

fn category_lines(model: &SettingsModel, category: SettingCategory) -> Result<Vec<String>> {
    model
        .scope_rows(category)
        .filter(|row| !is_blank(&row.display))
        .map(|row| {
            let key = row.descriptor.key;
            let label = copy::setting_label(key).ok_or(mismatch(key))?;
            display_text(key, &row.display).map(|text| match row.display {
                SettingDisplay::Number {
                    bounds: NumberBounds { unit: NumberUnit::Count(unit), .. },
                    ..
                } if unit == label => text,
                _ => copy::effect_line(label, &text),
            })
        })
        .collect()
}

fn appearance_lines(model: &SettingsModel) -> Result<Vec<String>> {
    let mut lines = category_lines(model, SettingCategory::Appearance)?;
    for (key, describe) in APPEARANCE_EFFECTS {
        match model.display(key).ok_or(missing(key))? {
            SettingDisplay::Choice { current, .. } => {
                lines.push(describe(current).ok_or(mismatch(key))?.to_owned());
            }
            _ => return Err(mismatch(key)),
        }
    }
    Ok(lines)
}

fn worktree_lines(model: &SettingsModel) -> Result<Vec<String>> {
    let mut lines = category_lines(model, SettingCategory::Worktrees)?;
    for row in model.scope_rows(SettingCategory::Worktrees) {
        if !is_blank(&row.display) {
            continue;
        }
        if let Some((_, fallback)) =
            WORKTREE_FALLBACKS.iter().find(|(key, _)| *key == row.descriptor.key)
        {
            let key = row.descriptor.key;
            let label = copy::setting_label(key).ok_or(mismatch(key))?;
            lines.push(copy::effect_line(label, fallback));
        }
    }
    Ok(lines)
}

fn session_effect(inputs: &EffectInputs<'_>) -> Result<Option<String>> {
    let restore = inputs.model.display(RESTORE_SESSION_KEY).ok_or(missing(RESTORE_SESSION_KEY))?;
    match (restore, inputs.saved_tabs) {
        (SettingDisplay::Toggle(false), _) => Ok(Some(copy::EFFECT_SESSION_OFF.to_owned())),
        (SettingDisplay::Toggle(true), Some(session)) => {
            Ok(Some(copy::effect_session_tabs(session)))
        }
        (SettingDisplay::Toggle(true), None) => Ok(None),
        _ => Err(mismatch(RESTORE_SESSION_KEY)),
    }
}

fn signing_lines(model: &SettingsModel) -> Result<Vec<String>> {
    [SigningKey::Format, SigningKey::CommitSign]
        .into_iter()
        .map(|key| {
            let config_key = key.config_key();
            let row =
                model.signing().iter().find(|row| row.key == key).ok_or(Error::SettingsEdit {
                    key: config_key,
                    reason: SettingsEditRejection::StoredValueMissing,
                })?;
            display_text(config_key, &row.display)
                .map(|text| copy::effect_line(copy::signing_label(key), &text))
        })
        .collect()
}

fn sandbox_lines(inputs: &EffectInputs<'_>) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    if let Some(status) = inputs.agent_status {
        let backend =
            copy::agent_backend_detail(status.effective_backend, status.fallback_reason.as_ref());
        lines.push(copy::effect_line(copy::EFFECT_BACKEND, &backend));
        if status.effective_backend == Some(IsolationClass::OsSandbox) {
            lines.push(copy::effect_line(copy::EFFECT_NETWORK, copy::EFFECT_NETWORK_OFF));
        }
    }
    lines.extend(category_lines(inputs.model, SettingCategory::Sandboxing)?);
    Ok(lines)
}

fn category_card(inputs: &EffectInputs<'_>, category: SettingCategory) -> Result<EffectCard> {
    let lines = match category {
        SettingCategory::Sandboxing => sandbox_lines(inputs)?,
        SettingCategory::General => {
            let mut lines = category_lines(inputs.model, category)?;
            lines.extend(session_effect(inputs)?);
            lines
        }
        SettingCategory::Appearance => appearance_lines(inputs.model)?,
        SettingCategory::Worktrees => worktree_lines(inputs.model)?,
        _ => category_lines(inputs.model, category)?,
    };
    Ok(EffectCard { heading: copy::category_label(category), lines })
}

fn category_cards(inputs: &EffectInputs<'_>, category: SettingCategory) -> Result<Vec<EffectCard>> {
    match category {
        SettingCategory::Git
            if inputs.model.scope() == SettingScope::Global
                && !inputs.model.signing().is_empty() =>
        {
            Ok(vec![EffectCard {
                heading: copy::EFFECT_SIGNING,
                lines: signing_lines(inputs.model)?,
            }])
        }
        SettingCategory::Keyboard => Ok(vec![EffectCard {
            heading: copy::EFFECT_SHORTCUTS,
            lines: vec![inputs.shortcuts.to_string(), copy::EFFECT_KEYBOARD.to_owned()],
        }]),
        _ if GENERIC_CATEGORIES.contains(&category) => Ok(vec![category_card(inputs, category)?]),
        _ => Ok(Vec::new()),
    }
}

fn engine_lines(inputs: &EffectInputs<'_>, state: &ManagedState) -> Result<Vec<String>> {
    let scope = copy::EFFECT_ENGINE_SCOPE.to_owned();
    match (inputs.repository, state) {
        (None, _) => Ok(vec![copy::EFFECT_ENGINE_NO_REPOSITORY.to_owned()]),
        (Some(_), ManagedState::Loading) => Ok(vec![copy::EFFECT_BRANCH_LOADING.to_owned(), scope]),
        (Some(_), ManagedState::Failed) => Ok(vec![scope]),
        (Some(_), ManagedState::Loaded(rows)) => {
            let branch = match row_detail(rows, BRANCH_ROW_ID)? {
                ManagedDetail::Text(name) => name.clone(),
                ManagedDetail::Unset => copy::DETACHED_HEAD.to_owned(),
            };
            Ok(vec![row_text(rows, REPOSITORY_ROW_ID)?, branch, scope])
        }
    }
}

fn storage_cards(rows: &[ManagedRow]) -> Result<Vec<EffectCard>> {
    let mut lines = STORAGE_ROW_TITLES
        .into_iter()
        .map(|title| row_line(rows, title))
        .collect::<Result<Vec<_>>>()?;
    lines.push(copy::EFFECT_STORE_SNAPSHOT.to_owned());
    Ok(vec![
        EffectCard {
            heading: copy::EFFECT_APPLICATION,
            lines: vec![row_text(rows, copy::ABOUT_NAME)?, row_text(rows, copy::ABOUT_VERSION)?],
        },
        EffectCard { heading: copy::EFFECT_STORE_RECORDS, lines },
        EffectCard { heading: copy::EFFECT_DISK, lines: vec![copy::EFFECT_DISK_REASON.to_owned()] },
    ])
}

fn page_cards(
    inputs: &EffectInputs<'_>,
    page: ManagedPage,
    state: &ManagedState,
) -> Result<Vec<EffectCard>> {
    match (page, state) {
        (ManagedPage::ModelProviders, ManagedState::Loaded(rows)) => Ok(vec![EffectCard {
            heading: copy::MODEL_AVAILABLE_CAPACITY,
            lines: vec![
                row_text(rows, MODEL_CAPACITY_ID)?,
                copy::effect_line(
                    copy::MODEL_COOLING_CAPACITY,
                    &row_text(rows, MODEL_COOLING_CAPACITY_ID)?,
                ),
            ],
        }]),
        (ManagedPage::GitAccounts, ManagedState::Loaded(rows)) => Ok(vec![EffectCard {
            heading: copy::EFFECT_ACCOUNTS,
            lines: vec![copy::effect_accounts(rows.len())],
        }]),
        (ManagedPage::EngineRemotes, _) if inputs.model.scope() == SettingScope::Repository => {
            Ok(vec![EffectCard {
                heading: copy::SIGNING_EFFECTIVE_GROUP,
                lines: engine_lines(inputs, state)?,
            }])
        }
        (ManagedPage::About, ManagedState::Loaded(rows)) => storage_cards(rows),
        _ => Ok(Vec::new()),
    }
}

pub fn live_effect(inputs: &EffectInputs<'_>) -> Result<Vec<EffectCard>> {
    if let Some((page, state)) = inputs.managed {
        return page_cards(inputs, page, state);
    }
    match (inputs.model.state(), inputs.selected) {
        (SettingsState::Loaded(_), Some(category)) => category_cards(inputs, category),
        _ => Ok(Vec::new()),
    }
}
