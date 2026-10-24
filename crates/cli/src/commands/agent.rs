use crate::GlobalArgs;
use crate::commands::{agent_bus, agent_conflict, agent_tool};
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Remote, Target};
use crate::views;
use clap::{Subcommand, ValueEnum};
use gitvane_core::model_providers::{self, ModelProviderSnapshot};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{AgentHistoryRejection, AgentRunError, Error};
use shared_types::account_registry::{AccountId, AccountProfile};
use shared_types::agent_history::{
    AgentRunDetail, PoolHistoryRetentionOutcome, PoolHistoryRetentionSettings,
    PoolHistoryRetentionSweepStatus,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunOutput, AgentRunPage, AgentRunRequest, AgentWorktreeOwnership,
    AgentWorktreeOwnershipSnapshot, IsolationClass, RunState,
};
use shared_types::agent_tooling::ModelField;
use shared_types::model_pool_history::ModelPoolObservability;
use shared_types::repository_insights::RepositoryAgentRunStatsOutcome;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::{AccountRegistryMutation, SqlStore};
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_remote::{
    AgentRunOperation, AgentRunResult, PERSISTENT_AGENT_RUN_HOST,
};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_lease_admin::repair_repository_lease;
use workspace_runtime::repository_leases::RepositoryLeaseDiagnosis;

const AGENT_MODEL_ONLY: &str = "model accounts do not require a repository target";
const AGENT_REMOTE_UNAVAILABLE: &str = "remote agent runtime";
const REPOSITORY_PATH_INVALID: &str = "repository path is not UTF-8";
const REPOSITORY_MISMATCH: &str = "agent run request targets a different repository";
const REQUEST_INVALID: &str = "agent run request is invalid";
const OS_SANDBOX_WEAKER_LABEL: &str = "\tOS sandbox (weaker isolation)";
const PROFILE_INVALID: &str = "model account profile is invalid";
const ORDER_INVALID: &str = "model account order is invalid";
const RETENTION_INVALID: &str = "model pool history retention settings are invalid";
const RETENTION_UNSET: &str = "unset";
const PAGE_LIMIT: u32 = store::AGENT_RUN_PAGE_LIMIT;
const ARTIFACT_CHUNK_BYTES: u32 = 8 * 1024;
const MAX_HUMAN_ROWS: usize = PAGE_LIMIT as usize;
const MAX_HUMAN_FIELD_CHARS: usize = 160;
const MAX_HUMAN_OUTPUT_BYTES: usize = 1024;
const MAX_JSON_RESULT_BYTES: usize = 120 * 1024;
const MAX_OWNERSHIP_FIELD_BYTES: usize = 8 * 1024;
const MAX_JSON_INPUT_BYTES: usize = 1024 * 1024;
const MORE_CURSOR_PREFIX: &str = "more: --cursor ";
const RESULT_TOO_LARGE: &str = "agent result exceeds the output limit";
const OWNERS_CURSOR_INVALID: &str = "agent worktree ownership cursor is invalid";
const OWNERS_FIELD_OFFSET_INVALID: &str = "agent worktree ownership field offset is invalid";
const OWNERS_CURSOR_PREFIX: &str = "v2:";
const OWNERS_FIELD_REVISION_PREFIX: &str = "v1:";
const SHA256_HEX_BYTES: usize = 64;
const MCP_FIELD_SHRINK_DIVISOR: usize = 2;
const RUN_CURSOR_SEPARATOR: char = ':';
const INPUT_TOO_LARGE: &str = "agent JSON input exceeds the size limit";
const JSON_VALUE: &str = "JSON";
const RUN_ABOUT: &str = "Inspect and control agent runs";
const STATS_ABOUT: &str = "Summarize agent runs by type for this repository";
const MODEL_ABOUT: &str = "Inspect and configure model accounts";
const BUS_ABOUT: &str = "Read and send agent bus messages";
const TOOL_ABOUT: &str = "Inspect and configure agent tools";
const CONFLICT_ABOUT: &str = "Inspect and resolve agent conflict proposals";
const ENV_ABOUT: &str = "Inspect and manage agent environment snapshots";
const ENV_STATUS_ABOUT: &str = "Show the current environment snapshot and cache budget";
const ENV_REBUILD_ABOUT: &str = "Invalidate the current environment snapshot for the next run";
const ENV_PRUNE_ABOUT: &str = "Remove cached agent environment snapshots";
const ENV_HOSTS_ABOUT: &str = "Show repository setup and agent egress hosts and approval digest";
const ENV_APPROVE_HOSTS_ABOUT: &str = "Approve the reviewed setup and agent egress host sets";
const ENV_STATUS_COMMAND: &str = "agent.env.status";
const ENV_REBUILD_COMMAND: &str = "agent.env.rebuild";
const ENV_PRUNE_COMMAND: &str = "agent.env.prune";
const ENV_HOSTS_COMMAND: &str = "agent.env.hosts";
const ENV_APPROVE_HOSTS_COMMAND: &str = "agent.env.approve-hosts";
const START_ABOUT: &str = "Start an agent run from a JSON request";
const SHOW_ABOUT: &str = "Show one agent run";
const OUTPUT_ABOUT: &str = "Read and acknowledge validated run output";
const DETAIL_ABOUT: &str = "Show bounded run steps and artifacts";
const LIST_ABOUT: &str = "List agent runs for this repository";
const REPLAY_ABOUT: &str = "Replay bounded lifecycle events";
const ARTIFACT_ABOUT: &str = "Read a bounded artifact chunk";
const AUTHOR_ABOUT: &str = "Show the author artifact for a run";
const SESSION_ABOUT: &str = "Show the recorded microVM session";
const OWNERS_ABOUT: &str = "List agent worktree ownership";
const OWNER_FIELD_ABOUT: &str = "Read a bounded agent worktree ownership field chunk";
const CANCEL_ABOUT: &str = "Cancel an agent run at an expected revision";
const PAUSE_ABOUT: &str = "Pause an agent run at an expected revision";
const RESUME_ABOUT: &str = "Resume an agent run at an expected revision";
const SNAPSHOT_ABOUT: &str = "Show configured model accounts and capacity";
const POOL_ABOUT: &str = "Show model pool history for a run";
const ADD_ABOUT: &str = "Add a configured model account from JSON";
const REMOVE_ABOUT: &str = "Remove a configured model account";
const REORDER_ABOUT: &str = "Reorder model accounts from a JSON id array";
const ENABLE_ABOUT: &str = "Enable or disable a model account";
const CONCURRENCY_ABOUT: &str = "Set model account concurrency";
const RETENTION_ABOUT: &str = "Inspect and configure model pool history retention";
const RETENTION_SHOW_ABOUT: &str = "Show model pool history retention settings and sweep status";
const RETENTION_SET_ABOUT: &str = "Set model pool history retention from JSON";
const START_COMMAND: &str = "agent.run.start";
const SHOW_COMMAND: &str = "agent.run.show";
const OUTPUT_COMMAND: &str = "agent.run.output";
const DETAIL_COMMAND: &str = "agent.run.detail";
const LIST_COMMAND: &str = "agent.run.list";
const STATS_COMMAND: &str = "agent.stats";
const STATS_REPOSITORY_UNAVAILABLE: &str = "repository unavailable";
const STATS_AMOUNT_NOT_REPORTED: &str = "amount not reported";
const STATS_TOKENS_NOT_REPORTED: &str = "not reported";
const STATS_USD_MICROS: u64 = 1_000_000;
const STATS_USD_MICRO_DIGITS: usize = 6;
const REPLAY_COMMAND: &str = "agent.run.replay";
const ARTIFACT_COMMAND: &str = "agent.run.artifact";
const AUTHOR_COMMAND: &str = "agent.run.author";
const SESSION_COMMAND: &str = "agent.run.session";
pub(crate) const OWNERS_COMMAND: &str = "agent.run.owners";
const OWNER_FIELD_COMMAND: &str = "agent.run.owner-field";
const OWNER_FIELD_UNAVAILABLE: &str = "unavailable";
const OWNER_FIELD_ABSENT: &str = "field unavailable";
const CANCEL_COMMAND: &str = "agent.run.cancel";
const PAUSE_COMMAND: &str = "agent.run.pause";
const RESUME_COMMAND: &str = "agent.run.resume";
const SNAPSHOT_COMMAND: &str = "agent.model.snapshot";
const POOL_COMMAND: &str = "agent.model.pool";
const ADD_COMMAND: &str = "agent.model.add";
const REMOVE_COMMAND: &str = "agent.model.remove";
const REORDER_COMMAND: &str = "agent.model.reorder";
const ENABLE_COMMAND: &str = "agent.model.enable";
const CONCURRENCY_COMMAND: &str = "agent.model.concurrency";
const RETENTION_SHOW_COMMAND: &str = "agent.model.retention.show";
const RETENTION_SET_COMMAND: &str = "agent.model.retention.set";
const POOL_UNAVAILABLE: &str = "unavailable";

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum AgentCommand {
    #[command(about = ENV_ABOUT)]
    Env {
        #[command(subcommand)]
        command: AgentEnvCommand,
    },
    #[command(about = STATS_ABOUT)]
    Stats,
    #[command(about = LEASE_ABOUT)]
    Lease {
        #[command(subcommand)]
        command: AgentLeaseCommand,
    },
    #[command(about = RUN_ABOUT)]
    Run {
        #[command(subcommand)]
        command: RunCommand,
    },
    #[command(about = MODEL_ABOUT)]
    Model {
        #[command(subcommand)]
        command: ModelCommand,
    },
    #[command(about = BUS_ABOUT)]
    Bus {
        #[command(subcommand)]
        command: agent_bus::BusCommand,
    },
    #[command(about = TOOL_ABOUT)]
    Tool {
        #[command(subcommand)]
        command: agent_tool::ToolCommand,
    },
    #[command(about = CONFLICT_ABOUT)]
    Conflict {
        #[command(subcommand)]
        command: agent_conflict::ConflictCommand,
    },
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum AgentEnvCommand {
    #[command(about = ENV_STATUS_ABOUT)]
    Status,
    #[command(about = ENV_REBUILD_ABOUT)]
    Rebuild,
    #[command(about = ENV_PRUNE_ABOUT)]
    Prune,
    #[command(about = ENV_HOSTS_ABOUT)]
    Hosts,
    #[command(about = ENV_APPROVE_HOSTS_ABOUT)]
    ApproveHosts {
        #[arg(long, help = "Digest of the reviewed setup and agent egress host sets")]
        digest: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentEnvStatus {
    configured: bool,
    snapshot_key: Option<String>,
    cached: bool,
    cache: store::AgentEnvironmentCacheStatus,
}

async fn run_env(command: AgentEnvCommand, target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let app_data = data_dir::app_data_dir()?;
    let cache = store::AgentEnvironmentCache::open(&app_data)?;
    match command {
        AgentEnvCommand::Prune => {
            let removed = cache.prune()?;
            return Output::new(
                ENV_PRUNE_COMMAND,
                &removed,
                format!("removed {removed} snapshots"),
            );
        }
        AgentEnvCommand::Status
        | AgentEnvCommand::Rebuild
        | AgentEnvCommand::Hosts
        | AgentEnvCommand::ApproveHosts { .. } => {}
    }
    let repository = local.path();
    let repository_path = repository
        .to_str()
        .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable })?;
    let status = git_engine::get_repository_status(repository_path)?;
    let revision = status
        .head_sha
        .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable })?;
    let repository_id =
        workspace_runtime::repository_scope::repository_identity_from_directory(repository)?;
    if matches!(&command, AgentEnvCommand::Hosts | AgentEnvCommand::ApproveHosts { .. }) {
        let approval_store = store::open_peer_sql_store(&app_data)?;
        let (name, approval) = match command {
            AgentEnvCommand::Hosts => (
                ENV_HOSTS_COMMAND,
                workspace_runtime::agent_environment::agent_host_approval_status(
                    repository_path,
                    &revision,
                    repository_id.as_str(),
                    &app_data,
                    &approval_store,
                )?,
            ),
            AgentEnvCommand::ApproveHosts { digest } => (
                ENV_APPROVE_HOSTS_COMMAND,
                workspace_runtime::agent_environment::approve_agent_host_set(
                    repository_path,
                    &revision,
                    repository_id.as_str(),
                    &app_data,
                    &approval_store,
                    &digest,
                )?,
            ),
            AgentEnvCommand::Status | AgentEnvCommand::Rebuild | AgentEnvCommand::Prune => {
                return Err(Error::AgentRun { reason: AgentRunError::InvalidRequest }.into());
            }
        };
        return Output::new(
            name,
            &approval,
            format!(
                "approved={} digest={:?} setup_hosts={} agent_hosts={}",
                approval.approved,
                approval.host_set_digest.as_deref(),
                approval.setup_hosts.join(","),
                approval.hosts.join(",")
            ),
        );
    }
    let plan = workspace_runtime::agent_environment::runtime_environment_plan(
        repository_path,
        &revision,
        repository_id.as_str(),
        &app_data,
    )?;
    match command {
        AgentEnvCommand::Status => {
            let cached = match plan.as_ref() {
                Some(plan) => cache.contains(&plan.snapshot_key)?,
                None => false,
            };
            let result = AgentEnvStatus {
                configured: plan.is_some(),
                snapshot_key: plan.map(|plan| plan.snapshot_key),
                cached,
                cache: cache.status()?,
            };
            Output::new(
                ENV_STATUS_COMMAND,
                &result,
                format!(
                    "configured={} cached={} entries={} bytes={}",
                    result.configured, result.cached, result.cache.entries, result.cache.bytes
                ),
            )
        }
        AgentEnvCommand::Rebuild => {
            let plan = plan.ok_or(Error::AgentRun {
                reason: AgentRunError::EnvironmentConfigurationInvalid,
            })?;
            cache.rebuild(&plan.snapshot_key)?;
            Output::new(
                ENV_REBUILD_COMMAND,
                &plan.snapshot_key,
                format!("snapshot {} invalidated", plan.snapshot_key),
            )
        }
        AgentEnvCommand::Prune => {
            let removed = cache.prune()?;
            Output::new(ENV_PRUNE_COMMAND, &removed, format!("removed {removed} snapshots"))
        }
        AgentEnvCommand::Hosts | AgentEnvCommand::ApproveHosts { .. } => {
            Err(Error::AgentRun { reason: AgentRunError::InvalidRequest }.into())
        }
    }
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum RunCommand {
    #[command(about = STATS_ABOUT)]
    Stats,
    #[command(about = START_ABOUT)]
    Start {
        #[arg(long, value_name = JSON_VALUE, value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
        #[arg(long, value_parser = crate::parse_text, help = "Model ID for this run; overrides the configured CLI default")]
        model: Option<String>,
    },
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
    },
    #[command(about = OUTPUT_ABOUT)]
    Output {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
    },
    #[command(about = DETAIL_ABOUT)]
    Detail {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
        #[arg(long, help = "Return steps after this sequence number")]
        after_step_sequence: Option<u64>,
        #[arg(long, value_parser = crate::parse_text, help = "Return artifacts after this ID")]
        after_artifact_id: Option<String>,
        #[arg(long, default_value_t = PAGE_LIMIT, help = "Maximum number of entries to return")]
        limit: u32,
    },
    #[command(about = LIST_ABOUT)]
    List {
        #[arg(long, value_parser = crate::parse_text, help = "Continuation cursor from the previous page")]
        cursor: Option<String>,
        #[arg(long, default_value_t = PAGE_LIMIT, help = "Maximum number of entries to return")]
        limit: u32,
    },
    #[command(about = REPLAY_ABOUT)]
    Replay {
        #[arg(long, default_value_t = 0, help = "Return events after this sequence number")]
        since_sequence: u64,
    },
    #[command(about = ARTIFACT_ABOUT)]
    Artifact {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
        #[arg(value_parser = crate::parse_text, help = "Run artifact to read")]
        artifact_id: String,
        #[arg(long, default_value_t = 0, help = "Number of entries to skip")]
        offset: u64,
        #[arg(long, default_value_t = ARTIFACT_CHUNK_BYTES, help = "Maximum output bytes to return")]
        max_bytes: u32,
    },
    #[command(about = AUTHOR_ABOUT)]
    Author {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
    },
    #[command(about = SESSION_ABOUT)]
    Session {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
    },
    #[command(about = OWNERS_ABOUT)]
    Owners {
        #[arg(long, value_parser = crate::parse_text, help = "Continuation cursor from the previous page")]
        cursor: Option<String>,
    },
    #[command(about = OWNER_FIELD_ABOUT)]
    OwnerField {
        #[arg(long, value_parser = crate::parse_text, help = "Continuation cursor from the previous page")]
        cursor: String,
        #[arg(long, help = "Owner field to read")]
        field: OwnershipField,
        #[arg(long, default_value_t = 0, help = "Number of entries to skip")]
        offset: usize,
        #[arg(long, value_parser = crate::parse_text, help = "Revision to read or match")]
        revision: Option<String>,
    },
    #[command(about = CANCEL_ABOUT)]
    Cancel {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
        #[arg(long, help = "Revision to read or match")]
        revision: u64,
    },
    #[command(about = PAUSE_ABOUT)]
    Pause {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
        #[arg(long, help = "Revision to read or match")]
        revision: u64,
    },
    #[command(about = RESUME_ABOUT)]
    Resume {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
        #[arg(long, help = "Revision to read or match")]
        revision: u64,
    },
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum ModelCommand {
    #[command(about = SNAPSHOT_ABOUT)]
    Snapshot,
    #[command(about = POOL_ABOUT)]
    Pool {
        #[arg(value_parser = crate::parse_text, help = "Agent run to inspect or control")]
        run_id: String,
    },
    #[command(about = RETENTION_ABOUT)]
    Retention {
        #[command(subcommand)]
        command: RetentionCommand,
    },
    #[command(about = ADD_ABOUT)]
    Add {
        #[arg(long, value_name = JSON_VALUE, value_parser = crate::parse_text, help = "JSON model account profile to add")]
        profile: String,
        #[arg(long, value_parser = crate::parse_text, help = "Revision to read or match")]
        revision: String,
    },
    #[command(about = REMOVE_ABOUT)]
    Remove {
        #[arg(value_parser = crate::parse_text, help = "Model account to change")]
        account_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Revision to read or match")]
        revision: String,
    },
    #[command(about = REORDER_ABOUT)]
    Reorder {
        #[arg(long, value_name = JSON_VALUE, value_parser = crate::parse_text, help = "JSON account IDs in priority order")]
        account_ids: String,
        #[arg(long, value_parser = crate::parse_text, help = "Revision to read or match")]
        revision: String,
    },
    #[command(about = ENABLE_ABOUT)]
    Enable {
        #[arg(value_parser = crate::parse_text, help = "Model account to change")]
        account_id: String,
        #[arg(long, action = clap::ArgAction::Set, help = "Whether the model account is enabled")]
        enabled: bool,
        #[arg(long, value_parser = crate::parse_text, help = "Revision to read or match")]
        revision: String,
    },
    #[command(about = CONCURRENCY_ABOUT)]
    Concurrency {
        #[arg(value_parser = crate::parse_text, help = "Model account to change")]
        account_id: String,
        #[arg(long, help = "Maximum concurrent runs for this account")]
        cap: usize,
        #[arg(long, value_parser = crate::parse_text, help = "Revision to read or match")]
        revision: String,
    },
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum RetentionCommand {
    #[command(about = RETENTION_SHOW_ABOUT)]
    Show,
    #[command(about = RETENTION_SET_ABOUT)]
    Set {
        #[arg(long, value_name = JSON_VALUE, value_parser = crate::parse_text, help = "JSON model pool history retention settings")]
        settings: String,
    },
}

pub async fn run(command: AgentCommand, target: &Target) -> Result<Output, Failure> {
    let command = match command {
        AgentCommand::Env { command } => return run_env(command, target).await,
        AgentCommand::Run { command } => command,
        AgentCommand::Stats => RunCommand::Stats,
        AgentCommand::Lease { command } => return run_lease(command, target).await,
        AgentCommand::Tool { command } => return agent_tool::run(command, target).await,
        AgentCommand::Conflict { command } => return agent_conflict::run(command, target).await,
        AgentCommand::Bus { .. } | AgentCommand::Model { .. } => {
            return Err(Error::Validation { reason: AGENT_MODEL_ONLY.to_owned() }.into());
        }
    };
    let local = match target {
        Target::Local(local) => local.as_ref(),
        Target::Remote(_) => return run_remote(command, target).await,
    };
    if matches!(
        &command,
        RunCommand::Start { .. }
            | RunCommand::Show { .. }
            | RunCommand::Detail { .. }
            | RunCommand::Output { .. }
            | RunCommand::List { .. }
            | RunCommand::Stats
            | RunCommand::Replay { .. }
            | RunCommand::Pause { .. }
            | RunCommand::Resume { .. }
            | RunCommand::Cancel { .. }
    ) {
        let discovered = Remote::discover_for_repository(local.path()).await;
        let discovered = match discovered {
            Ok(discovered) => discovered,
            Err(error) if matches!(&command, RunCommand::Stats) && stats_loss(&error) => {
                return stats_unavailable();
            }
            Err(error) => return Err(error),
        };
        match discovered {
            Some(remote) => return run_remote(command, &Target::Remote(Box::new(remote))).await,
            None if matches!(&command, RunCommand::Stats) => {
                return stats_unavailable();
            }
            None if matches!(
                &command,
                RunCommand::Start { .. }
                    | RunCommand::Show { .. }
                    | RunCommand::Detail { .. }
                    | RunCommand::Output { .. }
                    | RunCommand::List { .. }
                    | RunCommand::Replay { .. }
            ) =>
            {
                return Err(host_unavailable());
            }
            None => {}
        }
    }
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    let queued_cancel = match &command {
        RunCommand::Resume { run_id, .. } => {
            admit_run(local, store.as_ref(), run_id_value(run_id.clone())?).await?;
            return Err(host_unavailable());
        }
        RunCommand::Cancel { run_id, revision } | RunCommand::Pause { run_id, revision } => {
            let record = admit_run(local, store.as_ref(), run_id_value(run_id.clone())?).await?;
            let needs_live_handle = record.run.revision == *revision
                && matches!(
                    (&command, record.run.state),
                    (RunCommand::Pause { .. }, RunState::Running | RunState::Pausing)
                        | (
                            RunCommand::Cancel { .. },
                            RunState::Preparing
                                | RunState::Running
                                | RunState::Pausing
                                | RunState::Cancelling
                                | RunState::RecoveryBlocked
                        )
                );
            if needs_live_handle
                || record.run.revision == *revision
                    && matches!(&command, RunCommand::Cancel { .. })
                    && record.run.state == RunState::Queued
                    && record.owner_instance_id.is_some()
            {
                return Err(host_unavailable());
            }
            if matches!(&command, RunCommand::Cancel { .. }) && record.run.state == RunState::Queued
            {
                Some(record)
            } else {
                None
            }
        }
        _ => None,
    };
    let registry = store.load_configured_account_registry()?;
    let leases = agents::LeaseService::new(
        DEFAULT_RUN_CAPACITY,
        Arc::new(agents::SystemLeaseClock::default()),
    )
    .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let services = if registry.accounts().is_empty() {
        RunServices::new_isolated_no_accounts(
            local.scope(),
            Arc::clone(&store),
            GitScheduler::new(Default::default())?,
            Arc::new(leases),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::from_host_environment(),
        )?
    } else {
        RunServices::new_isolated(
            local.scope(),
            Arc::clone(&store),
            GitScheduler::new(Default::default())?,
            Arc::new(leases),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::from_host_environment(),
        )?
    }
    .with_history_root(root.clone());
    if let (Some(record), RunCommand::Cancel { revision, .. }) = (queued_cancel, &command) {
        let run = cancel_headless_queued(record, store.as_ref(), &services, *revision).await?;
        return run_output(CANCEL_COMMAND, &run);
    }
    run_with_services(command, local, store, root, &services).await
}

fn parse_run_request(request: &str, model: Option<String>) -> Result<AgentRunRequest, Failure> {
    let mut request: AgentRunRequest = parse_payload(request, REQUEST_INVALID)?;
    if let Some(model) = model {
        request.input = request.input.with_provider_model(ModelField::new(model)?);
    }
    Ok(request)
}

async fn run_remote(command: RunCommand, target: &Target) -> Result<Output, Failure> {
    let (name, operation) = match command {
        RunCommand::Start { request, model } => {
            (START_COMMAND, AgentRunOperation::Start(Box::new(parse_run_request(&request, model)?)))
        }
        RunCommand::Show { run_id } => {
            (SHOW_COMMAND, AgentRunOperation::Show { run_id: run_id_value(run_id)? })
        }
        RunCommand::Detail { run_id, after_step_sequence, after_artifact_id, limit } => (
            DETAIL_COMMAND,
            AgentRunOperation::Detail {
                run_id: run_id_value(run_id)?,
                after_step_sequence,
                after_artifact_id,
                limit,
            },
        ),
        RunCommand::Output { run_id } => {
            (OUTPUT_COMMAND, AgentRunOperation::ReadOutput { run_id: run_id_value(run_id)? })
        }
        RunCommand::List { cursor, limit } => {
            (LIST_COMMAND, AgentRunOperation::List { cursor, limit })
        }
        RunCommand::Stats => (STATS_COMMAND, AgentRunOperation::Stats),
        RunCommand::Replay { since_sequence } => {
            (REPLAY_COMMAND, AgentRunOperation::Replay { since_sequence })
        }
        RunCommand::Pause { run_id, revision } => (
            PAUSE_COMMAND,
            AgentRunOperation::Pause {
                run_id: run_id_value(run_id)?,
                revision,
                expected_fence: None,
            },
        ),
        RunCommand::Resume { run_id, revision } => (
            RESUME_COMMAND,
            AgentRunOperation::Resume {
                run_id: run_id_value(run_id)?,
                revision,
                expected_fence: None,
            },
        ),
        RunCommand::Cancel { run_id, revision } => (
            CANCEL_COMMAND,
            AgentRunOperation::Cancel {
                run_id: run_id_value(run_id)?,
                revision,
                expected_fence: None,
            },
        ),
        RunCommand::Artifact { .. }
        | RunCommand::Author { .. }
        | RunCommand::Session { .. }
        | RunCommand::Owners { .. }
        | RunCommand::OwnerField { .. } => return Err(remote_unavailable()),
    };
    let result = match target.agent_run(operation).await {
        Ok(result) => result,
        Err(error) if name == STATS_COMMAND && stats_loss(&error) => return stats_unavailable(),
        Err(error) => return Err(error),
    };
    match result {
        AgentRunResult::Run(run) => run_output(name, &run),
        AgentRunResult::Detail(detail) => {
            bounded_output(DETAIL_COMMAND, &detail, detail_text(&detail))
        }
        AgentRunResult::Output(output) => validated_output(&output),
        AgentRunResult::List(page) => list_output(page),
        AgentRunResult::Stats(stats) => stats_output(&stats),
        AgentRunResult::Replay(replay) => replay_output(&replay),
    }
}

fn list_output(page: AgentRunPage) -> Result<Output, Failure> {
    let page = bounded_run_page(page)?;
    let text = page.rows().iter().take(MAX_HUMAN_ROWS).map(run_line).collect::<Vec<_>>().join("\n");
    bounded_output(LIST_COMMAND, &page, paged_text(text, page.next_cursor()))
}

fn stats_output(stats: &RepositoryAgentRunStatsOutcome) -> Result<Output, Failure> {
    let text = match stats {
        RepositoryAgentRunStatsOutcome::Ready(ready) => ready
            .by_agent_type
            .iter()
            .map(|row| {
                format!(
                    "{:?}\t{} runs\t{} completed\t{} failed\t{} cancelled\t{} ms\t{} input tokens\t{} output tokens\t{} cached input tokens\t{} cache creation tokens\t{} / {} runs reported usage\t{}",
                    row.kind,
                    row.run_count,
                    row.completed_count,
                    row.failed_count,
                    row.cancelled_count,
                    row.total_duration_ms,
                    reported_tokens(row.input_tokens),
                    reported_tokens(row.output_tokens),
                    reported_tokens(row.cached_input_tokens),
                    reported_tokens(row.cache_creation_input_tokens),
                    row.measured_usage_count,
                    row.run_count,
                    match row.cost_micros_usd {
                        Some(cost) => format!(
                            "${}.{:0width$} USD ({} / {} runs reported an amount)",
                            cost / STATS_USD_MICROS,
                            cost % STATS_USD_MICROS,
                            row.measured_cost_count,
                            row.run_count,
                            width = STATS_USD_MICRO_DIGITS
                        ),
                        None => STATS_AMOUNT_NOT_REPORTED.to_owned(),
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        RepositoryAgentRunStatsOutcome::RepositoryUnavailable => {
            STATS_REPOSITORY_UNAVAILABLE.to_owned()
        }
    };
    bounded_output(STATS_COMMAND, stats, text)
}

fn reported_tokens(tokens: Option<u64>) -> String {
    match tokens {
        Some(tokens) => tokens.to_string(),
        None => STATS_TOKENS_NOT_REPORTED.to_owned(),
    }
}

pub(crate) fn stats_unavailable() -> Result<Output, Failure> {
    stats_output(&RepositoryAgentRunStatsOutcome::RepositoryUnavailable)
}

pub fn stats_loss(error: &Failure) -> bool {
    shared_errors::is_repository_unavailable_code(error.code())
        || error.code() == Error::RemotePeerClosed.code()
        || error.code() == Error::RemoteSessionUnavailable.code()
}

fn validated_output(output: &AgentRunOutput) -> Result<Output, Failure> {
    Output::new(OUTPUT_COMMAND, output, output.text().as_str().to_owned())
}

fn replay_output(replay: &shared_types::agent_runtime::AgentRunReplay) -> Result<Output, Failure> {
    let text = replay
        .events
        .iter()
        .take(MAX_HUMAN_ROWS)
        .map(|event| {
            format!("{}\t{}\t{:?}\t{}", event.sequence, event.run_id, event.state, event.revision)
        })
        .collect::<Vec<_>>()
        .join("\n");
    bounded_output(REPLAY_COMMAND, replay, text)
}

pub async fn cancel_headless_queued(
    record: store::AgentRunRecord,
    store: &SqlStore,
    services: &RunServices,
    revision: u64,
) -> Result<AgentRun, Failure> {
    if record.run.state != RunState::Queued
        || record.run.revision == revision && record.owner_instance_id.is_some()
    {
        return Err(host_unavailable());
    }
    let run_id = record.run.run_id;
    match services.cancel(run_id, revision).await {
        Ok(run) => Ok(run),
        Err(error @ Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } })
        | Err(error @ Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
        | Err(error @ Error::AgentRun { reason: AgentRunError::AlreadyAdmitted { .. } }) => {
            let current = store.get_agent_run(run_id).await?;
            if current.owner_instance_id.is_some() {
                Err(host_unavailable())
            } else {
                Err(error.into())
            }
        }
        Err(error) => Err(error.into()),
    }
}

pub async fn run_with_services(
    command: RunCommand,
    local: &Local,
    store: Arc<SqlStore>,
    root: PathBuf,
    services: &RunServices,
) -> Result<Output, Failure> {
    let repository = repository_path(local)?;
    let history = AgentHistoryService::new(Arc::clone(&store), root);
    match command {
        RunCommand::Start { request, model } => {
            let request = parse_run_request(&request, model)?;
            if request.repository_path != repository {
                return Err(Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() }.into());
            }
            let run = gitvane_core::agent_run_setup::submit_agent_run(services, request).await?;
            run_output(START_COMMAND, &run)
        }
        RunCommand::Show { run_id } => {
            let run_id = run_id_value(run_id)?;
            admit_run(local, store.as_ref(), run_id).await?;
            let run = services.get(run_id).await?;
            run_output(SHOW_COMMAND, &run)
        }
        RunCommand::Output { run_id } => {
            let run_id = run_id_value(run_id)?;
            admit_run(local, store.as_ref(), run_id).await?;
            let output = services.read_validated_output(run_id).await?;
            validated_output(&output)
        }
        RunCommand::Detail { run_id, after_step_sequence, after_artifact_id, limit } => {
            let run_id = run_id_value(run_id)?;
            admit_run(local, store.as_ref(), run_id).await?;
            services.get(run_id).await?;
            let detail =
                history.detail(run_id, after_step_sequence, after_artifact_id, limit).await?;
            bounded_output(DETAIL_COMMAND, &detail, detail_text(&detail))
        }
        RunCommand::List { cursor, limit } => {
            let page = services.list(repository, cursor, limit).await?;
            list_output(page)
        }
        RunCommand::Stats => {
            let stats =
                workspace_runtime::agent_stats::repository_agent_run_stats(services, repository)
                    .await?;
            stats_output(&stats)
        }
        RunCommand::Replay { since_sequence } => {
            let replay = services.replay_events_since(repository, since_sequence).await?;
            replay_output(&replay)
        }
        RunCommand::Artifact { run_id, artifact_id, offset, max_bytes } => {
            let run_id = run_id_value(run_id)?;
            admit_run(local, store.as_ref(), run_id).await?;
            if max_bytes == 0 || max_bytes > ARTIFACT_CHUNK_BYTES {
                return Err(
                    Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest }.into()
                );
            }
            services.get(run_id).await?;
            if store.agent_artifact_run_id(artifact_id.clone()).await? != run_id {
                return Err(Error::AgentHistory {
                    reason: AgentHistoryRejection::ArtifactMissing { artifact_id },
                }
                .into());
            }
            let chunk = history.artifact_chunk(artifact_id, offset, max_bytes).await?;
            let text = format!(
                "{}\t{}\t{} bytes\teof={}",
                field(&chunk.artifact_id),
                chunk.offset,
                chunk.bytes.len(),
                chunk.eof
            );
            bounded_output(ARTIFACT_COMMAND, &chunk, text)
        }
        RunCommand::Author { run_id } => {
            let run_id = run_id_value(run_id)?;
            let record = store.get_agent_run(run_id).await?;
            if Path::new(&record.run.repository_id) != local.common_directory() {
                return Err(Error::RepositoryNotInSession { path: None }.into());
            }
            let artifact = services.get_author_artifact(run_id).await?;
            bounded_output(AUTHOR_COMMAND, &artifact, field(&format!("{artifact:?}")))
        }
        RunCommand::Session { run_id } => {
            let run_id = run_id_value(run_id)?;
            admit_run(local, store.as_ref(), run_id).await?;
            let session = services.get_session_description(run_id).await?;
            let text = format!("{}\t{:?}", session.run_id, session.state);
            bounded_output(SESSION_COMMAND, &session, text)
        }
        RunCommand::Owners { cursor } => {
            let owners = services.list_worktree_ownership(repository).await?;
            owners_output(owners, cursor)
        }
        RunCommand::OwnerField { cursor, field, offset, revision } => {
            let owners = services.list_worktree_ownership(repository).await?;
            owner_field_output(owners, cursor, field, offset, revision)
        }
        RunCommand::Cancel { run_id, revision } => {
            let run_id = run_id_value(run_id)?;
            admit_run(local, store.as_ref(), run_id).await?;
            let run = services.cancel(run_id, revision).await?;
            run_output(CANCEL_COMMAND, &run)
        }
        RunCommand::Pause { run_id, revision } => {
            let run_id = run_id_value(run_id)?;
            admit_run(local, store.as_ref(), run_id).await?;
            let run = services.pause(run_id, revision).await?;
            run_output(PAUSE_COMMAND, &run)
        }
        RunCommand::Resume { run_id, revision } => {
            let run_id = run_id_value(run_id)?;
            admit_run(local, store.as_ref(), run_id).await?;
            let run = services.resume(run_id, revision).await?;
            run_output(RESUME_COMMAND, &run)
        }
    }
}

pub async fn model(command: ModelCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() {
        return Err(remote_unavailable());
    }
    let target = if matches!(&command, ModelCommand::Pool { .. }) {
        Some(Target::open(global).await?)
    } else {
        None
    };
    let local = match target.as_ref() {
        Some(Target::Local(local)) => Some(local.as_ref()),
        Some(Target::Remote(_)) => return Err(remote_unavailable()),
        None => None,
    };
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    model_with_store(command, store, &root, local).await
}

pub(crate) fn host_unavailable() -> Failure {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: PERSISTENT_AGENT_RUN_HOST.to_owned(),
        },
    }
    .into()
}

async fn admit_run(
    local: &Local,
    store: &SqlStore,
    run_id: AgentRunId,
) -> Result<store::AgentRunRecord, Failure> {
    let record = store.get_agent_run(run_id).await?;
    let admission = local.admission()?;
    if Path::new(&record.run.repository_id) != admission.common() {
        return Err(Error::RepositoryNotInSession { path: None }.into());
    }
    Ok(record)
}

fn remote_unavailable() -> Failure {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: AGENT_REMOTE_UNAVAILABLE.to_owned(),
        },
    }
    .into()
}

pub async fn model_with_store(
    command: ModelCommand,
    store: Arc<SqlStore>,
    root: &Path,
    local: Option<&Local>,
) -> Result<Output, Failure> {
    let profile_root = model_providers::model_provider_profile_root(root);
    let (name, snapshot) = match command {
        ModelCommand::Snapshot => {
            (SNAPSHOT_COMMAND, model_providers::snapshot_with_probe(store, &profile_root).await?)
        }
        ModelCommand::Pool { run_id } => {
            let run_id = run_id_value(run_id)?;
            let local = local.ok_or_else(host_unavailable)?;
            admit_run(local, store.as_ref(), run_id).await?;
            let pool = model_providers::pool_observability(store, run_id).await?;
            let text = pool_text(&pool);
            return bounded_output(POOL_COMMAND, &pool, text);
        }
        ModelCommand::Retention { command: RetentionCommand::Show } => {
            let outcome = store.load_pool_history_retention_outcome()?;
            return bounded_output(RETENTION_SHOW_COMMAND, &outcome, retention_text(&outcome));
        }
        ModelCommand::Retention { command: RetentionCommand::Set { settings } } => {
            let settings: PoolHistoryRetentionSettings =
                parse_payload(&settings, RETENTION_INVALID)?;
            let settings = store::validate_pool_history_retention(settings)?;
            let outcome =
                workspace_runtime::agent_history::configure_pool_history_retention_and_wait(
                    store,
                    Ok(root.to_path_buf()),
                    settings,
                )
                .await?;
            return bounded_output(RETENTION_SET_COMMAND, &outcome, retention_text(&outcome));
        }
        ModelCommand::Add { profile, revision } => {
            let profile: AccountProfile = parse_payload(&profile, PROFILE_INVALID)?;
            (
                ADD_COMMAND,
                model_providers::mutate_with_probe(
                    store,
                    &profile_root,
                    revision,
                    AccountRegistryMutation::Add(profile),
                )
                .await?,
            )
        }
        ModelCommand::Remove { account_id, revision } => (
            REMOVE_COMMAND,
            model_providers::mutate_with_probe(
                store,
                &profile_root,
                revision,
                AccountRegistryMutation::Remove(account_id_value(account_id)?),
            )
            .await?,
        ),
        ModelCommand::Reorder { account_ids, revision } => {
            let ids: Vec<String> = parse_payload(&account_ids, ORDER_INVALID)?;
            let ids = ids.into_iter().map(account_id_value).collect::<Result<Vec<_>, _>>()?;
            (
                REORDER_COMMAND,
                model_providers::mutate_with_probe(
                    store,
                    &profile_root,
                    revision,
                    AccountRegistryMutation::Reorder(ids),
                )
                .await?,
            )
        }
        ModelCommand::Enable { account_id, enabled, revision } => (
            ENABLE_COMMAND,
            model_providers::mutate_with_probe(
                store,
                &profile_root,
                revision,
                AccountRegistryMutation::SetEnabled {
                    account: account_id_value(account_id)?,
                    enabled,
                },
            )
            .await?,
        ),
        ModelCommand::Concurrency { account_id, cap, revision } => (
            CONCURRENCY_COMMAND,
            model_providers::mutate_with_probe(
                store,
                &profile_root,
                revision,
                AccountRegistryMutation::SetConcurrency {
                    account: account_id_value(account_id)?,
                    concurrency_cap: cap,
                },
            )
            .await?,
        ),
    };
    bounded_output(name, &snapshot, model_text(&snapshot))
}

fn parse_payload<T: DeserializeOwned>(payload: &str, label: &str) -> Result<T, Failure> {
    crate::commands::json_payload::parse(
        payload,
        label,
        Some((MAX_JSON_INPUT_BYTES, INPUT_TOO_LARGE)),
    )
    .map_err(Failure::from)
}

fn repository_path(local: &Local) -> Result<String, Failure> {
    local
        .path()
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() }.into())
}

fn run_id_value(value: String) -> Result<AgentRunId, Failure> {
    AgentRunId::try_from(value).map_err(Failure::from)
}

fn account_id_value(value: String) -> Result<AccountId, Failure> {
    AccountId::try_from(value).map_err(|reason| Error::AccountRegistry { reason }.into())
}

fn field(value: &str) -> String {
    views::sanitize(&value.chars().take(MAX_HUMAN_FIELD_CHARS).collect::<String>())
}

fn run_line(run: &AgentRun) -> String {
    let isolation = if run.required_isolation == IsolationClass::OsSandbox
        || run.actual_isolation == Some(IsolationClass::OsSandbox)
    {
        OS_SANDBOX_WEAKER_LABEL
    } else {
        ""
    };
    format!(
        "{}\t{:?}\t{:?}\t{}\t{}{}",
        run.run_id,
        run.kind,
        run.state,
        run.revision,
        run.worktree_path.as_deref().map_or_else(String::new, field),
        isolation,
    )
}

fn run_output(name: &'static str, run: &AgentRun) -> Result<Output, Failure> {
    bounded_output(name, run, run_line(run))
}

fn bounded_run_page(page: AgentRunPage) -> Result<AgentRunPage, Failure> {
    let (mut rows, mut next_cursor) = page.into_parts();
    loop {
        let page = AgentRunPage::new(rows, next_cursor)?;
        if serialized_result_size(&page)? <= MAX_JSON_RESULT_BYTES {
            return Ok(page);
        }
        let (mut current, _) = page.into_parts();
        current.pop();
        let last = current.last().ok_or_else(result_too_large)?;
        next_cursor = Some(format!("{}{RUN_CURSOR_SEPARATOR}{}", last.created_at_ms, last.run_id));
        rows = current;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum OwnershipField {
    Path,
    BranchName,
    HeadOid,
    LockReason,
    OwnerRepositoryId,
    OwnerWorktreePath,
}

impl OwnershipField {
    fn value(self, ownership: &AgentWorktreeOwnership) -> Option<&str> {
        match self {
            Self::Path => Some(&ownership.worktree.path),
            Self::BranchName => ownership.worktree.branch_name.as_deref(),
            Self::HeadOid => ownership.worktree.head_oid.as_deref(),
            Self::LockReason => ownership.worktree.lock_reason.as_deref(),
            Self::OwnerRepositoryId => {
                ownership.owner.as_ref().map(|owner| owner.repository_id.as_str())
            }
            Self::OwnerWorktreePath => {
                ownership.owner.as_ref().map(|owner| owner.worktree_path.as_str())
            }
        }
    }

    fn value_mut(self, ownership: &mut AgentWorktreeOwnership) -> Option<&mut String> {
        match self {
            Self::Path => Some(&mut ownership.worktree.path),
            Self::BranchName => ownership.worktree.branch_name.as_mut(),
            Self::HeadOid => ownership.worktree.head_oid.as_mut(),
            Self::LockReason => ownership.worktree.lock_reason.as_mut(),
            Self::OwnerRepositoryId => {
                ownership.owner.as_mut().map(|owner| &mut owner.repository_id)
            }
            Self::OwnerWorktreePath => {
                ownership.owner.as_mut().map(|owner| &mut owner.worktree_path)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnershipRow {
    #[serde(flatten)]
    pub ownership: AgentWorktreeOwnership,
    pub truncated_fields: Vec<OwnershipField>,
    pub path_cursor: String,
}

impl OwnershipRow {
    pub(crate) fn shrink_for_mcp(&mut self) -> bool {
        let mut candidates = vec![(OwnershipField::Path, self.ownership.worktree.path.len())];
        for field in [
            OwnershipField::BranchName,
            OwnershipField::HeadOid,
            OwnershipField::LockReason,
            OwnershipField::OwnerRepositoryId,
            OwnershipField::OwnerWorktreePath,
        ] {
            if let Some(value) = field.value(&self.ownership) {
                candidates.push((field, value.len()));
            }
        }
        let Some((field, size)) = candidates.into_iter().max_by_key(|(_, size)| *size) else {
            return false;
        };
        if size == 0 {
            return false;
        }
        let Some(value) = field.value_mut(&mut self.ownership) else {
            return false;
        };
        let mut end = size / MCP_FIELD_SHRINK_DIVISOR;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
        if !self.truncated_fields.contains(&field) {
            self.truncated_fields.push(field);
        }
        true
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "value")]
pub enum OwnershipPage {
    AvailablePage {
        rows: Vec<OwnershipRow>,
        #[serde(rename = "nextCursor")]
        next_cursor: Option<String>,
    },
    RepositoryUnavailable {
        #[serde(rename = "repositoryPath")]
        repository_path: String,
    },
    CursorChanged,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "value")]
pub enum OwnershipFieldResult {
    Available {
        chunk: String,
        revision: String,
        #[serde(rename = "nextOffset")]
        next_offset: Option<usize>,
    },
    RepositoryUnavailable {
        #[serde(rename = "repositoryPath")]
        repository_path: String,
    },
    WorktreeUnavailable,
    FieldUnavailable {
        field: OwnershipField,
    },
    Changed {
        field: OwnershipField,
    },
}

pub fn owners_output(
    snapshot: AgentWorktreeOwnershipSnapshot,
    cursor: Option<String>,
) -> Result<Output, Failure> {
    let mut rows = match snapshot {
        AgentWorktreeOwnershipSnapshot::Available { rows } => rows,
        AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { repository_path } => {
            let text = format!("unavailable\t{}", field(&repository_path));
            return bounded_output(
                OWNERS_COMMAND,
                &OwnershipPage::RepositoryUnavailable { repository_path },
                text,
            );
        }
    };
    let path = cursor.as_deref().map(validate_ownership_cursor).transpose()?;
    rows.sort_by(|left, right| left.worktree.path.cmp(&right.worktree.path));
    let total = rows.len();
    let start = match path {
        Some(value) => {
            match rows.iter().rposition(|row| encode_ownership_cursor(&row.worktree.path) == value)
            {
                Some(index) => index + 1,
                None => {
                    return bounded_output(
                        OWNERS_COMMAND,
                        &OwnershipPage::CursorChanged,
                        OWNER_FIELD_UNAVAILABLE.to_owned(),
                    );
                }
            }
        }
        None => 0,
    };
    let mut rows = rows
        .into_iter()
        .skip(start)
        .take(MAX_HUMAN_ROWS)
        .map(bounded_ownership_row)
        .collect::<Vec<_>>();
    loop {
        let end = start + rows.len();
        let next_cursor = if end < total {
            Some(rows.last().ok_or_else(result_too_large)?.path_cursor.clone())
        } else {
            None
        };
        let page =
            OwnershipPage::AvailablePage { rows: rows.clone(), next_cursor: next_cursor.clone() };
        if serialized_result_size(&page)? <= MAX_JSON_RESULT_BYTES {
            let text = rows
                .iter()
                .map(|row| {
                    format!(
                        "{}\t{}",
                        field(&row.ownership.worktree.path),
                        row.ownership
                            .owner
                            .as_ref()
                            .map_or_else(String::new, |owner| owner.run_id.to_hex())
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            return bounded_output(OWNERS_COMMAND, &page, paged_text(text, next_cursor.as_deref()));
        }
        rows.pop();
        if rows.is_empty() {
            return Err(result_too_large());
        }
    }
}

fn bounded_ownership_row(mut ownership: AgentWorktreeOwnership) -> OwnershipRow {
    let path_cursor = encode_ownership_cursor(&ownership.worktree.path);
    let mut truncated_fields = Vec::new();
    truncate_ownership_field(
        &mut ownership.worktree.path,
        OwnershipField::Path,
        &mut truncated_fields,
    );
    for (field, value) in [
        (OwnershipField::BranchName, &mut ownership.worktree.branch_name),
        (OwnershipField::HeadOid, &mut ownership.worktree.head_oid),
        (OwnershipField::LockReason, &mut ownership.worktree.lock_reason),
    ] {
        if let Some(value) = value {
            truncate_ownership_field(value, field, &mut truncated_fields);
        }
    }
    if let Some(owner) = &mut ownership.owner {
        truncate_ownership_field(
            &mut owner.repository_id,
            OwnershipField::OwnerRepositoryId,
            &mut truncated_fields,
        );
        truncate_ownership_field(
            &mut owner.worktree_path,
            OwnershipField::OwnerWorktreePath,
            &mut truncated_fields,
        );
    }
    OwnershipRow { ownership, truncated_fields, path_cursor }
}

fn truncate_ownership_field(
    value: &mut String,
    field: OwnershipField,
    truncated_fields: &mut Vec<OwnershipField>,
) {
    if value.len() <= MAX_OWNERSHIP_FIELD_BYTES {
        return;
    }
    let mut end = MAX_OWNERSHIP_FIELD_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
    truncated_fields.push(field);
}

fn encode_ownership_cursor(path: &str) -> String {
    format!("{OWNERS_CURSOR_PREFIX}{:x}", Sha256::digest(path.as_bytes()))
}

fn validate_ownership_cursor(cursor: &str) -> Result<&str, Failure> {
    let invalid = || Error::Validation { reason: OWNERS_CURSOR_INVALID.to_owned() };
    let encoded = cursor.strip_prefix(OWNERS_CURSOR_PREFIX).ok_or_else(invalid)?;
    if encoded.len() != SHA256_HEX_BYTES
        || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(invalid().into());
    }
    Ok(cursor)
}

pub fn owner_field_output(
    snapshot: AgentWorktreeOwnershipSnapshot,
    cursor: String,
    selected_field: OwnershipField,
    offset: usize,
    revision: Option<String>,
) -> Result<Output, Failure> {
    let rows = match snapshot {
        AgentWorktreeOwnershipSnapshot::Available { rows } => rows,
        AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { repository_path } => {
            let text = format!("{OWNER_FIELD_UNAVAILABLE}\t{}", field(&repository_path));
            return bounded_output(
                OWNER_FIELD_COMMAND,
                &OwnershipFieldResult::RepositoryUnavailable { repository_path },
                text,
            );
        }
    };
    validate_ownership_cursor(&cursor)?;
    let row =
        match rows.into_iter().find(|row| encode_ownership_cursor(&row.worktree.path) == cursor) {
            Some(row) => row,
            _ => {
                return bounded_output(
                    OWNER_FIELD_COMMAND,
                    &OwnershipFieldResult::WorktreeUnavailable,
                    OWNER_FIELD_UNAVAILABLE.to_owned(),
                );
            }
        };
    let Some(value) = selected_field.value(&row) else {
        if offset > 0 || revision.is_some() {
            return bounded_output(
                OWNER_FIELD_COMMAND,
                &OwnershipFieldResult::Changed { field: selected_field },
                OWNER_FIELD_UNAVAILABLE.to_owned(),
            );
        }
        return bounded_output(
            OWNER_FIELD_COMMAND,
            &OwnershipFieldResult::FieldUnavailable { field: selected_field },
            OWNER_FIELD_ABSENT.to_owned(),
        );
    };
    let current_revision =
        format!("{OWNERS_FIELD_REVISION_PREFIX}{:x}", Sha256::digest(value.as_bytes()));
    if (offset > 0 && revision.as_deref() != Some(current_revision.as_str()))
        || revision.as_ref().is_some_and(|expected| expected != &current_revision)
    {
        return bounded_output(
            OWNER_FIELD_COMMAND,
            &OwnershipFieldResult::Changed { field: selected_field },
            OWNER_FIELD_UNAVAILABLE.to_owned(),
        );
    }
    if offset > value.len() || !value.is_char_boundary(offset) {
        return Err(Error::Validation { reason: OWNERS_FIELD_OFFSET_INVALID.to_owned() }.into());
    }
    let mut end = value.len().min(offset.saturating_add(MAX_OWNERSHIP_FIELD_BYTES));
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    let chunk = value
        .get(offset..end)
        .ok_or_else(|| Error::Validation { reason: OWNERS_FIELD_OFFSET_INVALID.to_owned() })?;
    let result = OwnershipFieldResult::Available {
        chunk: chunk.to_owned(),
        revision: current_revision,
        next_offset: (end < value.len()).then_some(end),
    };
    bounded_output(OWNER_FIELD_COMMAND, &result, field(chunk))
}

fn paged_text(text: String, next_cursor: Option<&str>) -> String {
    match next_cursor {
        Some(cursor) if text.is_empty() => format!("{MORE_CURSOR_PREFIX}{cursor}"),
        Some(cursor) => format!("{text}\n{MORE_CURSOR_PREFIX}{cursor}"),
        None => text,
    }
}

fn serialized_result_size<T: Serialize>(value: &T) -> Result<usize, Failure> {
    serde_json::to_vec(value)
        .map(|encoded| encoded.len())
        .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence }.into())
}

fn result_too_large() -> Failure {
    Error::Validation { reason: RESULT_TOO_LARGE.to_owned() }.into()
}

fn bounded_output<T: Serialize>(
    name: &'static str,
    value: &T,
    text: String,
) -> Result<Output, Failure> {
    let output = Output::new(name, value, text)?;
    if serialized_result_size(&output.result)? > MAX_JSON_RESULT_BYTES {
        return Err(result_too_large());
    }
    Ok(output)
}

fn detail_text(detail: &AgentRunDetail) -> String {
    let mut lines = vec![run_line(&detail.run)];
    if detail.egress_denial_overflow > 0 {
        lines.push(format!("egress-denied-overflow\t{}", detail.egress_denial_overflow));
    }
    let mut denials: Vec<_> = detail.egress_denials.iter().collect();
    denials.sort_by(|left, right| {
        right.count.cmp(&left.count).then_with(|| left.host.cmp(&right.host))
    });
    lines.extend(denials.into_iter().take(MAX_HUMAN_ROWS).map(|denial| {
        let port = match denial.port {
            Some(port) => port.to_string(),
            None => "unknown".to_owned(),
        };
        format!(
            "egress-denied\t{}\t{}\t{:?}\t{}\t{}\t{}",
            field(&denial.host),
            port,
            denial.reason,
            denial.count,
            denial.first_seen_at_ms,
            denial.last_seen_at_ms
        )
    }));
    lines.extend(detail.steps.iter().take(MAX_HUMAN_ROWS).map(|step| {
        format!("{}\t{:?}\t{:?}\t{}", step.sequence, step.kind, step.state, step.revision)
    }));
    lines.extend(detail.artifacts.iter().take(MAX_HUMAN_ROWS).map(|artifact| {
        format!(
            "artifact\t{}\t{}\t{}",
            field(&artifact.id),
            field(&artifact.kind),
            artifact.size_bytes
        )
    }));
    while lines.join("\n").len() > MAX_HUMAN_OUTPUT_BYTES && lines.len() > 1 {
        lines.pop();
    }
    lines.join("\n")
}

fn model_text(snapshot: &ModelProviderSnapshot) -> String {
    let mut lines = Vec::with_capacity(snapshot.accounts.len() + 1);
    lines.push(format!(
        "revision\t{}\tavailable={}\tcooling={}",
        field(&snapshot.revision),
        snapshot.available_capacity,
        snapshot.cooling_capacity
    ));
    lines.extend(snapshot.accounts.iter().take(MAX_HUMAN_ROWS).map(|account| {
        format!(
            "{}\t{}\t{:?}\t{}\t{}\t{}",
            field(&account.id),
            field(&account.label),
            account.tool,
            account.enabled,
            account.concurrency_cap,
            account.running
        )
    }));
    format!("{}\n", lines.join("\n"))
}

fn pool_text(pool: &ModelPoolObservability) -> String {
    let ModelPoolObservability::Available { bindings, accounts, capacity } = pool else {
        return POOL_UNAVAILABLE.to_owned();
    };
    let mut lines = Vec::with_capacity(MAX_HUMAN_ROWS + 1);
    lines.push(format!(
        "bindings={}	accounts={}	capacity={}",
        bindings.len(),
        accounts.len(),
        capacity.len()
    ));
    lines.extend(accounts.iter().take(MAX_HUMAN_ROWS).map(|account| {
        format!(
            "{}	leases={}	rate={}	quota={}",
            account.account_id, account.lease_count, account.rate_failures, account.quota_failures
        )
    }));
    lines.join("\n")
}

fn retention_text(outcome: &PoolHistoryRetentionOutcome) -> String {
    let settings = outcome.settings;
    let sweep = match &outcome.sweep {
        PoolHistoryRetentionSweepStatus::Completed => "completed".to_owned(),
        PoolHistoryRetentionSweepStatus::Pending => "pending".to_owned(),
        PoolHistoryRetentionSweepStatus::Failed { reason } => {
            format!("failed: {}", field(reason))
        }
    };
    format!(
        "terminalRunAgeMs\t{}\nmaxTerminalRuns\t{}\nbindingAgeMs\t{}\nmaxBindings\t{}\ncapacitySampleLimit\t{}\nsweep\t{}",
        settings.terminal_run_age_ms,
        settings.max_terminal_runs,
        retention_optional(settings.binding_age_ms),
        retention_optional(settings.max_bindings),
        settings.capacity_sample_limit,
        sweep
    )
}

fn retention_optional<T: std::fmt::Display>(value: Option<T>) -> String {
    match value {
        Some(value) => value.to_string(),
        None => RETENTION_UNSET.to_owned(),
    }
}

const LEASE_LIST_COMMAND: &str = "agent.lease.list";
const LEASE_BREAK_COMMAND: &str = "agent.lease.break";
const LEASE_REPAIR_COMMAND: &str = "agent.lease.repair";
const LEASE_ABOUT: &str = "Inspect agent leases and repair local repository lease state";
const BREAK_REQUESTED: &str = "lease break requested\n";

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum AgentLeaseCommand {
    #[command(about = "List active agent leases")]
    List,
    #[command(about = "Break an agent lease")]
    Break {
        #[arg(value_parser = crate::parse_text, help = "Lease to break")]
        lease_id: String,
    },
    #[command(about = "Diagnose and repair the repository lease control record")]
    Repair {
        #[arg(long, help = "Report the lease diagnosis without repairing the control record")]
        dry_run: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrokenLease {
    lease_id: String,
}

async fn run_lease(command: AgentLeaseCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        AgentLeaseCommand::List => {
            let leases = target.agent_leases().await?;
            let text = leases
                .iter()
                .map(|lease| {
                    format!("{} {} {}\n", lease.lease_id, lease.worktree_path, lease.owner)
                })
                .collect();
            Output::new(LEASE_LIST_COMMAND, &leases, text)
        }
        AgentLeaseCommand::Break { lease_id } => {
            target.break_agent_lease(&lease_id).await?;
            Output::new(LEASE_BREAK_COMMAND, &BrokenLease { lease_id }, BREAK_REQUESTED.to_owned())
        }
        AgentLeaseCommand::Repair { dry_run } => {
            let local = target.local()?;
            let admission = local.admission()?;
            let outcome = repair_repository_lease(local.scope(), admission, dry_run)?;
            let diagnosis = match outcome.diagnosis {
                RepositoryLeaseDiagnosis::Healthy => "healthy",
                RepositoryLeaseDiagnosis::Foreign => "foreign",
                RepositoryLeaseDiagnosis::Malformed => "malformed",
            };
            let action = if outcome.repaired { "repaired" } else { "unchanged" };
            let mut line = format!("Lease control: {diagnosis}; {action}");
            if let Some(backup) = &outcome.backup {
                line.push_str(&format!("; backup: {}", backup.display()));
            }
            line.push('\n');
            Output::new(LEASE_REPAIR_COMMAND, &outcome, line)
        }
    }
}
