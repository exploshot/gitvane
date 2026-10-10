use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;
use clap::{Subcommand, ValueEnum};
use gitvane_core::agent_tooling::{SharedToolingService, tooling_service};
use serde::Serialize;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    GitVaneTool, McpServerActivation, RunToolGrant, RunToolGrantPreview, ToolApprovalScope,
    ToolCallRecord, ToolingConfigurationStatus,
};
use std::sync::Arc;
use workspace_runtime::repository_scope::RepositoryScope;

const STATUS_ABOUT: &str = "Show MCP servers and tool approval state";
const CALLS_ABOUT: &str = "List audited tool calls for a run";
const GRANT_PREVIEW_ABOUT: &str = "Preview a run's tool grant decisions";
const GRANT_APPROVE_ABOUT: &str = "Approve selected tools for a run";
const SERVER_ABOUT: &str = "Activate or deactivate an MCP server definition";
const SCOPE_ABOUT: &str = "Show or set the tool approval scope";
const RUN_ID_HELP: &str = "Agent run identifier";
const STATUS_RUN_ID_HELP: &str = "Include approvals for this agent run";
const TOOLS_HELP: &str = "Tools to approve as a JSON array";
const SERVER_ID_HELP: &str = "MCP server identifier";
const DEFINITION_DIGEST_HELP: &str = "Expected server definition digest";
const ACTIVE_HELP: &str = "Whether to activate this server";
const SCOPE_HELP: &str = "Set the approval scope";
const STATUS_COMMAND: &str = "agent.tool.status";
const CALLS_COMMAND: &str = "agent.tool.calls";
const GRANT_PREVIEW_COMMAND: &str = "agent.tool.grant-preview";
const GRANT_APPROVE_COMMAND: &str = "agent.tool.grant-approve";
const SERVER_COMMAND: &str = "agent.tool.server";
const SCOPE_COMMAND: &str = "agent.tool.scope";
const REPOSITORY_PATH_INVALID: &str = "repository path is not UTF-8";
const TOOL_LIST_INVALID: &str = "tool list must be a JSON array of known tools";
const TOOL_LIST_TOO_LARGE: &str = "tool list exceeds the input size limit";
const TOOL_RESULT_TOO_LARGE: &str = "tool result exceeds the output size limit";
const MAX_TOOL_LIST_INPUT_BYTES: usize = 1024;
const MAX_TOOL_RESULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_HUMAN_ROWS: usize = 100;
const MAX_HUMAN_FIELD_CHARS: usize = 160;
const JSON_VALUE: &str = "JSON";

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum ToolCommand {
    #[command(about = STATUS_ABOUT)]
    Status {
        #[arg(long, value_parser = crate::parse_text, help = STATUS_RUN_ID_HELP)]
        run_id: Option<String>,
    },
    #[command(about = CALLS_ABOUT)]
    Calls {
        #[arg(value_parser = crate::parse_text, help = RUN_ID_HELP)]
        run_id: String,
    },
    #[command(name = "grant-preview", about = GRANT_PREVIEW_ABOUT)]
    GrantPreview {
        #[arg(value_parser = crate::parse_text, help = RUN_ID_HELP)]
        run_id: String,
    },
    #[command(name = "grant-approve", about = GRANT_APPROVE_ABOUT)]
    GrantApprove {
        #[arg(value_parser = crate::parse_text, help = RUN_ID_HELP)]
        run_id: String,
        #[arg(long, value_name = JSON_VALUE, value_parser = crate::parse_text, help = TOOLS_HELP)]
        tools: String,
    },
    #[command(about = SERVER_ABOUT)]
    Server {
        #[arg(value_parser = crate::parse_text, help = SERVER_ID_HELP)]
        server_id: String,
        #[arg(long, value_parser = crate::parse_text, help = DEFINITION_DIGEST_HELP)]
        definition_digest: String,
        #[arg(long, action = clap::ArgAction::Set, help = ACTIVE_HELP)]
        active: bool,
    },
    #[command(about = SCOPE_ABOUT)]
    Scope {
        #[arg(long, value_enum, help = SCOPE_HELP)]
        set: Option<ScopeValue>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ScopeValue {
    PerRun,
    PerRepository,
    Global,
}

impl From<ScopeValue> for ToolApprovalScope {
    fn from(value: ScopeValue) -> Self {
        match value {
            ScopeValue::PerRun => Self::PerRun,
            ScopeValue::PerRepository => Self::PerRepository,
            ScopeValue::Global => Self::Global,
        }
    }
}

pub async fn run(command: ToolCommand, target: &Target) -> Result<Output, Failure> {
    let local = match target {
        Target::Local(local) => local.as_ref(),
        Target::Remote(_) => {
            return Err(
                Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }.into()
            );
        }
    };
    let repository_path = local
        .path()
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() })?;
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    let service = tooling_service(local.scope(), store);
    run_with_service(command, repository_path, &service).await
}

pub async fn scope(set: Option<ScopeValue>, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() {
        return Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }.into());
    }
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    let service = tooling_service(Arc::new(RepositoryScope::default()), store);
    run_with_service(ToolCommand::Scope { set }, "", &service).await
}

pub async fn run_with_service(
    command: ToolCommand,
    repository_path: &str,
    service: &SharedToolingService,
) -> Result<Output, Failure> {
    match command {
        ToolCommand::Status { run_id } => {
            let run_id = run_id.map(AgentRunId::try_from).transpose()?;
            let status = service
                .get_tooling_configuration_status(repository_path, run_id)
                .await
                .map_err(safe_error)?;
            output(STATUS_COMMAND, &status, status_text(&status))
        }
        ToolCommand::Calls { run_id } => {
            let run_id = AgentRunId::try_from(run_id)?;
            let calls =
                service.list_run_tool_calls(repository_path, run_id).await.map_err(safe_error)?;
            output(CALLS_COMMAND, &calls, calls_text(&calls))
        }
        ToolCommand::GrantPreview { run_id } => {
            let run_id = AgentRunId::try_from(run_id)?;
            let preview = service
                .preview_run_tool_grant(repository_path, run_id)
                .await
                .map_err(safe_error)?;
            output(GRANT_PREVIEW_COMMAND, &preview, preview_text(&preview))
        }
        ToolCommand::GrantApprove { run_id, tools } => {
            let run_id = AgentRunId::try_from(run_id)?;
            let tools = parse_tools(&tools)?;
            let grant = service
                .approve_run_tool_grant(repository_path, run_id, &tools)
                .await
                .map_err(safe_error)?;
            output(GRANT_APPROVE_COMMAND, &grant, grant_text(&grant))
        }
        ToolCommand::Server { server_id, definition_digest, active } => {
            let activation = service
                .set_mcp_server_activation(repository_path, server_id, definition_digest, active)
                .await
                .map_err(safe_error)?;
            output(SERVER_COMMAND, &activation, server_text(&activation))
        }
        ToolCommand::Scope { set } => {
            let scope = match set {
                Some(scope) => service.set_tool_approval_scope(scope.into()).await,
                None => service.get_tool_approval_scope().await,
            }
            .map_err(safe_error)?;
            output(SCOPE_COMMAND, &scope, format!("{scope:?}"))
        }
    }
}

fn parse_tools(value: &str) -> Result<Vec<GitVaneTool>, Failure> {
    if value.len() > MAX_TOOL_LIST_INPUT_BYTES {
        return Err(Error::Validation { reason: TOOL_LIST_TOO_LARGE.to_owned() }.into());
    }
    let mut deserializer = serde_json::Deserializer::from_str(value);
    let tools: Vec<GitVaneTool> = serde::Deserialize::deserialize(&mut deserializer)
        .map_err(|_| Error::Validation { reason: TOOL_LIST_INVALID.to_owned() })?;
    deserializer.end().map_err(|_| Error::Validation { reason: TOOL_LIST_INVALID.to_owned() })?;
    Ok(tools)
}

fn safe_error(error: Error) -> Failure {
    match error {
        Error::AgentTooling { .. }
        | Error::RepositoryNotInSession { .. }
        | Error::RepositoryPathUnavailable { .. }
        | Error::RepositoryNotFound { .. } => error.into(),
        _ => Error::AgentTooling { reason: AgentToolingRejection::Denied }.into(),
    }
}

fn output<T: Serialize>(command: &'static str, value: &T, text: String) -> Result<Output, Failure> {
    let output = Output::new(command, value, text)?;
    let encoded = serde_json::to_vec(&output.result)
        .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })?;
    if encoded.len() > MAX_TOOL_RESULT_BYTES {
        return Err(Error::Validation { reason: TOOL_RESULT_TOO_LARGE.to_owned() }.into());
    }
    Ok(output)
}

fn field(value: &str) -> String {
    views::sanitize(&value.chars().take(MAX_HUMAN_FIELD_CHARS).collect::<String>())
}

fn status_text(status: &ToolingConfigurationStatus) -> String {
    let mut lines = vec![format!("scope\t{:?}", status.approval_scope)];
    if let Some(tools) = &status.approved_tools {
        lines.push(format!("approved\t{tools:?}"));
    }
    lines.extend(status.servers.iter().take(MAX_HUMAN_ROWS).map(|server| {
        format!(
            "{}\t{}\t{}",
            field(&server.server_id),
            server.activation.as_ref().is_some_and(McpServerActivation::active),
            field(&server.effective_digest)
        )
    }));
    lines.join("\n")
}

fn calls_text(calls: &[ToolCallRecord]) -> String {
    calls
        .iter()
        .take(MAX_HUMAN_ROWS)
        .map(|call| {
            format!(
                "{}\t{}\t{}\t{}\t{:?}",
                call.run_id(),
                call.sequence(),
                field(call.server()),
                field(call.tool()),
                call.decision()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn preview_text(preview: &RunToolGrantPreview) -> String {
    let mut lines = vec![format!(
        "{}\t{}\t{:?}\t{}",
        preview.run_id(),
        preview.fence(),
        preview.role_template().role(),
        field(preview.server())
    )];
    lines.extend(
        preview
            .policy_decisions()
            .iter()
            .map(|decision| format!("{:?}\t{:?}", decision.tool, decision.decision)),
    );
    lines.join("\n")
}

fn grant_text(grant: &RunToolGrant) -> String {
    format!(
        "{}\t{}\t{:?}\t{}",
        grant.run_id(),
        grant.fence(),
        grant.approved_tools(),
        grant.expires_at_ms()
    )
}

fn server_text(activation: &McpServerActivation) -> String {
    format!(
        "{}\t{}\t{}",
        field(activation.repository_identity()),
        field(activation.server_id()),
        activation.active()
    )
}
