use crate::GlobalArgs;
use crate::commands::agent_bus::field;
use crate::commands::revision::resolve_revision;
use crate::commands::{agent_bus, agent_conflict, agent_tool};
use crate::copy;
use crate::data_dir;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::{Local, Remote, Target};
use crate::views;
use clap::Subcommand;
use clap::builder::{PossibleValuesParser, TypedValueParser};
use gitvane_core::model_providers::{self, ModelProviderSnapshot};
use gitvane_core::run_host;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{AgentRunError, Error, InvalidRequestSite};
use shared_types::RepositoryAgentChoice;
use shared_types::account_registry::{AccountId, AccountProfile};
use shared_types::agent_history::AgentArtifactChunk;
use shared_types::agent_history::{
    AgentRunDetail, AgentRunLog, AgentRunLogCursor, AgentRunQueueWait, PoolHistoryRetentionOutcome,
    PoolHistoryRetentionSettings, PoolHistoryRetentionSweepStatus,
};
use shared_types::agent_run_changes::AgentRunChanges;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunOutput, AgentRunPage, AgentRunRequest, AgentRunStep,
    AgentWorktreeOwnershipSnapshot, RunState,
};
use shared_types::agent_tooling::ModelField;
use shared_types::microvm::SessionDescription;
use shared_types::model_pool_history::ModelPoolObservability;
use shared_types::repository_insights::{AgentToolRunStats, RepositoryAgentRunStatsOutcome};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::{AccountRegistryMutation, SqlStore};
use workspace_runtime::agent_author::publish_author_run;
use workspace_runtime::agent_environment::{
    EnvironmentTarget, environment_host_approval, environment_status, environment_target,
    prune_environment, rebuild_environment,
};
use workspace_runtime::agent_run_accounts::tool_for_cli;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_ownership::{
    MAX_AGENT_RUN_RESULT_BYTES, ownership_field, ownership_page,
};
pub use workspace_runtime::agent_run_ownership::{
    OwnershipField, OwnershipFieldResult, OwnershipPage,
};
use workspace_runtime::agent_run_remote::{
    AgentRunOperation, AgentRunResult, PERSISTENT_AGENT_RUN_HOST,
};
use workspace_runtime::agent_runs::{
    DEFAULT_RUN_CAPACITY, RunOutputRead, RunServices, is_queued_waiting_for_choice,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::repository_lease_admin::repair_repository_lease;
use workspace_runtime::repository_leases::RepositoryLeaseDiagnosis;

const AGENT_MODEL_ONLY: &str = "model accounts do not require a repository target";
const AGENT_REMOTE_UNAVAILABLE: &str = "remote agent runtime";
const ARTIFACT_NOT_UTF8: &str = "artifact content is not valid UTF-8 at byte offset";
const ARTIFACT_CONTINUATION_INVALID: &str = "artifact continuation is invalid";
const REPOSITORY_MISMATCH: &str = "agent run request targets a different repository";
const REQUEST_INVALID: &str = "agent run request is invalid";
const FAILURE_LABEL: &str = "\tfailure=";
const WAITING_LABEL: &str = "\twaiting=";
const PROFILE_INVALID: &str = "model account profile is invalid";
const ORDER_INVALID: &str = "model account order is invalid";
const RETENTION_INVALID: &str = "model pool history retention settings are invalid";
const RETENTION_UNSET: &str = "unset";
const PAGE_LIMIT: u32 = store::AGENT_RUN_PAGE_LIMIT;
const SHOW_DETAIL_LIMIT: u32 = 1;
const ARTIFACT_CHUNK_BYTES: u32 = workspace_runtime::agent_runs::AGENT_ARTIFACT_CHUNK_BYTES;
const ARTIFACT_UTF8_LOOKAHEAD_BYTES: u32 = 4;
const MAX_HUMAN_ROWS: usize = PAGE_LIMIT as usize;
const MAX_HUMAN_OUTPUT_BYTES: usize = 1024;
const MAX_JSON_RESULT_BYTES: usize = MAX_AGENT_RUN_RESULT_BYTES;
const MAX_JSON_INPUT_BYTES: usize = 1024 * 1024;
const RESULT_TOO_LARGE: &str = "agent result exceeds the output limit";
const RUN_CURSOR_SEPARATOR: char = ':';
const INPUT_TOO_LARGE: &str = "agent JSON input exceeds the size limit";
const JSON_VALUE: &str = "JSON";
const STOP_HOST_ABOUT: &str =
    "End this repository's background agent run host and stop the runs it still has";
const ATTACH_LONGEST_PAUSE: Duration = Duration::from_secs(1);
const STOP_HOST_COMMAND: &str = "agent.stop-host";
const RUN_ABOUT: &str = "Inspect and control agent runs";
const STATS_ABOUT: &str = "Summarize agent runs by type for this repository";
const MODEL_ABOUT: &str = "Inspect and configure model accounts";
const BUS_ABOUT: &str = "Read and send agent bus messages";
const TOOL_ABOUT: &str = "Inspect and configure agent tools";
const CONFLICT_ABOUT: &str = "Inspect and resolve agent conflict proposals";
const ENV_ABOUT: &str = "Inspect and manage agent environment snapshots";
const LAUNCH_PROFILE_ABOUT: &str = "Set or clear the local-task launch override";
const LAUNCH_PROFILE_SET_ABOUT: &str = "Set the local-task launch override from JSON";
const LAUNCH_PROFILE_CLEAR_ABOUT: &str = "Clear the local-task launch override";
const LAUNCH_PROFILE_JSON_HELP: &str = "JSON local-task launch override";
const LAUNCH_PROFILE_SET_COMMAND: &str = "agent.launch-profile.set";
const LAUNCH_PROFILE_CLEAR_COMMAND: &str = "agent.launch-profile.clear";
const ENV_STATUS_ABOUT: &str = "Show the current environment snapshot and cache budget";
const ENV_REBUILD_ABOUT: &str = "Invalidate the current environment snapshot for the next run";
const ENV_PRUNE_ABOUT: &str = "Remove cached agent environment snapshots";
const ENV_HOSTS_ABOUT: &str = "Show repository setup and agent egress hosts and approval digest";
const ENV_APPROVE_HOSTS_ABOUT: &str = "Approve the reviewed setup and agent egress host sets";
const ENV_STATUS_COMMAND: &str = "agent.env.status";
const ENV_HEAD_COMMAND: &str = "agent.env.head";
const ENV_REVISION_HELP: &str = "Commit whose environment file is meant; defaults to HEAD";
const HEAD_REVISION: &str = "HEAD";
const ENV_REBUILD_COMMAND: &str = "agent.env.rebuild";
const ENV_PRUNE_COMMAND: &str = "agent.env.prune";
const ENV_HOSTS_COMMAND: &str = "agent.env.hosts";
const ENV_APPROVE_HOSTS_COMMAND: &str = "agent.env.approve-hosts";
const START_ABOUT: &str = "Start an agent run from a JSON request";
const SHOW_ABOUT: &str = "Show one agent run";
const OUTPUT_ABOUT: &str =
    "Read and acknowledge validated run output, or the latest lines of a run that is still working";
const CHANGES_ABOUT: &str = "List the commits and changed files of a run";
const DETAIL_ABOUT: &str = "Show bounded run steps and artifacts";
const ATTACH_ABOUT: &str = "Follow the steps and live output of a run until it ends or waits; interrupting detaches and leaves the run going";
const LIST_ABOUT: &str = "List agent runs for this repository";
const REPLAY_ABOUT: &str = "Replay bounded lifecycle events";
const ARTIFACT_ABOUT: &str = "Read a bounded artifact chunk";
const AUTHOR_TITLE_HELP: &str = "Title of the new author task";
const AUTHOR_TASK_HELP: &str = "Instructions for the new author task";
const AUTHOR_ISSUE_HELP: &str = "Start a Feature author run for this tracker issue key";
const ACCOUNT_HELP: &str = "Run with this model account instead of the agent from the settings";
const AUTHOR_ABOUT: &str =
    "Show the author artifact for a run, or start a Feature author run with --title and --task";
const UNBORN_HEAD: &str = "the repository has no commits to author against";
const PUBLISH_ABOUT: &str = "Publish a completed Author run as a local pull request";
const PUBLISH_REPLACE_HELP: &str =
    "Replace the result this run published before under the agent's name";
const SESSION_ABOUT: &str = "Show the recorded microVM session";
const OWNERS_ABOUT: &str = "List agent worktree ownership";
const OWNER_FIELD_ABOUT: &str = "Read a bounded agent worktree ownership field chunk";
const CANCEL_ABOUT: &str = "Cancel an agent run at an expected revision";
const FINISH_ABOUT: &str = "Finish an idle agent run at an expected revision";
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
const REPOSITORY_CONFLICT_LABEL: &str = "repository-conflict";
const QUEUE_WAIT_LABEL: &str = "waiting";
const AGENT_CLI_EXITED_LABEL: &str = "agent-cli-exited";
const CLI_EXIT_DIAGNOSTIC_LABEL: &str = "diagnostic";
const CLI_STDERR_TAIL_LABEL: &str = "stderr-tail";
const RELAY_END_LABEL: &str = "relay-end";
const INBOX_RELAY_EXITED_LABEL: &str = "inbox-relay-exited";
const EGRESS_DENIED_OVERFLOW_LABEL: &str = "egress-denied-overflow";
const EGRESS_ALLOWED_OVERFLOW_LABEL: &str = "egress-allowed-overflow";
const EGRESS_TUNNEL_LABEL: &str = "tunnel";
const EGRESS_ALLOWED_LABEL: &str = "egress-allowed";
const EGRESS_DENIED_LABEL: &str = "egress-denied";
const OUTPUT_COMMAND: &str = "agent.run.output";
const CHANGES_COMMAND: &str = "agent.run.changes";
const DETAIL_COMMAND: &str = "agent.run.detail";
const ATTACH_COMMAND: &str = "agent.run.attach";
const LIST_COMMAND: &str = "agent.run.list";
const STATS_COMMAND: &str = "agent.stats";
const STATS_USD_MICROS: u64 = 1_000_000;
const STATS_USD_MICRO_DIGITS: usize = 6;
const REPLAY_COMMAND: &str = "agent.run.replay";
const ARTIFACT_COMMAND: &str = "agent.run.artifact";
const AUTHOR_COMMAND: &str = "agent.run.author";
const AUTHOR_START_COMMAND: &str = "agent.run.author.start";
const PUBLISH_COMMAND: &str = "agent.run.publish";
const SESSION_COMMAND: &str = "agent.run.session";
pub(crate) const OWNERS_COMMAND: &str = "agent.run.owners";
const OWNER_FIELD_COMMAND: &str = "agent.run.owner-field";
const OWNER_FIELD_UNAVAILABLE: &str = "unavailable";
const OWNER_FIELD_INVALID: &str = "invalid owner field";
const OWNERSHIP_FIELDS: [(&str, OwnershipField); 6] = [
    ("path", OwnershipField::Path),
    ("branch-name", OwnershipField::BranchName),
    ("head-oid", OwnershipField::HeadOid),
    ("lock-reason", OwnershipField::LockReason),
    ("owner-repository-id", OwnershipField::OwnerRepositoryId),
    ("owner-worktree-path", OwnershipField::OwnerWorktreePath),
];
const CANCEL_COMMAND: &str = "agent.run.cancel";
const FINISH_COMMAND: &str = "agent.run.finish";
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
    #[command(about = LAUNCH_PROFILE_ABOUT)]
    LaunchProfile {
        #[command(subcommand)]
        command: LocalTaskLaunchCommand,
    },
    #[command(about = ENV_ABOUT)]
    Env {
        #[command(subcommand)]
        command: AgentEnvCommand,
    },
    #[command(about = STATS_ABOUT)]
    Stats,
    #[command(about = STOP_HOST_ABOUT)]
    StopHost,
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
pub enum LocalTaskLaunchCommand {
    #[command(about = LAUNCH_PROFILE_SET_ABOUT)]
    Set {
        #[arg(long, value_name = JSON_VALUE, value_parser = crate::parse_text, help = LAUNCH_PROFILE_JSON_HELP)]
        profile: String,
    },
    #[command(about = LAUNCH_PROFILE_CLEAR_ABOUT)]
    Clear,
}

pub fn local_task_launch(command: LocalTaskLaunchCommand) -> Result<Output, Failure> {
    let directory = data_dir::app_data_dir()?;
    let store = store::open_peer_sql_store(&directory)?;
    let (name, profile, text) = match command {
        LocalTaskLaunchCommand::Set { profile } => (
            LAUNCH_PROFILE_SET_COMMAND,
            Some(workspace_runtime::agent_run_launch::parse_local_task_launch_override(&profile)?),
            copy::AGENT_LAUNCH_SAVED,
        ),
        LocalTaskLaunchCommand::Clear => {
            (LAUNCH_PROFILE_CLEAR_COMMAND, None, copy::AGENT_LAUNCH_CLEARED)
        }
    };
    workspace_runtime::agent_run_launch::set_local_task_launch_override(&store, profile)?;
    Output::line(name, &true, &text)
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
    Hosts {
        #[arg(long, value_parser = crate::parse_text, help = ENV_REVISION_HELP)]
        revision: Option<String>,
    },
    #[command(about = ENV_APPROVE_HOSTS_ABOUT)]
    ApproveHosts {
        #[arg(long, help = "Digest of the reviewed setup commands and egress hosts")]
        digest: String,
        #[arg(long, value_parser = crate::parse_text, help = ENV_REVISION_HELP)]
        revision: Option<String>,
    },
}

fn host_approval_output(
    name: &'static str,
    environment: &EnvironmentTarget,
    app_data: &Path,
    approve: Option<&str>,
) -> Result<Output, Failure> {
    let approvals = store::open_peer_sql_store(app_data)?;
    let approval = environment_host_approval(environment, app_data, &approvals, approve)?;
    Output::new(
        name,
        &approval,
        format!(
            "approved={} digest={:?} setup_commands={:?} setup_hosts={} agent_hosts={}",
            approval.approved,
            approval.approval_digest.as_deref(),
            approval.setup_commands,
            approval.setup_hosts.join(","),
            approval.hosts.join(",")
        ),
    )
}

async fn run_env(command: AgentEnvCommand, target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let app_data = data_dir::app_data_dir()?;
    if command == AgentEnvCommand::Prune {
        let removed = prune_environment(&app_data)?;
        return Output::new(ENV_PRUNE_COMMAND, &removed, copy::agent_snapshots_removed(removed));
    }
    let named = match &command {
        AgentEnvCommand::Hosts { revision } | AgentEnvCommand::ApproveHosts { revision, .. } => {
            revision.as_deref()
        }
        _ => None,
    };
    let revision = match named {
        Some(revision) => revision,
        None => HEAD_REVISION,
    };
    let head = match resolve_revision(target, ENV_HEAD_COMMAND, revision).await {
        Ok(head) => Some(head),
        Err(Failure::Local(Error::RevisionNotFound { .. })) if named.is_none() => None,
        Err(failure) => return Err(failure),
    };
    let environment = environment_target(local.path(), head)?;
    match command {
        AgentEnvCommand::Status => {
            let result = environment_status(&environment, &app_data)?;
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
            let key = rebuild_environment(&environment, &app_data)?;
            Output::new(ENV_REBUILD_COMMAND, &key, copy::agent_snapshot_invalidated(&key))
        }
        AgentEnvCommand::Hosts { .. } => {
            host_approval_output(ENV_HOSTS_COMMAND, &environment, &app_data, None)
        }
        AgentEnvCommand::ApproveHosts { digest, .. } => {
            host_approval_output(ENV_APPROVE_HOSTS_COMMAND, &environment, &app_data, Some(&digest))
        }
        AgentEnvCommand::Prune => Err(command_unsupported()),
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
    #[command(about = CHANGES_ABOUT)]
    Changes {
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
    #[command(about = ATTACH_ABOUT)]
    Attach {
        #[arg(value_parser = crate::parse_text, help = "Agent run to follow")]
        run_id: String,
        #[arg(long, help = "Report steps after this sequence number")]
        after_step_sequence: Option<u64>,
    },
    #[command(about = LIST_ABOUT)]
    List {
        #[arg(long, value_parser = crate::parse_text, help = "Continuation cursor from the previous page")]
        cursor: Option<String>,
        #[arg(long, default_value_t = PAGE_LIMIT, help = "Maximum number of entries to return")]
        limit: u32,
        #[arg(long, help = "List the runs of all repositories on this computer")]
        all_repositories: bool,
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
        #[arg(value_parser = crate::parse_text, required_unless_present_any = ["title", "issue"], conflicts_with_all = ["title", "issue"], help = "Agent run to inspect or control")]
        run_id: Option<String>,
        #[arg(long, value_parser = crate::parse_text, requires = "task", help = AUTHOR_TITLE_HELP)]
        title: Option<String>,
        #[arg(long, value_parser = crate::parse_text, requires = "title", help = AUTHOR_TASK_HELP)]
        task: Option<String>,
        #[arg(long, value_parser = crate::parse_text, conflicts_with = "run_id", help = ACCOUNT_HELP)]
        account: Option<String>,
        #[arg(long, value_parser = crate::parse_text, conflicts_with_all = ["title", "task"], help = AUTHOR_ISSUE_HELP)]
        issue: Option<String>,
    },
    #[command(about = PUBLISH_ABOUT)]
    Publish {
        #[arg(value_parser = crate::parse_text, help = "Completed Author run to publish")]
        run_id: String,
        #[arg(long, help = PUBLISH_REPLACE_HELP)]
        yes: bool,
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
        #[arg(long, value_parser = ownership_field_parser(), help = "Owner field to read")]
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
    #[command(about = FINISH_ABOUT)]
    Finish {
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

pub async fn run(command: AgentCommand, target: &Target, json: bool) -> Result<Output, Failure> {
    let command = match command {
        AgentCommand::Env { command } => return run_env(command, target).await,
        AgentCommand::Run { command } => command,
        AgentCommand::Stats => RunCommand::Stats,
        AgentCommand::StopHost => return stop_host(target.local()?).await,
        AgentCommand::Lease { command } => return run_lease(command, target).await,
        AgentCommand::Tool { command } => return agent_tool::run(command, target).await,
        AgentCommand::Conflict { command } => return agent_conflict::run(command, target).await,
        AgentCommand::Bus { .. }
        | AgentCommand::Model { .. }
        | AgentCommand::LaunchProfile { .. } => {
            return Err(Error::Validation { reason: AGENT_MODEL_ONLY.to_owned() }.into());
        }
    };
    let Target::Local(local) = target else {
        return run_remote(command, target, target, json).await;
    };
    Box::pin(run_local(command, target, local, json)).await
}

async fn run_on_host(
    command: RunCommand,
    source: &Target,
    local: &Local,
    json: bool,
) -> Result<Output, Failure> {
    let host =
        Remote::launch_run_host(local.common_directory()).await?.ok_or_else(host_unavailable)?;
    run_remote(command, &Target::Remote(Box::new(host)), source, json).await
}

async fn stop_host(local: &Local) -> Result<Output, Failure> {
    let process = run_host::stop(local.common_directory()).await?;
    let text = match process {
        Some(process) => format!("{}\t{process}", copy::AGENT_HOST_STOPPED),
        None => copy::AGENT_HOST_NOT_RUNNING.to_owned(),
    };
    bounded_output(STOP_HOST_COMMAND, &serde_json::json!({ "process": process }), text)
}

async fn reads_lost_run(
    command: &RunCommand,
    local: &Local,
    store: &SqlStore,
    services: &RunServices,
) -> Result<bool, Failure> {
    match command {
        RunCommand::Show { run_id }
        | RunCommand::Detail { run_id, .. }
        | RunCommand::Attach { run_id, .. }
        | RunCommand::Output { run_id }
        | RunCommand::Changes { run_id } => {
            let (run_id, _) = admit_run(local, store, run_id.clone()).await?;
            Ok(services.owner_lost(run_id).await?)
        }
        RunCommand::List { cursor, limit, .. } => {
            let repository = local.repository_path()?.to_owned();
            for run in services.list(repository, cursor.clone(), *limit).await?.rows() {
                if services.owner_lost(run.run_id).await? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

async fn run_local(
    command: RunCommand,
    source: &Target,
    local: &Local,
    json: bool,
) -> Result<Output, Failure> {
    let wait = !matches!(
        &command,
        RunCommand::List { .. }
            | RunCommand::Show { .. }
            | RunCommand::Detail { .. }
            | RunCommand::Attach { .. }
            | RunCommand::Output { .. }
            | RunCommand::Changes { .. }
            | RunCommand::Replay { .. }
            | RunCommand::Artifact { .. }
            | RunCommand::Stats
    );
    if let RunCommand::List { cursor, limit, all_repositories: true } = &command {
        return list_all_repositories(local, cursor.clone(), *limit).await;
    }
    let discovered = match Remote::discover_for_repository(local.path(), wait).await {
        Ok(Some(remote)) => Ok(Some(remote)),
        Ok(None) => Remote::run_host(local.common_directory()).await,
        Err(error) => Err(error),
    };
    match discovered {
        Ok(Some(remote)) => {
            return run_remote(command, &Target::Remote(Box::new(remote)), source, json).await;
        }
        Ok(None) if matches!(&command, RunCommand::Stats) => return stats_unavailable(),
        Err(error) if matches!(&command, RunCommand::Stats) && stats_loss(&error) => {
            return stats_unavailable();
        }
        Ok(None) => {}
        Err(error) if matches!(&error, Failure::Local(Error::AgentRunHostOutdated { .. })) => {
            match &command {
                RunCommand::Stats => return stats_unavailable(),
                RunCommand::Pause { .. }
                | RunCommand::Finish { .. }
                | RunCommand::Cancel { .. } => return Err(error),
                _ => {}
            }
        }
        Err(error) => return Err(error),
    }
    if matches!(&command, RunCommand::Start { .. } | RunCommand::Author { run_id: None, .. }) {
        return run_on_host(command, source, local, json).await;
    }
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    let queued_cancel = match &command {
        RunCommand::Resume { run_id, .. } => {
            admit_run(local, store.as_ref(), run_id.clone()).await?;
            return run_on_host(command, source, local, json).await;
        }
        RunCommand::Cancel { run_id, revision } | RunCommand::Pause { run_id, revision } => {
            let (_, record) = admit_run(local, store.as_ref(), run_id.clone()).await?;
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
                return run_on_host(command, source, local, json).await;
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
    let services = headless_services(local, &store, root)?;
    if let (Some(record), RunCommand::Cancel { revision, .. }) = (queued_cancel, &command) {
        let run = cancel_headless_queued(record, store.as_ref(), &services, *revision).await?;
        return run_output(CANCEL_COMMAND, &run);
    }
    if reads_lost_run(&command, local, store.as_ref(), &services).await? {
        match Remote::recovered_run_host(local.common_directory()).await {
            Ok(Some(host)) => {
                return run_remote(command, &Target::Remote(Box::new(host)), source, json).await;
            }
            Ok(None) => eprintln!("{}", copy::AGENT_OWNER_LOST),
            Err(error) => eprintln!(
                "{}: {}",
                copy::AGENT_OWNER_LOST,
                crate::output::terminal_safe_field(&error.message())
            ),
        }
    }
    run_with_services(command, local, store, &services, json).await
}

fn headless_services(
    local: &Local,
    store: &Arc<SqlStore>,
    root: PathBuf,
) -> Result<RunServices, Failure> {
    let registry = store.load_configured_account_registry()?;
    let leases =
        agents::LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(agents::SystemLeaseClock))
            .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let launch = RunLaunchConfig::from_store_and_host_environment(store.as_ref())?;
    let initialize_services = if registry.accounts().is_empty() {
        RunServices::new_isolated_no_accounts
    } else {
        RunServices::new_isolated
    };
    Ok(initialize_services(
        local.scope(),
        Arc::clone(store),
        GitScheduler::new(Default::default())?,
        Arc::new(leases),
        DEFAULT_RUN_CAPACITY,
        launch,
    )?
    .with_history_root(root))
}

async fn list_all_repositories(
    local: &Local,
    cursor: Option<String>,
    limit: u32,
) -> Result<Output, Failure> {
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    let services = headless_services(local, &store, root)?;
    list_output(services.list_all(cursor, limit).await?, None)
}

pub(crate) fn parse_run_request(
    request: &str,
    model: Option<String>,
) -> Result<AgentRunRequest, Failure> {
    let mut request: AgentRunRequest = parse_payload(request, REQUEST_INVALID)?;
    if let Some(model) = model {
        request.input = request.input.with_provider_model(ModelField::new(model)?);
    }
    Ok(request)
}

async fn run_remote(
    command: RunCommand,
    target: &Target,
    source: &Target,
    json: bool,
) -> Result<Output, Failure> {
    let (name, operation) = match command {
        RunCommand::Start { request, model } => {
            let request = Box::new(parse_run_request(&request, model)?);
            (START_COMMAND, AgentRunOperation::Start(request))
        }
        RunCommand::Show { run_id } => (
            SHOW_COMMAND,
            AgentRunOperation::Detail {
                run_id: run_id_value(run_id)?,
                after_step_sequence: None,
                after_artifact_id: None,
                limit: SHOW_DETAIL_LIMIT,
            },
        ),
        RunCommand::Detail { run_id, after_step_sequence, after_artifact_id, limit } => (
            DETAIL_COMMAND,
            AgentRunOperation::Detail {
                run_id: run_id_value(run_id)?,
                after_step_sequence,
                after_artifact_id,
                limit,
            },
        ),
        RunCommand::Attach { run_id, after_step_sequence } => {
            return attach(
                RunSource::Host { target, source, log_owner: None },
                run_id,
                after_step_sequence,
            )
            .await;
        }
        RunCommand::Output { run_id } => {
            (OUTPUT_COMMAND, AgentRunOperation::ReadOutput { run_id: run_id_value(run_id)? })
        }
        RunCommand::Changes { run_id } => {
            (CHANGES_COMMAND, AgentRunOperation::Changes { run_id: run_id_value(run_id)? })
        }
        RunCommand::List { all_repositories: true, .. } => return Err(command_unsupported()),
        RunCommand::List { cursor, limit, .. } => {
            (LIST_COMMAND, AgentRunOperation::List { cursor, limit })
        }
        RunCommand::Stats => (STATS_COMMAND, AgentRunOperation::Stats),
        RunCommand::Replay { since_sequence } => {
            (REPLAY_COMMAND, AgentRunOperation::Replay { since_sequence })
        }
        RunCommand::Artifact { run_id, artifact_id, offset, max_bytes } => (
            ARTIFACT_COMMAND,
            AgentRunOperation::Artifact {
                run_id: run_id_value(run_id)?,
                artifact_id,
                offset,
                max_bytes,
            },
        ),
        RunCommand::Author { run_id: Some(run_id), .. } => {
            (AUTHOR_COMMAND, AgentRunOperation::Author { run_id: run_id_value(run_id)? })
        }
        RunCommand::Author { run_id: None, title, task, account, issue } => {
            let (title, instructions) = match (issue, title, task) {
                (Some(key), _, _) => crate::commands::issue::ticket_brief(source, key).await?,
                (None, Some(title), Some(task)) => (title, task),
                _ => return Err(command_unsupported()),
            };
            let account = account.map(account_id_value).transpose()?;
            let head = source
                .read(ReadOperation::Status {})
                .await?
                .into_status()?
                .head_sha
                .ok_or_else(|| Error::Validation { reason: UNBORN_HEAD.to_owned() })?;
            (
                AUTHOR_START_COMMAND,
                AgentRunOperation::StartAuthor { head, title, instructions, account },
            )
        }
        RunCommand::Publish { run_id, yes } => (
            PUBLISH_COMMAND,
            AgentRunOperation::Publish { run_id: run_id_value(run_id)?, replace: yes },
        ),
        RunCommand::Session { run_id } => {
            (SESSION_COMMAND, AgentRunOperation::Session { run_id: run_id_value(run_id)? })
        }
        RunCommand::Owners { cursor } => (OWNERS_COMMAND, AgentRunOperation::Owners { cursor }),
        RunCommand::OwnerField { cursor, field, offset, revision } => {
            (OWNER_FIELD_COMMAND, AgentRunOperation::OwnerField { cursor, field, offset, revision })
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
        RunCommand::Finish { run_id, revision } => (
            FINISH_COMMAND,
            AgentRunOperation::Finish {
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
    };
    let artifact_run_id = match &operation {
        AgentRunOperation::Artifact { run_id, .. } => Some(*run_id),
        _ => None,
    };
    let result = match agent_run_at_owner(target, source, operation, &mut None).await {
        Ok(result) => result,
        Err(error) if name == STATS_COMMAND && stats_loss(&error) => return stats_unavailable(),
        Err(error) => return Err(error),
    };
    match result {
        AgentRunResult::Run(run) => run_output(name, &run),
        AgentRunResult::Detail(detail) if name == SHOW_COMMAND => {
            bounded_output(SHOW_COMMAND, &detail.run, run_detail_line(&detail))
        }
        AgentRunResult::Detail(detail) => {
            bounded_output(DETAIL_COMMAND, &detail, detail_text(&detail))
        }
        AgentRunResult::Output(output) => validated_output(&output),
        AgentRunResult::Changes(changes) => changes_output(&changes),
        AgentRunResult::Log(log) if name == OUTPUT_COMMAND => working_output(log.as_ref()),
        AgentRunResult::List(page) => list_output(page, None),
        AgentRunResult::Stats(stats) => stats_output(&stats),
        AgentRunResult::Replay(replay) => replay_output(&replay),
        AgentRunResult::Artifact(chunk) => {
            if json {
                return bounded_output(ARTIFACT_COMMAND, &chunk, String::new());
            }
            let continuation = if let Some(offset) = artifact_continuation_offset(&chunk)? {
                let run_id = artifact_run_id.ok_or_else(artifact_continuation_invalid)?;
                let operation = AgentRunOperation::Artifact {
                    run_id,
                    artifact_id: chunk.artifact_id.clone(),
                    offset,
                    max_bytes: ARTIFACT_UTF8_LOOKAHEAD_BYTES,
                };
                match target.agent_run(operation).await? {
                    AgentRunResult::Artifact(next) => Some(next),
                    _ => return Err(artifact_continuation_invalid()),
                }
            } else {
                None
            };
            artifact_output(&chunk, continuation.as_ref())
        }
        AgentRunResult::Author(artifact) => debug_output(AUTHOR_COMMAND, &artifact),
        AgentRunResult::Publish(outcome) => debug_output(PUBLISH_COMMAND, &outcome),
        AgentRunResult::Session(session) => session_output(&session),
        AgentRunResult::Log(_)
        | AgentRunResult::WaitingToolCalls(_)
        | AgentRunResult::ToolCallAnswered => Err(result_mismatch(name)),
        AgentRunResult::Owners(page) => ownership_page_output(page),
        AgentRunResult::OwnerField(result) => owner_field_result_output(result),
    }
}

async fn agent_run_at_owner(
    target: &Target,
    source: &Target,
    operation: AgentRunOperation,
    owner: &mut Option<Box<run_host::RunHost>>,
) -> Result<AgentRunResult, Failure> {
    if owner.as_ref().is_some_and(|host| host.client.ended()) {
        *owner = None;
    }
    if let Some(host) = owner.as_ref() {
        match host.agent_run(operation.clone()).await {
            Ok(AgentRunResult::Log(None)) => {}
            Ok(answered) => return Ok(answered),
            Err(error) if host.client.ended() => {
                eprintln!("{}", crate::output::terminal_safe_field(&error.to_string()));
            }
            Err(error) => return Err(error.into()),
        }
        *owner = None;
    }
    let answered = target.agent_run(operation.clone()).await;
    let Target::Local(local) = source else { return answered };
    let elsewhere = run_host::owner_elsewhere(
        local.common_directory(),
        &operation,
        answered.as_ref().map_err(Failure::code),
    )
    .await?;
    match elsewhere {
        Some(host) => {
            let answered = host.agent_run(operation).await;
            *owner = Some(Box::new(host));
            Ok(answered?)
        }
        None => answered,
    }
}

enum RunSource<'source> {
    Host {
        target: &'source Target,
        source: &'source Target,
        log_owner: Option<Box<run_host::RunHost>>,
    },
    Store(&'source RunServices),
}

impl RunSource<'_> {
    async fn detail(
        &self,
        run_id: AgentRunId,
        after_step_sequence: Option<u64>,
    ) -> Result<AgentRunDetail, Failure> {
        match self {
            Self::Store(services) => {
                Ok(services.detail(run_id, after_step_sequence, None, PAGE_LIMIT).await?)
            }
            Self::Host { target, .. } => {
                let operation = AgentRunOperation::Detail {
                    run_id,
                    after_step_sequence,
                    after_artifact_id: None,
                    limit: PAGE_LIMIT,
                };
                match target.agent_run(operation).await? {
                    AgentRunResult::Detail(detail) => Ok(*detail),
                    _ => Err(result_mismatch(ATTACH_COMMAND)),
                }
            }
        }
    }

    async fn log(
        &mut self,
        run_id: AgentRunId,
        after: Option<AgentRunLogCursor>,
    ) -> Result<Option<AgentRunLog>, Failure> {
        match self {
            Self::Store(services) => Ok(services.live_log(run_id, after)?),
            Self::Host { target, source, log_owner } => {
                let operation = AgentRunOperation::Log { run_id, after };
                match agent_run_at_owner(target, source, operation, log_owner).await? {
                    AgentRunResult::Log(log) => Ok(log),
                    _ => Err(result_mismatch(ATTACH_COMMAND)),
                }
            }
        }
    }
}

async fn attach(
    mut source: RunSource<'_>,
    run_id: String,
    mut after_step_sequence: Option<u64>,
) -> Result<Output, Failure> {
    let run_id = run_id_value(run_id)?;
    let mut log_cursor = None;
    let mut log_elsewhere = false;
    let mut pause = agent_conflict::RUN_SETTLEMENT_POLL_INTERVAL;
    loop {
        let detail = source.detail(run_id, after_step_sequence).await?;
        for step in &detail.steps {
            eprintln!("{}", step_line(step));
            after_step_sequence = Some(step.sequence);
        }
        if detail.next_step_sequence.is_some() {
            continue;
        }
        while let Some(log) = source.log(run_id, log_cursor).await? {
            log_cursor = Some(log.next);
            if log.skipped_bytes > 0 {
                eprintln!("{}", copy::agent_log_skipped(log.skipped_bytes));
            }
            if log.text.is_empty() {
                break;
            }
            eprint!("{}", crate::output::terminal_safe(&log.text));
        }
        if agent_conflict::settled(&detail.run) || detail.run.state == RunState::Idle {
            return bounded_output(ATTACH_COMMAND, &detail.run, run_detail_line(&detail));
        }
        if log_cursor.is_none() && !log_elsewhere && matches!(source, RunSource::Store(_)) {
            eprintln!("{}", copy::AGENT_LOG_ELSEWHERE);
            log_elsewhere = true;
        }
        tokio::time::sleep(pause).await;
        pause = if log_cursor.is_none() {
            (pause * 2).min(ATTACH_LONGEST_PAUSE)
        } else {
            agent_conflict::RUN_SETTLEMENT_POLL_INTERVAL
        };
    }
}

fn step_line(step: &AgentRunStep) -> String {
    format!(
        "{}\t{}\t{}\t{}",
        step.sequence,
        texts::words(&step.kind),
        texts::words(&step.state),
        step.revision
    )
}

#[derive(Serialize)]
struct AgentRunListRow<'a> {
    #[serde(flatten)]
    run: &'a AgentRun,
    #[serde(skip_serializing_if = "Option::is_none")]
    waiting: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentRunListPayload<'a> {
    rows: Vec<AgentRunListRow<'a>>,
    next_cursor: Option<&'a str>,
}

fn list_payload(
    page: &AgentRunPage,
    repository_choice: Option<Option<RepositoryAgentChoice>>,
) -> AgentRunListPayload<'_> {
    AgentRunListPayload {
        rows: page
            .rows()
            .iter()
            .map(|run| AgentRunListRow { run, waiting: waiting_reason(run, repository_choice) })
            .collect(),
        next_cursor: page.next_cursor(),
    }
}

fn list_output(
    page: AgentRunPage,
    repository_choice: Option<Option<RepositoryAgentChoice>>,
) -> Result<Output, Failure> {
    let page = bounded_run_page(page, repository_choice)?;
    let text = page
        .rows()
        .iter()
        .take(MAX_HUMAN_ROWS)
        .map(|run| run_line(run, repository_choice))
        .collect::<Vec<_>>()
        .join("\n");
    let payload = list_payload(&page, repository_choice);
    bounded_output(LIST_COMMAND, &payload, paged_text(text, page.next_cursor()))
}

fn stats_output(stats: &RepositoryAgentRunStatsOutcome) -> Result<Output, Failure> {
    let text = match stats {
        RepositoryAgentRunStatsOutcome::Ready(ready) => ready
            .by_agent_type
            .iter()
            .map(|row| {
                let cost = match row.cost_micros_usd {
                    Some(cost) => copy::agent_stats_cost(
                        format!(
                            "${}.{:0width$}",
                            cost / STATS_USD_MICROS,
                            cost % STATS_USD_MICROS,
                            width = STATS_USD_MICRO_DIGITS
                        ),
                        row.measured_cost_count,
                        row.run_count,
                    ),
                    None => copy::AGENT_STATS_AMOUNT_NOT_REPORTED.to_owned(),
                };
                [
                    texts::words(&row.kind),
                    copy::agent_stats_runs(row.run_count),
                    copy::agent_stats_completed(row.completed_count),
                    copy::common_failed_2(row.failed_count),
                    copy::agent_stats_cancelled(row.cancelled_count),
                    format!("{} ms", row.total_duration_ms),
                    copy::agent_stats_input_tokens(reported_tokens(row.input_tokens)),
                    copy::agent_stats_output_tokens(reported_tokens(row.output_tokens)),
                    copy::agent_stats_cached_tokens(reported_tokens(row.cached_input_tokens)),
                    copy::agent_stats_cache_creation(reported_tokens(
                        row.cache_creation_input_tokens,
                    )),
                    copy::agent_stats_reported_usage(row.measured_usage_count, row.run_count),
                    cost,
                ]
                .join("\t")
            })
            .chain(ready.by_agent.iter().map(agent_tool_line))
            .collect::<Vec<_>>()
            .join("\n"),
        RepositoryAgentRunStatsOutcome::RepositoryUnavailable => {
            copy::COMMON_REPOSITORY_UNAVAILABLE_LINE.to_owned()
        }
    };
    bounded_output(STATS_COMMAND, stats, text)
}

fn agent_tool_line(row: &AgentToolRunStats) -> String {
    let agent = row.agent.map(|cli| tool_for_cli(cli).to_string());
    let named = |name: Option<String>| match name {
        Some(name) => name.escape_debug().to_string(),
        None => copy::AGENT_STATS_NOT_REPORTED.to_owned(),
    };
    [
        named(agent),
        named(row.provider.clone()),
        copy::agent_stats_runs(row.run_count),
        copy::agent_stats_finished(row.finished_count),
        copy::agent_stats_completed(row.completed_count),
        format!("{} ms", row.total_duration_ms),
        copy::agent_stats_in_pull_request(row.delivered_count),
        copy::agent_stats_merged(row.merged_count),
        copy::agent_stats_edited(row.edited_count, row.edit_known_count, row.merged_count),
    ]
    .join("\t")
}

fn reported_tokens(tokens: Option<u64>) -> String {
    match tokens {
        Some(tokens) => tokens.to_string(),
        None => copy::AGENT_STATS_NOT_REPORTED.to_owned(),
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

fn working_output(log: Option<&AgentRunLog>) -> Result<Output, Failure> {
    let text = match log {
        Some(log) => crate::output::terminal_safe(&log.text),
        None => copy::AGENT_LOG_ELSEWHERE.to_owned(),
    };
    Output::new(OUTPUT_COMMAND, &log, text)
}

fn changes_output(changes: &AgentRunChanges) -> Result<Output, Failure> {
    let text = match changes {
        AgentRunChanges::Available { changes } => {
            let count = |lines: Option<u32>| match lines {
                Some(lines) => lines.to_string(),
                None => "?".to_owned(),
            };
            let mut text = copy::agent_changes_start(
                &changes.start_commit,
                changes.total_files,
                changes.added,
                changes.removed,
            );
            if changes.files_cut {
                text.push_str(&format!(" {}", copy::AGENT_CHANGES_CUT));
            }
            if changes.commits_cut {
                text.push_str(&format!(" {}", copy::AGENT_CHANGES_COMMITS_CUT_LINE));
            }
            match changes.uncommitted {
                Some(true) => text.push_str(&format!(", {}", copy::AGENT_CHANGES_UNCOMMITTED)),
                Some(false) => {}
                None => text.push_str(&format!(", {}", copy::AGENT_CHANGES_COMMITS_UNREADABLE)),
            }
            for commit in &changes.commits {
                text.push_str(&format!("\ncommit {} {}", commit.short_id, commit.subject));
            }
            for file in &changes.files {
                let lines = if file.binary {
                    copy::AI_LEFT_OUT_BINARY.to_owned()
                } else {
                    format!("+{} -{}", count(file.added), count(file.removed))
                };
                text.push_str(&format!("\n{}\t{lines}\t{}", texts::words(&file.status), file.path));
            }
            text
        }
        AgentRunChanges::NoLongerAvailable { reason } => {
            copy::agent_changes_gone(texts::words(&reason))
        }
        AgentRunChanges::NotReadInTime => copy::AGENT_CHANGES_NOT_READ_LINE.to_owned(),
    };
    bounded_output(CHANGES_COMMAND, changes, text)
}

fn replay_output(replay: &shared_types::agent_runtime::AgentRunReplay) -> Result<Output, Failure> {
    let text = replay
        .events
        .iter()
        .take(MAX_HUMAN_ROWS)
        .map(|event| {
            format!(
                "{}\t{}\t{}\t{}",
                event.sequence,
                event.run_id,
                texts::words(&event.state),
                event.revision
            )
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
    services: &RunServices,
    json: bool,
) -> Result<Output, Failure> {
    let repository = local.repository_path()?.to_owned();
    match command {
        RunCommand::Start { request, model, .. } => {
            let request = parse_run_request(&request, model)?;
            if request.repository_path != repository {
                return Err(Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() }.into());
            }
            let run = gitvane_core::agent_run_setup::submit_agent_run(services, request).await?;
            run_output(START_COMMAND, &run)
        }
        RunCommand::Show { run_id } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            let detail = services.detail(run_id, None, None, SHOW_DETAIL_LIMIT).await?;
            bounded_output(SHOW_COMMAND, &detail.run, run_detail_line(&detail))
        }
        RunCommand::Output { run_id } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            match services.current_output(run_id).await? {
                RunOutputRead::Finished(output) => validated_output(&output),
                RunOutputRead::Working(log) => working_output(log.as_ref()),
            }
        }
        RunCommand::Changes { run_id } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            changes_output(&services.run_changes(run_id).await?)
        }
        RunCommand::Detail { run_id, after_step_sequence, after_artifact_id, limit } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            let detail =
                services.detail(run_id, after_step_sequence, after_artifact_id, limit).await?;
            bounded_output(DETAIL_COMMAND, &detail, detail_text(&detail))
        }
        RunCommand::Attach { run_id, after_step_sequence } => {
            admit_run(local, store.as_ref(), run_id.clone()).await?;
            attach(RunSource::Store(services), run_id, after_step_sequence).await
        }
        RunCommand::List { cursor, limit, .. } => {
            let repository_choice = services.repository_choice(&repository)?;
            let page = services.list(repository, cursor, limit).await?;
            list_output(page, Some(repository_choice))
        }
        RunCommand::Stats => {
            let stats = workspace_runtime::agent_stats::repository_agent_run_stats(
                services, repository, None,
            )
            .await?;
            stats_output(&stats)
        }
        RunCommand::Replay { since_sequence } => {
            let replay = services.replay_events_since(repository, since_sequence).await?;
            replay_output(&replay)
        }
        RunCommand::Artifact { run_id, artifact_id, offset, max_bytes } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            let chunk =
                services.read_artifact_chunk(run_id, artifact_id, offset, max_bytes).await?;
            if json {
                return bounded_output(ARTIFACT_COMMAND, &chunk, String::new());
            }
            let continuation = if let Some(offset) = artifact_continuation_offset(&chunk)? {
                Some(
                    services
                        .read_artifact_chunk(
                            run_id,
                            chunk.artifact_id.clone(),
                            offset,
                            ARTIFACT_UTF8_LOOKAHEAD_BYTES,
                        )
                        .await?,
                )
            } else {
                None
            };
            artifact_output(&chunk, continuation.as_ref())
        }
        RunCommand::Author { run_id: None, .. } => Err(command_unsupported()),
        RunCommand::Author { run_id: Some(run_id), .. } => {
            let run_id = run_id_value(run_id)?;
            let record = store.get_agent_run(run_id).await?;
            require_run_in(&record, local.common_directory())?;
            let artifact = services.get_author_artifact(run_id).await?;
            debug_output(AUTHOR_COMMAND, &artifact)
        }
        RunCommand::Publish { run_id, yes } => {
            let (_, record) = admit_run(local, store.as_ref(), run_id).await?;
            let sql = Arc::clone(&store);
            let outcome = local
                .stack_mutation(
                    workspace_runtime::jobs::MutationInterruption::Unsupported,
                    move |path, context| {
                        context.checkpoint()?;
                        let repository_path = path.to_str().ok_or_else(|| {
                            Error::RepositoryPathUnavailable { path: path.to_path_buf() }
                        })?;
                        gitvane_core::stack_journal::block_on(publish_author_run(
                            repository_path,
                            &record,
                            sql.as_ref(),
                            git_engine::GitEnvironmentPolicy::HonourCaller,
                            yes,
                        ))
                    },
                )
                .await?;
            debug_output(PUBLISH_COMMAND, &outcome)
        }
        RunCommand::Session { run_id } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            let session = services.get_session_description(run_id).await?;
            session_output(&session)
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
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            run_output(CANCEL_COMMAND, &services.cancel(run_id, revision).await?)
        }
        RunCommand::Finish { run_id, revision } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            run_output(FINISH_COMMAND, &services.finish(run_id, revision).await?)
        }
        RunCommand::Pause { run_id, revision } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            run_output(PAUSE_COMMAND, &services.pause(run_id, revision).await?)
        }
        RunCommand::Resume { run_id, revision } => {
            let (run_id, _) = admit_run(local, store.as_ref(), run_id).await?;
            run_output(RESUME_COMMAND, &services.resume(run_id, revision).await?)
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

pub(crate) fn isolation_required(required: &str) -> Failure {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: required.to_owned(),
            micro_vm_refusal: None,
        },
    }
    .into()
}

pub(crate) fn host_unavailable() -> Failure {
    isolation_required(PERSISTENT_AGENT_RUN_HOST)
}

async fn admit_run(
    local: &Local,
    store: &SqlStore,
    run_id: String,
) -> Result<(AgentRunId, store::AgentRunRecord), Failure> {
    admit_parsed_run(local, store, run_id_value(run_id)?).await
}

async fn admit_parsed_run(
    local: &Local,
    store: &SqlStore,
    run_id: AgentRunId,
) -> Result<(AgentRunId, store::AgentRunRecord), Failure> {
    let record = store.get_agent_run(run_id).await?;
    require_run_in(&record, local.admission()?.common())?;
    Ok((run_id, record))
}

fn require_run_in(record: &store::AgentRunRecord, common: &Path) -> Result<(), Failure> {
    if Path::new(&record.run.repository_id) != common {
        return Err(Error::RepositoryNotInSession { path: None }.into());
    }
    Ok(())
}

fn command_unsupported() -> Failure {
    Error::invalid_agent_run(InvalidRequestSite::CliCommandUnsupported).into()
}

fn remote_unavailable() -> Failure {
    isolation_required(AGENT_REMOTE_UNAVAILABLE)
}

pub async fn subscription_snapshot(store: Arc<SqlStore>, root: &Path) -> Result<Output, Failure> {
    let profile_root = model_providers::model_provider_profile_root(root);
    model_providers::ask_sign_ins(Arc::clone(&store), &profile_root).await?;
    let mut snapshot = model_providers::snapshot_with_probe(store, &profile_root).await?;
    snapshot.accounts.retain(|account| !account.paid_by_key());
    bounded_output(SNAPSHOT_COMMAND, &snapshot, model_text(&snapshot))
}

pub async fn model_with_store(
    command: ModelCommand,
    store: Arc<SqlStore>,
    root: &Path,
    local: Option<&Local>,
) -> Result<Output, Failure> {
    let profile_root = model_providers::model_provider_profile_root(root);
    let (name, revision, mutation) = match command {
        ModelCommand::Snapshot => {
            model_providers::ask_sign_ins(Arc::clone(&store), &profile_root).await?;
            let snapshot = model_providers::snapshot_with_probe(store, &profile_root).await?;
            return bounded_output(SNAPSHOT_COMMAND, &snapshot, model_text(&snapshot));
        }
        ModelCommand::Pool { run_id } => {
            let run_id = run_id_value(run_id)?;
            let local = local.ok_or_else(host_unavailable)?;
            admit_parsed_run(local, store.as_ref(), run_id).await?;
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
            (ADD_COMMAND, revision, AccountRegistryMutation::Add(profile))
        }
        ModelCommand::Remove { account_id, revision } => (
            REMOVE_COMMAND,
            revision,
            AccountRegistryMutation::Remove(account_id_value(account_id)?),
        ),
        ModelCommand::Reorder { account_ids, revision } => {
            let ids: Vec<String> = parse_payload(&account_ids, ORDER_INVALID)?;
            let ids = ids.into_iter().map(account_id_value).collect::<Result<Vec<_>, _>>()?;
            (REORDER_COMMAND, revision, AccountRegistryMutation::Reorder(ids))
        }
        ModelCommand::Enable { account_id, enabled, revision } => (
            ENABLE_COMMAND,
            revision,
            AccountRegistryMutation::SetEnabled { account: account_id_value(account_id)?, enabled },
        ),
        ModelCommand::Concurrency { account_id, cap, revision } => (
            CONCURRENCY_COMMAND,
            revision,
            AccountRegistryMutation::SetConcurrency {
                account: account_id_value(account_id)?,
                concurrency_cap: cap,
            },
        ),
    };
    let snapshot =
        model_providers::mutate_with_probe(store, &profile_root, revision, mutation).await?;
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

pub(crate) fn run_id_value(value: String) -> Result<AgentRunId, Failure> {
    AgentRunId::try_from(value).map_err(Failure::from)
}

fn account_id_value(value: String) -> Result<AccountId, Failure> {
    AccountId::try_from(value).map_err(|reason| Error::AccountRegistry { reason }.into())
}

fn waiting_reason(
    run: &AgentRun,
    known_choice: Option<Option<RepositoryAgentChoice>>,
) -> Option<&'static str> {
    known_choice
        .filter(|choice| is_queued_waiting_for_choice(run.state, *choice))
        .map(|_| copy::AGENT_WAITING_FOR_CHOICE.as_str())
}

fn run_line(run: &AgentRun, repository_choice: Option<Option<RepositoryAgentChoice>>) -> String {
    let failure = run.failure.as_ref().map_or_else(String::new, |failure| {
        let reason = match failure {
            shared_types::agent_runtime::RunFailure::SubscriptionRefreshFailed => {
                texts::errors::shown_reason(AgentRunError::SubscriptionRefreshFailed)
            }
            shared_types::agent_runtime::RunFailure::RunnerHostRejected { cause } => {
                texts::outcomes::host_failure(cause)
            }
            other => texts::words(&other),
        };
        format!("{FAILURE_LABEL}{}", views::sanitize(&reason))
    });
    let waiting = waiting_reason(run, repository_choice)
        .map_or_else(String::new, |reason| format!("{WAITING_LABEL}{reason}"));
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}{}{}",
        run.run_id,
        texts::words(&run.kind),
        state_word(run.state),
        run.revision,
        run.worktree_path.as_deref().map_or_else(String::new, field),
        texts::words(&run.disposition),
        failure,
        waiting
    )
}

fn run_output(name: &'static str, run: &AgentRun) -> Result<Output, Failure> {
    bounded_output(name, run, run_line(run, None))
}

fn artifact_continuation_offset(chunk: &AgentArtifactChunk) -> Result<Option<u64>, Failure> {
    match std::str::from_utf8(&chunk.bytes) {
        Err(error) if error.error_len().is_none() && !chunk.eof => chunk
            .offset
            .checked_add(error.valid_up_to() as u64)
            .map(Some)
            .ok_or_else(artifact_continuation_invalid),
        _ => Ok(None),
    }
}

fn artifact_text<'a>(
    chunk: &'a AgentArtifactChunk,
    continuation: Option<&AgentArtifactChunk>,
) -> Result<&'a str, Failure> {
    match std::str::from_utf8(&chunk.bytes) {
        Ok(text) => Ok(text),
        Err(error) if error.error_len().is_none() && !chunk.eof => {
            let valid_up_to = error.valid_up_to();
            let next = continuation.ok_or_else(artifact_continuation_invalid)?;
            let offset = chunk
                .offset
                .checked_add(valid_up_to as u64)
                .ok_or_else(artifact_continuation_invalid)?;
            if next.offset != offset
                || next.artifact_id != chunk.artifact_id
                || next.bytes.len() > ARTIFACT_UTF8_LOOKAHEAD_BYTES as usize
                || !next.bytes.starts_with(&chunk.bytes[valid_up_to..])
            {
                return Err(artifact_continuation_invalid());
            }
            let valid_character = match std::str::from_utf8(&next.bytes) {
                Ok(text) => !text.is_empty(),
                Err(error) => error.valid_up_to() > 0,
            };
            if !valid_character {
                return Err(artifact_not_utf8(chunk, valid_up_to));
            }
            std::str::from_utf8(&chunk.bytes[..valid_up_to])
                .map_err(|_| artifact_not_utf8(chunk, valid_up_to))
        }
        Err(error) => Err(artifact_not_utf8(chunk, error.valid_up_to())),
    }
}

fn artifact_continuation_invalid() -> Failure {
    Error::Validation { reason: ARTIFACT_CONTINUATION_INVALID.to_owned() }.into()
}

fn artifact_not_utf8(chunk: &AgentArtifactChunk, valid_up_to: usize) -> Failure {
    let position = chunk.offset.saturating_add(valid_up_to as u64);
    Error::Validation { reason: format!("{ARTIFACT_NOT_UTF8} {position}") }.into()
}

fn artifact_output(
    chunk: &AgentArtifactChunk,
    continuation: Option<&AgentArtifactChunk>,
) -> Result<Output, Failure> {
    let content = artifact_text(chunk, continuation)?;
    let mut rendered = String::new();
    let mut displayed_bytes = 0;
    for character in content.chars() {
        let escaped = views::sanitize(&character.to_string());
        if rendered.len() + escaped.len() > ARTIFACT_CHUNK_BYTES as usize {
            break;
        }
        rendered.push_str(&escaped);
        displayed_bytes += character.len_utf8();
    }
    let header = format!(
        "{}\t{}\t{} bytes\teof={}",
        field(&chunk.artifact_id),
        chunk.offset,
        displayed_bytes,
        chunk.eof && displayed_bytes == chunk.bytes.len()
    );
    let text = if rendered.is_empty() { header } else { format!("{header}\n{rendered}") };
    if text.len() > ARTIFACT_CHUNK_BYTES as usize + MAX_HUMAN_OUTPUT_BYTES {
        return Err(result_too_large());
    }
    bounded_output(ARTIFACT_COMMAND, chunk, text)
}

fn debug_output<T: Serialize + std::fmt::Debug>(
    name: &'static str,
    value: &T,
) -> Result<Output, Failure> {
    bounded_output(name, value, field(&texts::words(value)))
}

pub(super) fn state_word(state: RunState) -> String {
    let shown = if state == RunState::Idle { RunState::Completed } else { state };
    texts::words(&shown)
}

fn session_output(session: &SessionDescription) -> Result<Output, Failure> {
    let text = format!("{}\t{}", session.run_id, texts::words(&session.state));
    bounded_output(SESSION_COMMAND, session, text)
}

fn bounded_run_page(
    page: AgentRunPage,
    repository_choice: Option<Option<RepositoryAgentChoice>>,
) -> Result<AgentRunPage, Failure> {
    let (mut rows, mut next_cursor) = page.into_parts();
    loop {
        let page = AgentRunPage::new(rows, next_cursor)?;
        if serialized_result_size(&list_payload(&page, repository_choice))? <= MAX_JSON_RESULT_BYTES
        {
            return Ok(page);
        }
        let (mut current, _) = page.into_parts();
        current.pop();
        let last = current.last().ok_or_else(result_too_large)?;
        next_cursor = Some(format!("{}{RUN_CURSOR_SEPARATOR}{}", last.created_at_ms, last.run_id));
        rows = current;
    }
}

pub fn owners_output(
    snapshot: AgentWorktreeOwnershipSnapshot,
    cursor: Option<String>,
) -> Result<Output, Failure> {
    ownership_page_output(ownership_page(snapshot, cursor)?)
}

fn ownership_page_output(page: OwnershipPage) -> Result<Output, Failure> {
    let text = match &page {
        OwnershipPage::AvailablePage { rows, next_cursor } => {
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
            paged_text(text, next_cursor.as_deref())
        }
        OwnershipPage::RepositoryUnavailable { repository_path } => {
            format!("unavailable\t{}", field(repository_path))
        }
        OwnershipPage::CursorChanged => OWNER_FIELD_UNAVAILABLE.to_owned(),
    };
    bounded_output(OWNERS_COMMAND, &page, text)
}

pub fn owner_field_output(
    snapshot: AgentWorktreeOwnershipSnapshot,
    cursor: String,
    selected_field: OwnershipField,
    offset: usize,
    revision: Option<String>,
) -> Result<Output, Failure> {
    owner_field_result_output(ownership_field(snapshot, cursor, selected_field, offset, revision)?)
}

fn owner_field_result_output(result: OwnershipFieldResult) -> Result<Output, Failure> {
    let text = match &result {
        OwnershipFieldResult::Available { chunk, .. } => field(chunk),
        OwnershipFieldResult::RepositoryUnavailable { repository_path } => {
            format!("{OWNER_FIELD_UNAVAILABLE}\t{}", field(repository_path))
        }
        OwnershipFieldResult::FieldUnavailable { .. } => copy::AGENT_OWNER_FIELD_ABSENT.to_owned(),
        OwnershipFieldResult::WorktreeUnavailable | OwnershipFieldResult::Changed { .. } => {
            OWNER_FIELD_UNAVAILABLE.to_owned()
        }
    };
    bounded_output(OWNER_FIELD_COMMAND, &result, text)
}

fn ownership_field_parser() -> impl TypedValueParser<Value = OwnershipField> {
    PossibleValuesParser::new(OWNERSHIP_FIELDS.map(|(name, _)| name))
        .try_map(|value| parse_ownership_field(&value))
}

fn parse_ownership_field(value: &str) -> Result<OwnershipField, String> {
    OWNERSHIP_FIELDS
        .iter()
        .find(|(name, _)| *name == value)
        .map(|(_, field)| *field)
        .ok_or_else(|| OWNER_FIELD_INVALID.to_owned())
}

fn paged_text(text: String, next_cursor: Option<&str>) -> String {
    match next_cursor {
        Some(cursor) if text.is_empty() => copy::agent_more_cursor(cursor),
        Some(cursor) => format!("{text}\n{}", copy::agent_more_cursor(cursor)),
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

fn run_detail_line(detail: &AgentRunDetail) -> String {
    let mut line = run_line(&detail.run, None);
    if let Some(conflict) = detail.repository_conflict_run_id {
        line.push_str(&format!("\n{REPOSITORY_CONFLICT_LABEL}\t{conflict}"));
    }
    if let Some(wait) = detail.queue_wait {
        let reason = match wait {
            AgentRunQueueWait::Capacity => copy::AGENT_WAIT_CAPACITY,
            AgentRunQueueWait::RepositoryBusy => copy::AGENT_WAIT_REPOSITORY_BUSY,
            AgentRunQueueWait::SignInsInUse => copy::AGENT_WAIT_SIGN_INS,
            AgentRunQueueWait::ForkConfirmation => copy::AGENT_WAIT_FORK,
        };
        line.push_str(&format!("\n{QUEUE_WAIT_LABEL}\t{reason}"));
    }
    line
}

fn detail_text(detail: &AgentRunDetail) -> String {
    let mut lines = vec![run_detail_line(detail)];
    match detail.run.failure.as_ref() {
        Some(shared_types::agent_runtime::RunFailure::AgentCliExited {
            code,
            diagnostic,
            stderr_tail,
            relay_reason,
        }) => {
            lines.push(format!("{AGENT_CLI_EXITED_LABEL}\t{code}"));
            if let Some(diagnostic) = diagnostic {
                lines.push(format!("{CLI_EXIT_DIAGNOSTIC_LABEL}\t{}", field(diagnostic.as_str())));
            }
            if let Some(stderr_tail) = stderr_tail {
                lines.push(format!("{CLI_STDERR_TAIL_LABEL}\t{}", field(stderr_tail.as_str())));
            }
            if let Some(reason) = relay_reason {
                lines.push(format!("{RELAY_END_LABEL}\t{}", texts::words(&reason)));
            }
        }
        Some(shared_types::agent_runtime::RunFailure::ModelAccountRefused { refusal }) => {
            lines.push(texts::errors::shown_reason(refusal));
        }
        Some(shared_types::agent_runtime::RunFailure::SubscriptionRefreshFailed) => {
            lines.push(texts::errors::shown_reason(AgentRunError::SubscriptionRefreshFailed));
        }
        Some(shared_types::agent_runtime::RunFailure::RunnerHostRejected { cause }) => {
            lines.push(views::sanitize(&texts::outcomes::host_failure(cause)));
        }
        Some(shared_types::agent_runtime::RunFailure::AppClosedLeftoversEnded) => {
            lines.push(copy::AGENT_LEFTOVERS_ENDED.to_owned());
        }
        Some(shared_types::agent_runtime::RunFailure::AppClosed) => {
            lines.push(copy::AGENT_APP_CLOSED.to_owned());
        }
        Some(shared_types::agent_runtime::RunFailure::InboxRelayExited { reason }) => {
            lines.push(INBOX_RELAY_EXITED_LABEL.to_owned());
            if let Some(reason) = reason {
                lines.push(format!("{RELAY_END_LABEL}\t{}", texts::words(&reason)));
            }
        }
        _ => {}
    }
    if detail.egress_denial_overflow > 0 {
        lines.push(format!("{EGRESS_DENIED_OVERFLOW_LABEL}\t{}", detail.egress_denial_overflow));
    }
    if detail.egress_allowed_overflow > 0 {
        lines.push(format!("{EGRESS_ALLOWED_OVERFLOW_LABEL}\t{}", detail.egress_allowed_overflow));
    }
    let mut allowed_lines = detail.egress_allowed.iter().take(MAX_HUMAN_ROWS).map(|allowed| {
        let status = match allowed.status {
            Some(status) => status.to_string(),
            None => EGRESS_TUNNEL_LABEL.to_owned(),
        };
        format!(
            "{EGRESS_ALLOWED_LABEL}\t{}\t{}\t{}\t{}",
            field(&allowed.host),
            status,
            allowed.elapsed_ms,
            allowed.observed_at_ms
        )
    });
    let mut denials: Vec<_> = detail.egress_denials.iter().collect();
    denials.sort_by(|left, right| {
        right.count.cmp(&left.count).then_with(|| left.host.cmp(&right.host))
    });
    let mut denial_lines = denials.into_iter().take(MAX_HUMAN_ROWS).map(|denial| {
        let port = match denial.port {
            Some(port) => port.to_string(),
            None => "unknown".to_owned(),
        };
        format!(
            "{EGRESS_DENIED_LABEL}\t{}\t{}\t{}\t{}\t{}\t{}",
            field(&denial.host),
            port,
            texts::words(&denial.reason),
            denial.count,
            denial.first_seen_at_ms,
            denial.last_seen_at_ms
        )
    });
    if let Some(first_denial) = denial_lines.next() {
        lines.push(first_denial);
    }
    if let Some(first_allowed) = allowed_lines.next() {
        lines.push(first_allowed);
    }
    lines.extend(denial_lines);
    lines.extend(allowed_lines);
    lines.extend(detail.steps.iter().take(MAX_HUMAN_ROWS).map(step_line));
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
            "{}\t{}\t{}\t{}\t{}\t{}",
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
            Output::line(
                LEASE_BREAK_COMMAND,
                &BrokenLease { lease_id },
                &copy::AGENT_LEASE_BREAK_REQUESTED,
            )
        }
        AgentLeaseCommand::Repair { dry_run } => {
            let local = target.local()?;
            let admission = local.admission()?;
            let outcome = repair_repository_lease(local.scope(), admission, dry_run)?;
            let diagnosis = match outcome.diagnosis {
                RepositoryLeaseDiagnosis::Healthy => "healthy",
                RepositoryLeaseDiagnosis::Foreign => "foreign",
                RepositoryLeaseDiagnosis::Malformed => "malformed",
                RepositoryLeaseDiagnosis::HalfRemoved => "half_removed",
            };
            let action = if outcome.repaired { "repaired" } else { "unchanged" };
            let mut line = copy::agent_lease_control(diagnosis, action);
            if let Some(backup) = &outcome.backup {
                line.push_str(&format!("; {}", copy::agent_lease_backup(backup.display())));
            }
            line.push('\n');
            Output::new(LEASE_REPAIR_COMMAND, &outcome, line)
        }
    }
}
