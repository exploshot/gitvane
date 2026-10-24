use shared_types::AgentCli;
use shared_types::AppSettings;
use shared_types::agent_runtime::RunKind;
use shared_types::agent_tooling::ModelField;
use shared_types::durable::{
    MAX_AGENT_MEMORY_BYTES, MAX_AGENT_OUTPUT_BYTES, MAX_AGENT_RUNTIME_SECONDS, MAX_AGENT_VCPUS,
    MAX_CONCURRENT_AGENTS,
};
use workspace_runtime::agent_run_microvm::limits_for_app_settings;
use workspace_runtime::operational_settings::cli_for_role;
use workspace_runtime::operational_settings::model_for_cli;
use workspace_runtime::operational_settings::validate_agent_settings;

#[test]
fn each_run_role_uses_its_configured_cli() {
    let mut settings = AppSettings::default();
    settings.agents.reviewer_cli = AgentCli::ClaudeCode;
    settings.agents.feature_cli = AgentCli::Codex;
    settings.agents.conflict_cli = AgentCli::ClaudeCode;
    assert_eq!(cli_for_role(&settings, RunKind::Reviewer).expect("reviewer"), AgentCli::ClaudeCode);
    assert_eq!(cli_for_role(&settings, RunKind::Author).expect("feature"), AgentCli::Codex);
    assert_eq!(cli_for_role(&settings, RunKind::Conflict).expect("conflict"), AgentCli::ClaudeCode);
    assert_eq!(
        cli_for_role(&settings, RunKind::LocalTask).expect("local task"),
        AgentCli::ClaudeCode
    );
    assert!(cli_for_role(&settings, RunKind::UserLayerBuild).is_err());
}

#[test]
fn each_cli_uses_its_configured_model() {
    let mut settings = AppSettings::default();
    assert_eq!(model_for_cli(&settings, AgentCli::Codex), None);
    assert_eq!(model_for_cli(&settings, AgentCli::ClaudeCode), None);
    let codex = ModelField::new("gpt-4.1-mini".to_owned()).expect("Codex model");
    let claude = ModelField::new("claude-sonnet-4".to_owned()).expect("Claude model");
    settings.agents.codex_model = Some(codex.clone());
    settings.agents.claude_code_model = Some(claude.clone());
    assert_eq!(model_for_cli(&settings, AgentCli::Codex), Some(codex));
    assert_eq!(model_for_cli(&settings, AgentCli::ClaudeCode), Some(claude));
}

#[test]
fn agent_settings_reject_values_above_runtime_limits() {
    let mut settings = AppSettings::default();
    settings.agents.max_concurrent_agents = MAX_CONCURRENT_AGENTS + 1;
    assert!(validate_agent_settings(&settings).is_err());
    settings.agents.max_concurrent_agents = MAX_CONCURRENT_AGENTS;
    settings.sandboxing.cpu_count = MAX_AGENT_VCPUS + 1;
    assert!(validate_agent_settings(&settings).is_err());
    settings.sandboxing.cpu_count = MAX_AGENT_VCPUS;
    settings.sandboxing.memory_bytes = MAX_AGENT_MEMORY_BYTES + 1;
    assert!(validate_agent_settings(&settings).is_err());
    settings.sandboxing.memory_bytes = MAX_AGENT_MEMORY_BYTES;
    settings.sandboxing.runtime_seconds = MAX_AGENT_RUNTIME_SECONDS + 1;
    assert!(validate_agent_settings(&settings).is_err());
    settings.sandboxing.runtime_seconds = MAX_AGENT_RUNTIME_SECONDS;
    settings.sandboxing.output_bytes = MAX_AGENT_OUTPUT_BYTES + 1;
    assert!(validate_agent_settings(&settings).is_err());
    settings.sandboxing.output_bytes = MAX_AGENT_OUTPUT_BYTES;
    assert!(validate_agent_settings(&settings).is_ok());
}

#[test]
fn persisted_microvm_limits_preserve_scratch_quota() {
    let settings = AppSettings::default();
    let base = agents::microvm::session::ResourceLimits::new(
        1,
        512 * 1024 * 1024,
        1024 * 1024 * 1024,
        1,
        std::time::Duration::from_secs(1),
    )
    .expect("base limits");
    let configured =
        limits_for_app_settings(base, &settings.sandboxing).expect("configured limits");
    assert_eq!(configured.vcpus(), settings.sandboxing.cpu_count);
    assert_eq!(configured.memory_bytes(), settings.sandboxing.memory_bytes);
    assert_eq!(configured.scratch_bytes(), base.scratch_bytes());
}
