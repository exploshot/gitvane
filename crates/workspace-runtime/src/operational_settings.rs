use shared_errors::{Error, Result};
use shared_types::AgentCli;
use shared_types::AppSettings;
use shared_types::agent_runtime::RunKind;
use shared_types::agent_tooling::ModelField;

pub fn cli_for_role(settings: &AppSettings, kind: RunKind) -> Result<AgentCli> {
    match kind {
        RunKind::Author => Ok(settings.agents.feature_cli),
        RunKind::Reviewer | RunKind::LocalTask => Ok(settings.agents.reviewer_cli),
        RunKind::Conflict => Ok(settings.agents.conflict_cli),
        RunKind::UserLayerBuild => Err(Error::Validation {
            reason: "user layer builds have no default agent CLI".to_owned(),
        }),
    }
}

pub fn model_for_cli(settings: &AppSettings, cli: AgentCli) -> Option<ModelField> {
    match cli {
        AgentCli::Codex => settings.agents.codex_model.clone(),
        AgentCli::ClaudeCode => settings.agents.claude_code_model.clone(),
    }
}

pub fn app_settings(store: &store::SqlStore) -> Result<AppSettings> {
    match store::get_app_settings(store)? {
        Some(settings) => {
            settings.validated()?;
            Ok(settings)
        }
        None => Ok(AppSettings::default()),
    }
}

pub fn save_app_settings(store: &store::SqlStore, settings: &AppSettings) -> Result<()> {
    store::put_app_settings(store, settings.validated()?)
}

pub fn update_app_settings(
    store: &store::SqlStore,
    change: impl FnOnce(&mut AppSettings) -> Result<()>,
) -> Result<AppSettings> {
    store::update_app_settings(store, |saved| {
        let mut settings = match saved {
            store::SavedSettings::Present(settings) => settings,
            store::SavedSettings::Absent => AppSettings::default(),
        };
        change(&mut settings)?;
        settings.validated()?;
        Ok(settings)
    })
}
