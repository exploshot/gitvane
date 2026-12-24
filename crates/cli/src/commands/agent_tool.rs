use crate::GlobalArgs;
use crate::commands::{companion, history};
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use gitvane_core::agent_tooling::{
    SharedToolingService, redact_agent_tooling_error, tooling_service,
};
use gitvane_core::run_host::RunOwners;
use gitvane_core::waiting_tool_calls::HostedToolCall;
use serde::Serialize;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    GitVaneTool, McpServerActivation, RunToolGrant, RunToolGrantPreview, SavedToolApproval,
    ToolApprovalScope, ToolCallAnswerer, ToolCallRecord, ToolingConfigurationStatus,
    WaitingToolCall,
};
use shared_types::text_safety::bounded_passage;
use std::sync::Arc;
use workspace_runtime::agent_tooling::TakeBack;
use workspace_runtime::repository_scope::RepositoryScope;

const STATUS_ABOUT: &str = "Show MCP servers and tool approval state";
const CALLS_ABOUT: &str = "List audited tool calls for a run";
const GRANT_PREVIEW_ABOUT: &str = "Preview a run's tool grant decisions";
const GRANT_APPROVE_ABOUT: &str = "Approve selected tools for a run";
const SERVER_ABOUT: &str = "Activate or deactivate an MCP server definition";
const SCOPE_ABOUT: &str = "Show or set the tool approval scope";
const APPROVALS_ABOUT: &str = "List saved tool permissions, or take them back";
const APPROVALS_LONG_ABOUT: &str = "List the saved tool permissions of every repository, or take them back. A permission that \
    is taken back also ends for agents that run now: their next call of that tool is refused. A Global \
    permission counts for all repositories and ends in all of them, wherever it was saved.";
const TAKE_BACK_HELP: &str = "Take back the permission with this identifier";
const TAKE_BACK_REPOSITORY_HELP: &str =
    "Take back every permission saved from this repository; a Global one ends in all repositories";
const TAKE_BACK_ALL_HELP: &str = "Take back every permission of every repository";
const WAITING_ABOUT: &str = "List tool calls that wait for the user's answer on a run host";
const ANSWER_ABOUT: &str = "Answer one waiting tool call; agents cannot answer their own calls";
const ANSWER_LONG_ABOUT: &str = "Answer one waiting tool call. The answer counts for this call only and is never stored; \
    without an answer the call is denied. Agents cannot answer their own calls: this command needs a terminal \
    and gv mcp does not offer it. A run that the app hosts is answered in the app.";
const CALL_ID_HELP: &str = "Identifier of the waiting call";
const DECISION_HELP: &str = "Approve or deny this one call";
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
const APPROVALS_COMMAND: &str = "agent.tool.approvals";
const WAITING_COMMAND: &str = "agent.tool.waiting";
const ANSWER_COMMAND: &str = "agent.tool.answer";
const NOTHING_WAITS: &str =
    "no tool call waits on a run host; the app answers calls of its own runs";
const NO_SAVED_APPROVALS: &str = "no tool permission is saved";
const NOTHING_TAKEN_BACK: &str = "no saved tool permission matched, nothing was taken back";
const TAKEN_BACK: &str = "saved entries removed: ";
const MORE_ROWS: &str = "more rows, not shown here; use --json to see all: ";
const ANSWER_NEEDS_TERMINAL: &str =
    "agents cannot answer their own calls; answering a tool call needs a terminal";
const ANSWER_PROMPT: &str = "Allow this one call? Anything but y denies it [y/N] ";
const ARGUMENTS_HIDDEN: &str = "not everything is shown, hidden or cut characters: ";
const CALL_APPROVED: &str = "approved once";
const CALL_DENIED: &str = "denied";
const MAX_HUMAN_ARGUMENT_CHARS: usize = 2000;
const TOOL_LIST_INVALID: &str = "tool list must be a JSON array of known tools";
const TOOL_LIST_TOO_LARGE: &str = "tool list exceeds the input size limit";
const TOOL_RESULT_TOO_LARGE: &str = "tool result exceeds the output size limit";
const MAX_TOOL_LIST_INPUT_BYTES: usize = 1024;
const MAX_TOOL_RESULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_HUMAN_ROWS: usize = 100;
const MAX_HUMAN_FIELD_CHARS: usize = 160;
const APPROVAL_ID_VALUE: &str = "ID";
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
    #[command(about = APPROVALS_ABOUT, long_about = APPROVALS_LONG_ABOUT)]
    Approvals {
        #[arg(
            long,
            value_name = APPROVAL_ID_VALUE,
            value_parser = crate::parse_text,
            help = TAKE_BACK_HELP,
            conflicts_with_all = ["take_back_repository", "take_back_all"]
        )]
        take_back: Option<String>,
        #[arg(long, help = TAKE_BACK_REPOSITORY_HELP, conflicts_with = "take_back_all")]
        take_back_repository: bool,
        #[arg(long, help = TAKE_BACK_ALL_HELP)]
        take_back_all: bool,
    },
    #[command(about = WAITING_ABOUT)]
    Waiting,
    #[command(about = ANSWER_ABOUT, long_about = ANSWER_LONG_ABOUT)]
    Answer {
        #[arg(value_parser = crate::parse_text, help = CALL_ID_HELP)]
        call_id: String,
        #[arg(value_enum, help = DECISION_HELP)]
        decision: CallDecision,
    },
}

impl ToolCommand {
    pub fn needs_repository(&self) -> bool {
        !matches!(self, Self::Scope { .. } | Self::Approvals { take_back_repository: false, .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum CallDecision {
    Approve,
    Deny,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TakenBack {
    taken_back: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AnsweredCall {
    call_id: String,
    approved: bool,
}

crate::value_enum! {
    pub enum ScopeValue => ToolApprovalScope {
        PerRun,
        PerRepository,
        Global,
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
    let repository_path = local.repository_path()?;
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    let service = tooling_service(local.scope(), store);
    run_with_service(command, repository_path, &service).await
}

pub async fn run_without_repository(
    command: ToolCommand,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    if global.remote.is_some() {
        return Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }.into());
    }
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    let service = tooling_service(Arc::new(RepositoryScope::default()), store);
    run_with_service(command, "", &service).await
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
        ToolCommand::Approvals { take_back, take_back_repository, take_back_all } => {
            let selection = if take_back_all {
                Some(TakeBack::All)
            } else if take_back_repository {
                Some(TakeBack::Repository(repository_path.to_owned()))
            } else {
                take_back.map(TakeBack::One)
            };
            if let Some(selection) = selection {
                let taken_back =
                    service.take_back_tool_approvals(selection).await.map_err(safe_error)?;
                let text = if taken_back == 0 {
                    NOTHING_TAKEN_BACK.to_owned()
                } else {
                    format!("{TAKEN_BACK}{taken_back}")
                };
                return output(APPROVALS_COMMAND, &TakenBack { taken_back }, text);
            }
            let rows = service.list_saved_tool_approvals().await.map_err(safe_error)?;
            let text = if rows.is_empty() {
                NO_SAVED_APPROVALS.to_owned()
            } else {
                approvals_text(&rows)?
            };
            output(APPROVALS_COMMAND, &rows, text)
        }
        ToolCommand::Waiting => {
            let calls = waiting_calls(repository_path).await?;
            let calls = calls.into_iter().map(|held| held.call).collect::<Vec<_>>();
            let text = if calls.is_empty() {
                NOTHING_WAITS.to_owned()
            } else {
                calls.iter().map(waiting_text).collect::<Vec<_>>().join("\n")
            };
            output(WAITING_COMMAND, &calls, text)
        }
        ToolCommand::Answer { call_id, decision } => {
            history::require_terminal(ANSWER_NEEDS_TERMINAL)?;
            let held = waiting_calls(repository_path)
                .await?
                .into_iter()
                .find(|held| held.call.call_id == call_id)
                .ok_or(Error::AgentTooling { reason: AgentToolingRejection::CallNotWaiting })?;
            let approved = decision == CallDecision::Approve && allowed_once(&held.call).await?;
            held.answer(approved, ToolCallAnswerer::Cli).await?;
            let text = if approved { CALL_APPROVED } else { CALL_DENIED };
            output(ANSWER_COMMAND, &AnsweredCall { call_id, approved }, text.to_owned())
        }
    }
}

async fn waiting_calls(repository_path: &str) -> Result<Vec<HostedToolCall>, Failure> {
    let repository = git_engine::repository_metadata(repository_path)?;
    let owner = RunOwners::default().shared(repository.common()).await;
    Ok(owner.waiting_tool_calls().await?)
}

async fn allowed_once(call: &WaitingToolCall) -> Result<bool, Error> {
    eprint!("{}\n{ANSWER_PROMPT}", waiting_text(call));
    let answer = companion::read_answer().await?;
    Ok(answer.trim().eq_ignore_ascii_case(companion::PAIR_CONFIRM))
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

pub fn safe_error(error: Error) -> Failure {
    redact_agent_tooling_error(error).into()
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

fn approvals_text(rows: &[SavedToolApproval]) -> Result<String, Error> {
    let now =
        providers::contract::time::Clock::unix_seconds(&providers::contract::time::SystemClock)?;
    let mut lines = rows
        .iter()
        .take(MAX_HUMAN_ROWS)
        .map(|row| {
            let repository = match &row.repository_path {
                Some(path) => field(path),
                None => field(&row.origin_repository_identity),
            };
            let line = format!(
                "{}\t{}\t{:?}\t{repository}",
                row.id,
                row.approval.tool().wire_name(),
                row.approval.scope()
            );
            let line = match row.approval.run_id() {
                Some(run) => format!("{line}\t{run}"),
                None => line,
            };
            Ok(match row.saved_at_seconds {
                Some(saved) => {
                    let relative = gitvane_core::relative_time::relative_short(saved, now);
                    let exact = providers::contract::time::Timestamp::from_epoch_seconds(saved)?;
                    format!("{line}\t{relative}\t{}", exact.as_str())
                }
                None => line,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    if let Some(hidden) = rows.len().checked_sub(MAX_HUMAN_ROWS).filter(|hidden| *hidden > 0) {
        lines.push(format!("{MORE_ROWS}{hidden}"));
    }
    Ok(lines.join("\n"))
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

fn waiting_text(call: &WaitingToolCall) -> String {
    let mut lines = vec![
        format!(
            "{}\t{}\t{}\t{}",
            field(&call.call_id),
            call.run_id,
            call.tool.wire_name(),
            call.deadline_ms
        ),
        bounded_passage(&call.arguments, MAX_HUMAN_ARGUMENT_CHARS),
    ];
    if call.hidden_characters > 0 {
        lines.push(format!("{ARGUMENTS_HIDDEN}{}", call.hidden_characters));
    }
    lines.join("\n")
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
