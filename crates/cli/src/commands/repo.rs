use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use serde::Serialize;
use serde_json::Value;
use shared_errors::Error;
use shared_types::{AppSettings, CommitIdentity, RepositoryEndpoint, RepositoryUnavailableReason};
use std::path::PathBuf;
use std::time::Duration;
use workspace_runtime::operational_repository;
use workspace_runtime::operational_settings;
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_scope::{RepositoryScope, repository_identity_from_directory};
use workspace_runtime::repository_watch::{
    RepositoryWatchEvent, RepositoryWatchService, RepositoryWatchSubscription,
};

const OPEN_COMMAND: &str = "repo.open";
const IDENTITY_COMMAND: &str = "repo.identity";
const STORE_COMMAND: &str = "repo.store";
const STATE_COMMAND: &str = "repo.state";
const WATCH_COMMAND: &str = "repo.watch";
const GRANT_LIST_COMMAND: &str = "repo.grant.list";
const GRANT_REVOKE_COMMAND: &str = "repo.grant.revoke";
const SETTINGS_SHOW_COMMAND: &str = "repo.settings.show";
const SETTINGS_SET_COMMAND: &str = "repo.settings.set";
const PATH_CANONICALIZE_COMMAND: &str = "repo.path.canonicalize";
const PATH_PROBE_COMMAND: &str = "repo.path.probe";
const OPEN_ABOUT: &str = "Open and grant a local repository";
const IDENTITY_ABOUT: &str = "Show repository and commit identity";
const STORE_ABOUT: &str = "Show the application store identity";
const STATE_ABOUT: &str = "Read one or more worktree states";
const WATCH_ABOUT: &str = "Wait for a repository change";
const GRANT_ABOUT: &str = "Inspect and revoke repository grants";
const SETTINGS_ABOUT: &str = "Inspect and save application settings";
const PATH_ABOUT: &str = "Inspect paths without opening a repository";
const PATH_CANONICALIZE_ABOUT: &str = "Resolve a path to its canonical form";
const PATH_PROBE_ABOUT: &str = "Check whether a path exists";
const SETTINGS_INVALID: &str = "settings must be a complete AppSettings JSON object";
const GRANT_REVOKED: &str = "grant record removed; GUI scopes that are already active remain authorized until the GUI process re-admits the repository\n";
const GRANT_ABSENT: &str = "grant absent in store; GUI scopes that are already active remain authorized until the GUI process re-admits the repository\n";
const AVAILABLE: &str = "available";
const UNAVAILABLE: &str = "unavailable";
const WATCH_OWNER: &str = "gv";
const WATCH_GENERATION: u32 = 0;
const WATCH_TIMEOUT: &str = "repository watch timed out";
const WATCH_OWNER_MISSING: &str = "repository watch owner is unavailable";
const WATCH_CHANGE: &str = "change";
const WATCH_ERROR: &str = "error";
const WATCH_MISSING: &str = "unavailable (missing repository)";
const WATCH_INVALID: &str = "unavailable (invalid repository)";
const WATCH_PERMISSION: &str = "unavailable (permission denied)";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const REMOTE_GLOBAL_UNSUPPORTED: &str = "repository controls are unavailable for remote targets";
const DEFAULT_WATCH_TIMEOUT_SECONDS: u64 = 30;

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RepoCommand {
    #[command(about = OPEN_ABOUT)]
    Open {
        #[arg(value_parser = crate::parse_path, help = "Filesystem path to inspect")]
        path: PathBuf,
    },
    #[command(about = IDENTITY_ABOUT)]
    Identity,
    #[command(about = STORE_ABOUT)]
    Store,
    #[command(about = STATE_ABOUT)]
    State {
        #[arg(value_name = "WORKTREE_PATH", value_parser = crate::parse_text, help = "Worktree paths to inspect")]
        paths: Vec<String>,
    },
    #[command(about = WATCH_ABOUT)]
    Watch {
        #[arg(long, default_value_t = DEFAULT_WATCH_TIMEOUT_SECONDS, help = "Maximum seconds to wait for a repository change")]
        timeout_seconds: u64,
    },
    #[command(about = GRANT_ABOUT)]
    Grant {
        #[command(subcommand)]
        command: GrantCommand,
    },
    #[command(about = PATH_ABOUT)]
    Path {
        #[command(subcommand)]
        command: PathCommand,
    },
    #[command(about = SETTINGS_ABOUT)]
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum GrantCommand {
    #[command(about = "List repository grants")]
    List,
    #[command(about = "Revoke a repository grant")]
    Revoke {
        #[arg(value_parser = crate::parse_text, help = "Repository identity to revoke")]
        identity: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PathCommand {
    #[command(about = PATH_CANONICALIZE_ABOUT)]
    Canonicalize {
        #[arg(value_parser = crate::parse_text, help = "Filesystem path to resolve")]
        path: String,
    },
    #[command(about = PATH_PROBE_ABOUT)]
    Probe {
        #[arg(value_parser = crate::parse_text, help = "Filesystem path to check")]
        path: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum SettingsCommand {
    #[command(about = "Show repository settings")]
    Show,
    #[command(about = "Save repository settings")]
    Set {
        #[arg(value_name = "SETTINGS_JSON", value_parser = crate::parse_text, help = "JSON repository settings to save")]
        settings: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IdentityResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository_path: Option<String>,
    commit: Option<CommitIdentity>,
    change_token: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WatchResult {
    subscription: RepositoryWatchSubscription,
    event: RepositoryWatchEvent,
    change_token: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GrantRevocation {
    identity: String,
    removed_from_store: bool,
    active_gui_scopes_remain_authorized_until_readmission: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GrantRecord {
    identity: String,
    canonical_path: String,
    granted_at_unix_seconds: i64,
    active: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GrantRecords {
    grants: Vec<GrantRecord>,
    unreadable_count: usize,
}

pub fn global(command: &RepoCommand) -> bool {
    matches!(
        command,
        RepoCommand::Open { .. }
            | RepoCommand::Path { .. }
            | RepoCommand::Store
            | RepoCommand::Grant { .. }
            | RepoCommand::Settings { .. }
    )
}

pub fn run_global(command: RepoCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() {
        return Err(Error::Validation { reason: REMOTE_GLOBAL_UNSUPPORTED.to_owned() }.into());
    }
    if let RepoCommand::Path { command } = command {
        return match command {
            PathCommand::Canonicalize { path } => {
                let canonical = workspace_runtime::path_probe::canonicalize_repository_path(&path)?;
                Output::new(PATH_CANONICALIZE_COMMAND, &canonical, format!("{canonical}\n"))
            }
            PathCommand::Probe { path } => {
                let exists = workspace_runtime::path_probe::repository_path_exists(&path)?;
                Output::new(PATH_PROBE_COMMAND, &exists, format!("{exists}\n"))
            }
        };
    }
    let directory = data_dir::app_data_dir()?;
    let store = store::open_peer_sql_store(&directory)?;
    match command {
        RepoCommand::Open { path } => {
            let scope = RepositoryScope::default();
            let canonical = operational_repository::open_repository(&store, &scope, &path)?;
            let endpoint = RepositoryEndpoint::Local { path: canonical.clone() };
            Output::new(OPEN_COMMAND, &endpoint, format!("{}\n", canonical.display()))
        }
        RepoCommand::Store => {
            let instance = store::CacheInstance::cli()?;
            let (cache, _) = store::open_cache_store(&directory, &instance)?;
            let identity = store::store_identity(&cache, &store)?;
            Output::new(
                STORE_COMMAND,
                &identity,
                format!("{} schema {}\n", identity.file_name, identity.schema_version),
            )
        }
        RepoCommand::Grant { command } => {
            let scope = RepositoryScope::default();
            match command {
                GrantCommand::List => {
                    let listed = operational_repository::list_repository_grants(&store, &scope)?;
                    let list = GrantRecords {
                        grants: listed
                            .grants
                            .into_iter()
                            .map(|grant| GrantRecord {
                                identity: grant.identity,
                                canonical_path: grant.canonical_path,
                                granted_at_unix_seconds: grant.granted_at_unix_seconds,
                                active: None,
                            })
                            .collect(),
                        unreadable_count: listed.unreadable_count,
                    };
                    let text = list
                        .grants
                        .iter()
                        .map(|grant| format!("{} {}\n", grant.identity, grant.canonical_path))
                        .collect();
                    Output::new(GRANT_LIST_COMMAND, &list, text)
                }
                GrantCommand::Revoke { identity } => {
                    let removed_from_store =
                        operational_repository::revoke_repository_grant(&store, &scope, &identity)?;
                    let result = GrantRevocation {
                        identity,
                        removed_from_store,
                        active_gui_scopes_remain_authorized_until_readmission: true,
                    };
                    Output::new(
                        GRANT_REVOKE_COMMAND,
                        &result,
                        if removed_from_store { GRANT_REVOKED } else { GRANT_ABSENT }.to_owned(),
                    )
                }
            }
        }
        RepoCommand::Settings { command } => match command {
            SettingsCommand::Show => {
                let settings = operational_settings::app_settings(&store)?;
                Output::new(SETTINGS_SHOW_COMMAND, &settings, settings_text(&settings))
            }
            SettingsCommand::Set { settings } => {
                let value: Value = serde_json::from_str(&settings)
                    .map_err(|_| Error::Validation { reason: SETTINGS_INVALID.to_owned() })?;
                let expected = serde_json::to_value(AppSettings::default())
                    .map_err(|_| Error::Validation { reason: SETTINGS_INVALID.to_owned() })?;
                if !settings_fields_exact(&value, &expected) {
                    return Err(Error::Validation { reason: SETTINGS_INVALID.to_owned() }.into());
                }
                let parsed: AppSettings = serde_json::from_value(value)
                    .map_err(|_| Error::Validation { reason: SETTINGS_INVALID.to_owned() })?;
                operational_settings::save_app_settings(&store, &parsed)?;
                Output::new(SETTINGS_SET_COMMAND, &parsed, settings_text(&parsed))
            }
        },
        _ => Err(result_mismatch("repo")),
    }
}

fn settings_fields_exact(value: &Value, expected: &Value) -> bool {
    match expected {
        Value::Object(fields) => match value {
            Value::Object(given) => {
                given.len() == fields.len()
                    && fields.iter().all(|(key, expected_value)| {
                        given
                            .get(key)
                            .is_some_and(|value| settings_fields_exact(value, expected_value))
                    })
            }
            _ => false,
        },
        _ => true,
    }
}

fn settings_text(settings: &AppSettings) -> String {
    format!(
        "review order v{}; dependency scan {}; branch integration {:?}\n",
        settings.review_order.version,
        if settings.dependency_insights.online_scan_enabled { "online" } else { "offline" },
        settings.branch_integration.default_operation,
    )
}

pub async fn run(command: RepoCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        RepoCommand::Identity => {
            let (repository, repository_path) = match target {
                Target::Local(local) => (
                    Some(repository_identity_from_directory(local.path())?.as_str().to_owned()),
                    None,
                ),
                Target::Remote(_) => (None, Some(target.repository_path()?.to_owned())),
            };
            let result = target.read(ReadOperation::CommitIdentity {}).await?;
            let ReadResult::CommitIdentity(commit) = result else {
                return Err(result_mismatch(IDENTITY_COMMAND));
            };
            let result = target.read(ReadOperation::ChangeToken {}).await?;
            let ReadResult::ChangeToken(change_token) = result else {
                return Err(result_mismatch(IDENTITY_COMMAND));
            };
            let identity = IdentityResult { repository, repository_path, commit, change_token };
            let text = match (&identity.repository, &identity.repository_path) {
                (Some(repository), _) => format!("{repository}\n"),
                (_, Some(path)) => format!("{path}\n"),
                _ => return Err(result_mismatch(IDENTITY_COMMAND)),
            };
            Output::new(IDENTITY_COMMAND, &identity, text)
        }
        RepoCommand::State { paths } => {
            if paths.is_empty() {
                let worktree_path = target.repository_path()?.to_owned();
                let result = target.read(ReadOperation::WorktreeState { worktree_path }).await?;
                let ReadResult::WorktreeState(state) = result else {
                    return Err(result_mismatch(STATE_COMMAND));
                };
                let status = if state.worktree.unavailable_reason.is_some() {
                    UNAVAILABLE
                } else {
                    AVAILABLE
                };
                return Output::new(
                    STATE_COMMAND,
                    &state,
                    format!("{} {status}\n", state.worktree.path),
                );
            }
            let paths = paths
                .iter()
                .map(|path| target.worktree_read_path_argument(path))
                .collect::<Result<Vec<_>, _>>()?;
            let result = target.read(ReadOperation::WorktreeStates { paths }).await?;
            let ReadResult::WorktreeStates(states) = result else {
                return Err(result_mismatch(STATE_COMMAND));
            };
            let text = states
                .iter()
                .map(|read| {
                    let status = match &read.state {
                        Some(state) if state.worktree.unavailable_reason.is_none() => AVAILABLE,
                        _ => UNAVAILABLE,
                    };
                    format!("{} {status}\n", read.path)
                })
                .collect();
            Output::new(STATE_COMMAND, &states, text)
        }
        RepoCommand::Watch { timeout_seconds } => watch(target, timeout_seconds).await,
        _ => Err(result_mismatch("repo")),
    }
}

async fn watch(target: &Target, timeout_seconds: u64) -> Result<Output, Failure> {
    let local = target.local()?;
    let path = local
        .path()
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|_| Error::Ipc { detail: WATCH_OWNER_MISSING.to_owned() })
    });
    service.reset_owner(WATCH_OWNER, WATCH_OWNER)?;
    let request = service
        .begin_subscription(WATCH_OWNER, WATCH_OWNER)?
        .ok_or_else(|| Error::Ipc { detail: WATCH_OWNER_MISSING.to_owned() })?;
    let subscription = service.subscribe(WATCH_OWNER, request, path, WATCH_GENERATION)?;
    let event = tokio::time::timeout(Duration::from_secs(timeout_seconds), receiver.recv())
        .await
        .map_err(|_| Error::Validation { reason: WATCH_TIMEOUT.to_owned() })
        .and_then(|event| {
            event.ok_or_else(|| Error::Ipc { detail: WATCH_OWNER_MISSING.to_owned() })
        });
    let cleanup = service.unsubscribe(WATCH_OWNER, WATCH_OWNER, subscription.subscription);
    let event = Failure::settle(event.map_err(Failure::from), cleanup)?;
    let change_token = if event.unavailable_reason.is_some() {
        None
    } else {
        let result = target.read(ReadOperation::ChangeToken {}).await?;
        let ReadResult::ChangeToken(token) = result else {
            return Err(result_mismatch(WATCH_COMMAND));
        };
        Some(token)
    };
    let result = WatchResult { subscription, event, change_token };
    Output::new(WATCH_COMMAND, &result, watch_event_text(&result.event))
}

pub fn watch_event_text(event: &RepositoryWatchEvent) -> String {
    let state = match event.unavailable_reason {
        Some(RepositoryUnavailableReason::Missing) => WATCH_MISSING,
        Some(RepositoryUnavailableReason::InvalidRepository) => WATCH_INVALID,
        Some(RepositoryUnavailableReason::PermissionDenied) => WATCH_PERMISSION,
        None if event.error.is_some() => WATCH_ERROR,
        None => WATCH_CHANGE,
    };
    match event.error.as_deref() {
        Some(error) => format!("{state} {}: {}\n", event.sequence, views::sanitize(error)),
        None => format!("{state} {}\n", event.sequence),
    }
}
