use std::path::Path;

use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::AgentSettingsStatus;
use shared_types::agent_runtime::IsolationClass;
use shared_types::settings_schema::SettingCategory;
use workspace_runtime::settings_document::SettingDisplay;
use workspace_runtime::signing_rows::SigningKey;

use crate::copy;
use crate::model::{ManagedPage, ManagedState, SettingsModel, SettingsState};

const GENERIC_CATEGORIES: [SettingCategory; 6] = [
    SettingCategory::General,
    SettingCategory::Appearance,
    SettingCategory::Performance,
    SettingCategory::Agents,
    SettingCategory::Sandboxing,
    SettingCategory::Worktrees,
];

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
}

fn mismatch(key: &'static str) -> Error {
    Error::SettingsEdit { key, reason: SettingsEditRejection::ValueKindMismatch }
}

fn display_text(key: &'static str, display: &SettingDisplay) -> Result<String> {
    match display {
        SettingDisplay::Toggle(true) => Ok(copy::EFFECT_ENABLED.to_owned()),
        SettingDisplay::Toggle(false) => Ok(copy::EFFECT_DISABLED.to_owned()),
        SettingDisplay::Choice { current, .. } => Ok(current.clone()),
        SettingDisplay::Number { value, bounds } => Ok(bounds.unit.format(*value)),
        SettingDisplay::Text(text) => Ok(text.clone()),
        SettingDisplay::UnsetText => Ok(copy::SETTINGS_NOT_SET.to_owned()),
        _ => Err(mismatch(key)),
    }
}

fn category_lines(model: &SettingsModel, category: SettingCategory) -> Result<Vec<String>> {
    model
        .global_rows(category)
        .map(|row| {
            display_text(row.descriptor.key, &row.display)
                .map(|text| copy::effect_line(row.descriptor.label, &text))
        })
        .collect()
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
        _ => category_lines(inputs.model, category)?,
    };
    Ok(EffectCard { heading: copy::category_label(category), lines })
}

fn category_cards(inputs: &EffectInputs<'_>, category: SettingCategory) -> Result<Vec<EffectCard>> {
    match category {
        SettingCategory::Git if !inputs.model.signing().is_empty() => Ok(vec![EffectCard {
            heading: copy::EFFECT_SIGNING,
            lines: signing_lines(inputs.model)?,
        }]),
        SettingCategory::Keyboard => Ok(vec![EffectCard {
            heading: copy::EFFECT_SHORTCUTS,
            lines: vec![inputs.shortcuts.to_string(), copy::EFFECT_KEYBOARD.to_owned()],
        }]),
        _ if GENERIC_CATEGORIES.contains(&category) => Ok(vec![category_card(inputs, category)?]),
        _ => Ok(Vec::new()),
    }
}

fn page_cards(
    inputs: &EffectInputs<'_>,
    page: ManagedPage,
    state: &ManagedState,
) -> Vec<EffectCard> {
    match (page, state) {
        (ManagedPage::GitAccounts, ManagedState::Loaded(rows)) => vec![EffectCard {
            heading: copy::page_label(page),
            lines: vec![rows.len().to_string()],
        }],
        (ManagedPage::EngineRemotes, _) => vec![EffectCard {
            heading: copy::page_label(page),
            lines: match inputs.repository {
                Some(path) => {
                    vec![path.display().to_string(), copy::EFFECT_ENGINE_SCOPE.to_owned()]
                }
                None => vec![copy::EFFECT_ENGINE_NO_REPOSITORY.to_owned()],
            },
        }],
        _ => Vec::new(),
    }
}

pub fn live_effect(inputs: &EffectInputs<'_>) -> Result<Vec<EffectCard>> {
    if let Some((page, state)) = inputs.managed {
        return Ok(page_cards(inputs, page, state));
    }
    match (inputs.model.state(), inputs.selected) {
        (SettingsState::Loaded(_), Some(category)) => category_cards(inputs, category),
        _ => Ok(Vec::new()),
    }
}
