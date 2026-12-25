use shared_errors::{Error, InvalidRequestSite, Result};
use shared_types::agent_runtime::RunKind;
use shared_types::agent_tooling::ModelField;
use shared_types::durable::{
    DEFAULT_INTERFACE_SCALE_PERCENT, INTERFACE_SCALE_STEP_PERCENT, MAX_INTERFACE_SCALE_PERCENT,
    MIN_INTERFACE_SCALE_PERCENT,
};
use shared_types::{AgentCli, AppSettings, PointerSharing};

pub fn cli_for_role(settings: &AppSettings, kind: RunKind) -> Result<AgentCli> {
    match kind {
        RunKind::Author => Ok(settings.agents.feature_cli),
        RunKind::Reviewer | RunKind::LocalTask => Ok(settings.agents.reviewer_cli),
        RunKind::Conflict => Ok(settings.agents.conflict_cli),
        RunKind::UserLayerBuild | RunKind::AccountSignIn => {
            Err(Error::invalid_agent_run(InvalidRequestSite::UserLayerBuildCliUnsupported))
        }
    }
}

pub fn model_for_cli(settings: &AppSettings, cli: AgentCli) -> Option<ModelField> {
    match cli {
        AgentCli::Codex => settings.agents.codex_model.clone(),
        AgentCli::ClaudeCode => settings.agents.claude_code_model.clone(),
        AgentCli::Antigravity => settings.agents.antigravity_model.clone(),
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

pub fn record_palette_use(store: &store::SqlStore, key: &str) -> Result<AppSettings> {
    update_app_settings(store, |settings| {
        let count = settings.palette.uses.entry(key.to_owned()).or_default();
        *count = count.saturating_add(1);
        Ok(())
    })
}

pub fn remember_feedback_email(store: &store::SqlStore, email: &str) -> Result<AppSettings> {
    update_app_settings(store, |settings| {
        settings.feedback.last_email = email.to_owned();
        Ok(())
    })
}

pub fn answer_pointer_question(store: &store::SqlStore, show: bool) -> Result<AppSettings> {
    update_app_settings(store, |settings| {
        settings.presence.show_pointer =
            if show { PointerSharing::On } else { PointerSharing::Off };
        Ok(())
    })
}

pub fn remember_feedback_identified(
    store: &store::SqlStore,
    identified: bool,
) -> Result<AppSettings> {
    update_app_settings(store, |settings| {
        settings.feedback.identified = identified;
        Ok(())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceZoom {
    In,
    Out,
    Reset,
}

pub fn zoom_interface(store: &store::SqlStore, zoom: InterfaceZoom) -> Result<AppSettings> {
    update_app_settings(store, |settings| {
        let current = settings.appearance.scale_percent;
        settings.appearance.scale_percent = match zoom {
            InterfaceZoom::In => current
                .saturating_add(INTERFACE_SCALE_STEP_PERCENT)
                .min(MAX_INTERFACE_SCALE_PERCENT),
            InterfaceZoom::Out => current
                .saturating_sub(INTERFACE_SCALE_STEP_PERCENT)
                .max(MIN_INTERFACE_SCALE_PERCENT),
            InterfaceZoom::Reset => DEFAULT_INTERFACE_SCALE_PERCENT,
        };
        Ok(())
    })
}
