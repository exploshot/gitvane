use shared_errors::{Error, Result};
use shared_types::AgentCli;
use shared_types::AppSettings;
use shared_types::agent_runtime::RunKind;
use shared_types::agent_tooling::ModelField;
use shared_types::durable::{
    INTERFACE_SCALE_STEP_PERCENT, MAX_INTERFACE_SCALE_PERCENT, MAX_UI_FONT_SIZE_PX,
    MIN_INTERFACE_SCALE_PERCENT, MIN_UI_FONT_SIZE_PX,
};
use shared_types::durable::{
    MAX_AGENT_MEMORY_BYTES, MAX_AGENT_OUTPUT_BYTES, MAX_AGENT_RUNTIME_SECONDS, MAX_AGENT_VCPUS,
    MAX_CONCURRENT_AGENTS, MIN_AGENT_MEMORY_BYTES, MIN_AGENT_OUTPUT_BYTES,
    MIN_AGENT_RUNTIME_SECONDS, MIN_AGENT_VCPUS, MIN_CONCURRENT_AGENTS,
};

const MAX_KEYBOARD_BINDINGS: usize = 128;
const MAX_KEYBOARD_ID_BYTES: usize = 80;
const MAX_KEYBOARD_CHORD_BYTES: usize = 80;

pub fn validate_agent_settings(settings: &AppSettings) -> Result<()> {
    if !(MIN_CONCURRENT_AGENTS..=MAX_CONCURRENT_AGENTS)
        .contains(&settings.agents.max_concurrent_agents)
        || !(MIN_AGENT_VCPUS..=MAX_AGENT_VCPUS).contains(&settings.sandboxing.cpu_count)
        || !(MIN_AGENT_MEMORY_BYTES..=MAX_AGENT_MEMORY_BYTES)
            .contains(&settings.sandboxing.memory_bytes)
        || !(MIN_AGENT_RUNTIME_SECONDS..=MAX_AGENT_RUNTIME_SECONDS)
            .contains(&settings.sandboxing.runtime_seconds)
        || !(MIN_AGENT_OUTPUT_BYTES..=MAX_AGENT_OUTPUT_BYTES)
            .contains(&settings.sandboxing.output_bytes)
    {
        return Err(Error::Validation {
            reason: "agent settings exceed runtime limits".to_owned(),
        });
    }
    Ok(())
}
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

fn validate_appearance(settings: &AppSettings) -> Result<()> {
    let scale = settings.appearance.scale_percent;
    if !(MIN_INTERFACE_SCALE_PERCENT..=MAX_INTERFACE_SCALE_PERCENT).contains(&scale)
        || !(scale - MIN_INTERFACE_SCALE_PERCENT).is_multiple_of(INTERFACE_SCALE_STEP_PERCENT)
    {
        return Err(Error::Validation {
            reason: format!(
                "interface scale must be between {MIN_INTERFACE_SCALE_PERCENT} and {MAX_INTERFACE_SCALE_PERCENT} percent in steps of {INTERFACE_SCALE_STEP_PERCENT}"
            ),
        });
    }
    if !(MIN_UI_FONT_SIZE_PX..=MAX_UI_FONT_SIZE_PX).contains(&settings.appearance.font_size_px) {
        return Err(Error::Validation {
            reason: format!(
                "UI font size must be between {MIN_UI_FONT_SIZE_PX} and {MAX_UI_FONT_SIZE_PX} px"
            ),
        });
    }
    settings.performance.validate()?;
    settings.keyboard.validate()?;
    if settings.keyboard.bindings.len() > MAX_KEYBOARD_BINDINGS
        || settings.keyboard.bindings.iter().any(|(id, chord)| {
            id.is_empty()
                || id.len() > MAX_KEYBOARD_ID_BYTES
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                || chord.is_empty()
                || chord.len() > MAX_KEYBOARD_CHORD_BYTES
                || !chord.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(byte, b'+' | b'-' | b',' | b'[' | b']' | b'/')
                })
        })
    {
        return Err(Error::Validation { reason: "invalid keyboard binding".to_owned() });
    }
    Ok(())
}

pub fn app_settings(store: &store::SqlStore) -> Result<AppSettings> {
    match store::get_app_settings(store)? {
        Some(settings) => {
            validate_appearance(&settings)?;
            validate_agent_settings(&settings)?;
            Ok(settings)
        }
        None => Ok(AppSettings::default()),
    }
}
pub fn save_app_settings(store: &store::SqlStore, settings: &AppSettings) -> Result<()> {
    validate_appearance(settings)?;
    validate_agent_settings(settings)?;
    validate_worktrees(&settings.worktrees)?;
    settings.review_order.validated()?;
    settings.dependency_insights.validated()?;
    store::put_app_settings(store, settings)
}

fn validate_worktrees(settings: &shared_types::WorktreeSettings) -> Result<()> {
    let template = &settings.default_parent_template;
    if template.chars().any(char::is_control)
        || !template.is_empty() && !std::path::Path::new(template).is_absolute()
        || template.contains('{')
            && !template
                .replace("{repo}", "")
                .replace("{branch}", "")
                .chars()
                .all(|ch| ch != '{' && ch != '}')
        || settings.branch_prefix.chars().any(char::is_control)
        || settings.branch_prefix.starts_with('/')
        || settings.branch_prefix.contains("..")
    {
        return Err(Error::Validation { reason: "invalid worktree settings".to_owned() });
    }
    Ok(())
}
