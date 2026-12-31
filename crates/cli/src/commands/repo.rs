use crate::GlobalArgs;
use crate::data_dir;
use crate::live_client;
use crate::reply::{Failure, Output, expect_read, expect_variant, result_mismatch};
use crate::target::{REPOSITORY_PATH_NOT_UTF8, Target};
use crate::views;
use clap::{Args, Subcommand};
use gitvane_core::preview_values::preview_values;
use serde::Serialize;
use shared_errors::Error;
use shared_types::agent_tooling::ModelField;
use shared_types::durable::DEFAULT_INTERFACE_SCALE_PERCENT;
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::remote_protocol::ProtocolText;
use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::settings_id::SettingId;
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingDescriptor, SettingScope};
use shared_types::{
    AppSettings, CommitIdentity, RepositoryAgentChoice, RepositoryEndpoint, RepositorySettings,
    RepositoryUnavailableReason,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::agent_notes::{set_agent_notes_allowed, show_agent_notes_allowed};
use workspace_runtime::agent_runs::{
    confirm_fork_commit, set_repository_choice, show_repository_choice,
};
use workspace_runtime::explain_answers::{ExplainAnswers, ForgottenAnswers};
use workspace_runtime::live_control::{LiveOperation, LiveResult};
use workspace_runtime::operational_repository;
use workspace_runtime::operational_settings;
use workspace_runtime::preview::forget_preview_places;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::recent_repositories::RemoteSessions;
use workspace_runtime::repository_registry::LabelPolicy;
use workspace_runtime::repository_scope::{RepositoryScope, repository_identity_from_directory};
use workspace_runtime::repository_watch::{
    RepositoryWatchEvent, RepositoryWatchService, RepositoryWatchSubscription,
};
use workspace_runtime::tool_permissions::{
    ToolGroup, ToolPermission, ToolPermissions, set_provider_web_allowed, set_tool_permission,
    show_provider_web_allowed, show_tool_permissions,
};

pub mod rules;

const RULES_ABOUT: &str = "Rules that every agent run of this repository is told";
const SKILLS_ABOUT: &str = "Skill files of this repository that agent runs are given";
const SERVERS_ABOUT: &str = "MCP servers that runs on this computer are given";
const OPEN_COMMAND: &str = "repo.open";
const IDENTITY_COMMAND: &str = "repo.identity";
const STORE_COMMAND: &str = "repo.store";
const RECENT_LIST_COMMAND: &str = "repo.recent.list";
const RECENT_SET_COMMAND: &str = "repo.recent.set";
const RECENT_REMOVE_COMMAND: &str = "repo.recent.remove";
const RECENT_PIN_COMMAND: &str = "repo.recent.pin";
const RECENT_UNPIN_COMMAND: &str = "repo.recent.unpin";
const RECENT_RELOCATE_COMMAND: &str = "repo.recent.relocate";
const RECENT_ENTRIES_INVALID: &str = "invalid recent repository entries";
const STATE_COMMAND: &str = "repo.state";
const WATCH_COMMAND: &str = "repo.watch";
const GRANT_LIST_COMMAND: &str = "repo.grant.list";
const GRANT_REVOKE_COMMAND: &str = "repo.grant.revoke";
const GRANT_REGRANT_COMMAND: &str = "repo.grant.regrant";
const SETTINGS_SHOW_COMMAND: &str = "repo.settings.show";
const SETTINGS_SET_COMMAND: &str = "repo.settings.set";
const SETTINGS_UNSET_COMMAND: &str = "repo.settings.unset";
const SETTINGS_NOT_UNSETTABLE: &str = "agent settings cannot be unset; set a value instead";
const SETTINGS_GET_COMMAND: &str = "repo.settings.get";
const SETTINGS_PATH_COMMAND: &str = "repo.settings.path";
const SETTINGS_PATH_ABOUT: &str = "Print the settings file path of the selected scope";
const SETTINGS_APP_REMOTE_UNSUPPORTED: &str = "application settings are local-only";
const SETTINGS_SIGNING_REMOTE_UNSUPPORTED: &str = "signing settings are local-only";
const SETTINGS_UNKNOWN_KEY: &str = "unknown settings key";
const SETTINGS_BAD_VALUE: &str = "invalid settings value";
const SETTINGS_VALUE_SERIALIZATION: &str = "could not serialize setting value";
const SETTINGS_DEFAULT_VALUE: &str = "default";
const SETTINGS_RESET_ALL_VALUE: &str = "true";
const SETTINGS_SHOW_ABOUT: &str = "Show application and repository settings";
const SETTINGS_SET_ABOUT: &str = "Set one application or repository setting";
const SETTINGS_UNSET_ABOUT: &str = "Restore the default of one application or repository setting";
const SETTINGS_GET_ABOUT: &str = "Get one application setting";
const SETTINGS_KEY_HELP: &str = concat!(
    "Typed setting key with app. or repository. scope, agents.runs, \
    agents.notes, agents.web or agents.tools.<read|worktree|reviews|tickets|delivery>, which counts only once agents are \
    allowed in the repository. The choices of agents.runs: ",
    gitvane_core::docs_page!("agents.md")
);
const SETTINGS_VALUE_HELP: &str = "Value for the selected key";
const SETTINGS_APP_LABEL: &str = "application";
const SETTINGS_REPOSITORY_LABEL: &str = "repository";
const SETTINGS_REVIEW_ORDER_LABEL: &str = "review order";
const SETTINGS_DEPENDENCY_SCAN_LABEL: &str = "dependency scan";
const SETTINGS_BRANCH_INTEGRATION_LABEL: &str = "branch integration";
const SETTINGS_WORKTREES_LABEL: &str = "worktrees";
const SETTINGS_SIGNING_LABEL: &str = "signing";
const SETTINGS_STRUCTURAL_MERGE_LABEL: &str = "structural merge";
const SETTINGS_ONLINE: &str = "online";
const SETTINGS_OFFLINE: &str = "offline";
const SETTINGS_ENABLED: &str = "enabled";
const SETTINGS_DISABLED: &str = "disabled";
const SETTINGS_APP_KEY_ALIASES: &[&str] = &[
    "automaticFetch.",
    "diffLayout",
    "diffScope",
    "afterReviewSubmit",
    "performance.",
    "agents.",
    "sandboxing.",
    "worktrees.",
    "feedback.",
];
const SETTINGS_KEYBOARD_PREFIX: &str = "keyboard.";
const SETTINGS_REPOSITORY_PREFIX: &str = "repository.";
const AGENTS_RUNS_KEY: &str = "agents.runs";
const AGENTS_RUNS_REMOTE_UNSUPPORTED: &str =
    "the agent run choice and tool permissions are local-only; set them with gv on this computer";
const AGENTS_TOOLS_PREFIX: &str = "agents.tools.";
const AGENTS_NOTES_KEY: &str = "agents.notes";
const AGENTS_NOTES_ON: &str = "on";
const AGENTS_NOTES_OFF: &str = "off";
const AGENTS_WEB_KEY: &str = "agents.web";
const AGENTS_TOOLS_CONDITION: &str =
    " (agents.tools counts only once agents are allowed in this repository)";
const AGENTS_TOOLS_MIXED: &str = "mixed";
const AGENTS_TOOLS_NEED_TERMINAL: &str =
    "agents cannot change what they may do; changing a tool permission needs a terminal";
const AGENTS_RUNS_LABEL: &str = "agents.runs";
const PATH_CANONICALIZE_COMMAND: &str = "repo.path.canonicalize";
const PATH_PROBE_COMMAND: &str = "repo.path.probe";
const CONFIRM_FORK_COMMAND: &str = "repo.confirm_fork";
const CONFIRM_FORK_ABOUT: &str =
    "Confirm that a commit from outside this repository may run agents and checks as you";
const CONFIRM_FORK_REMOTE_UNSUPPORTED: &str =
    "fork confirmation is local-only; confirm it with gv on this computer";
const OPEN_ABOUT: &str = "Open and grant a repository, locally or on a running daemon";
const IDENTITY_ABOUT: &str = "Show repository and commit identity";
const STORE_ABOUT: &str = "Show the application store identity";
const STATE_ABOUT: &str = "Read one or more worktree states";
const WATCH_ABOUT: &str = "Wait for a repository change";
const GRANT_ABOUT: &str = "Inspect and revoke repository grants";
const SETTINGS_ABOUT: &str = "Inspect application and repository settings";
const PATH_ABOUT: &str = "Inspect paths without opening a repository";
const PATH_CANONICALIZE_ABOUT: &str = "Resolve a path to its canonical form";
const PATH_PROBE_ABOUT: &str = "Check whether a path exists";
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
const REMOTE_GRANT_REQUIRED: &str = "a remote repository open needs a grant label";
const REMOTE_GLOBAL_UNSUPPORTED: &str = "repository controls are unavailable for remote targets";
const DEFAULT_WATCH_TIMEOUT_SECONDS: u64 = 30;

fn remote_settings_refusal() -> Failure {
    Error::Validation { reason: SETTINGS_APP_REMOTE_UNSUPPORTED.to_owned() }.into()
}

fn is_agents_key(key: &str) -> bool {
    [AGENTS_RUNS_KEY, AGENTS_NOTES_KEY, AGENTS_WEB_KEY].contains(&key)
        || key.starts_with(AGENTS_TOOLS_PREFIX)
}

fn agents_tool_group(key: &str) -> Result<ToolGroup, Error> {
    key.strip_prefix(AGENTS_TOOLS_PREFIX)
        .and_then(ToolGroup::parse)
        .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })
}

fn agents_runs_remote_refusal() -> Failure {
    Error::Validation { reason: AGENTS_RUNS_REMOTE_UNSUPPORTED.to_owned() }.into()
}

fn confirm_fork_remote_refusal() -> Failure {
    Error::Validation { reason: CONFIRM_FORK_REMOTE_UNSUPPORTED.to_owned() }.into()
}

pub fn validate_settings_target(
    command: &super::Command,
    global: &GlobalArgs,
) -> Result<(), Failure> {
    if global.remote.is_none() && global.daemon.is_none() {
        return Ok(());
    }
    match command {
        super::Command::Settings { .. } => Err(remote_settings_refusal()),
        super::Command::Repo { command: RepoCommand::ConfirmFork { .. } } => {
            Err(confirm_fork_remote_refusal())
        }
        super::Command::Repo {
            command:
                RepoCommand::Settings {
                    command:
                        SettingsCommand::Get { key }
                        | SettingsCommand::Set { key, .. }
                        | SettingsCommand::Unset { key },
                },
        } if is_agents_key(key) => Err(agents_runs_remote_refusal()),
        super::Command::Repo {
            command:
                RepoCommand::Settings {
                    command:
                        SettingsCommand::Get { key }
                        | SettingsCommand::Set { key, .. }
                        | SettingsCommand::Unset { key },
                },
        } => match SettingsKey::parse(key)?.remote_refusal() {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RepoCommand {
    #[command(about = "Inspect and replace recent repositories")]
    Recent {
        #[command(subcommand)]
        command: RecentCommand,
    },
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
    #[command(about = RULES_ABOUT)]
    Rules {
        #[command(subcommand)]
        command: rules::RulesCommand,
    },
    #[command(about = SKILLS_ABOUT)]
    Skills {
        #[command(subcommand)]
        command: rules::SkillsCommand,
    },
    #[command(about = SERVERS_ABOUT)]
    Servers {
        #[command(subcommand)]
        command: rules::ServersCommand,
    },
    #[command(about = CONFIRM_FORK_ABOUT)]
    ConfirmFork {
        #[arg(value_parser = crate::parse_text, help = "Full commit id to confirm for agent runs and checks")]
        commit: String,
    },
}

crate::value_enum! { pub enum RecentProfileArg => RecentRepositoryProfile { Release, Development, E2e, } }

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RecentCommand {
    #[command(about = "List recent repositories")]
    List {
        #[arg(long, value_enum, default_value_t = RecentProfileArg::Release, help = "Recent repository profile to list")]
        profile: RecentProfileArg,
    },
    #[command(about = "Replace recent repositories from a JSON array")]
    Set {
        #[arg(long, value_enum, default_value_t = RecentProfileArg::Release, help = "Recent repository profile to replace")]
        profile: RecentProfileArg,
        #[arg(value_parser = crate::parse_text, help = "Recent repositories as a JSON array")]
        entries: String,
    },
    #[command(about = "Remove one repository from the recent list")]
    Remove {
        #[command(flatten)]
        entry: RecentEntryArgs,
    },
    #[command(about = "Point a recent repository at the directory it was moved to")]
    Relocate {
        #[command(flatten)]
        entry: RecentEntryArgs,
        #[arg(help = "Directory that holds the repository now")]
        to: PathBuf,
    },
    #[command(about = "Pin a recent repository and print the pinned paths")]
    Pin {
        #[command(flatten)]
        entry: RecentEntryArgs,
    },
    #[command(about = "Unpin a recent repository and print the pinned paths")]
    Unpin {
        #[command(flatten)]
        entry: RecentEntryArgs,
    },
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct RecentEntryArgs {
    #[arg(long, value_enum, default_value_t = RecentProfileArg::Release, help = "Recent repository profile to change")]
    profile: RecentProfileArg,
    #[arg(value_parser = crate::parse_text, help = "Repository path as gv repo recent list --json prints it")]
    path: String,
}

async fn set_pinned(
    store: &store::SqlStore,
    entry: RecentEntryArgs,
    pinned: bool,
    command: &'static str,
) -> Result<Output, Failure> {
    let profile = entry.profile.into();
    store.set_pinned_repository(profile, entry.path, pinned).await?;
    let pins = store.list_pinned_repositories(profile).await?;
    let text = pins.iter().map(|path| format!("{}\n", views::sanitize(path))).collect::<String>();
    Output::new(command, &pins, text)
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum GrantCommand {
    #[command(about = "List repository grants")]
    List,
    #[command(about = "Grant access again to a changed repository at this path")]
    Regrant {
        #[arg(value_parser = crate::parse_path, help = "Repository path to grant again")]
        path: PathBuf,
    },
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
    #[command(about = SETTINGS_SHOW_ABOUT)]
    Show,
    #[command(about = SETTINGS_GET_ABOUT)]
    Get {
        #[arg(value_name = "KEY", value_parser = crate::parse_text, help = SETTINGS_KEY_HELP)]
        key: String,
    },
    #[command(about = SETTINGS_PATH_ABOUT)]
    Path,
    #[command(about = SETTINGS_SET_ABOUT)]
    Set {
        #[arg(value_name = "KEY", value_parser = crate::parse_text, help = SETTINGS_KEY_HELP)]
        key: String,
        #[arg(value_name = "VALUE", help = SETTINGS_VALUE_HELP)]
        value: String,
    },
    #[command(about = SETTINGS_UNSET_ABOUT)]
    Unset {
        #[arg(value_name = "KEY", value_parser = crate::parse_text, help = SETTINGS_KEY_HELP)]
        key: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsScope {
    app: AppSettings,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsScopes {
    app: AppSettings,
    signing: shared_types::SigningSettings,
    #[serde(serialize_with = "serialize_resolved_repository")]
    repository: RepositorySettings,
    agents_runs: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    agents_tools: BTreeMap<&'static str, &'static str>,
    agents_notes: &'static str,
    agents_web: &'static str,
}

fn agents_tools_display(permissions: ToolPermissions) -> BTreeMap<&'static str, &'static str> {
    permissions
        .into_iter()
        .map(|(group, permission)| {
            (group.key(), permission.map_or(AGENTS_TOOLS_MIXED, ToolPermission::key))
        })
        .collect()
}

fn agents_notes_display(allowed: bool) -> &'static str {
    match allowed {
        true => AGENTS_NOTES_ON,
        false => AGENTS_NOTES_OFF,
    }
}

fn agents_runs_display(choice: Option<RepositoryAgentChoice>) -> String {
    match choice {
        Some(choice) => {
            gitvane_core::agent_run_choice_copy::agent_run_choice_key(choice).to_owned()
        }
        None => gitvane_core::agent_run_choice_copy::AGENT_RUN_CHOICE_NOT_SET_TEXT.to_owned(),
    }
}

fn swap_in<T>(
    settings: &mut SettingsScopes,
    slot: fn(&mut SettingsScopes) -> &mut T,
    current: &mut T,
    key: &SettingsKey,
    value: &str,
) -> Result<(), Error> {
    std::mem::swap(slot(settings), current);
    let applied = key.apply(settings, value);
    std::mem::swap(slot(settings), current);
    applied
}

fn apply_key(
    store: &store::SqlStore,
    common: Option<&std::path::Path>,
    settings: &mut SettingsScopes,
    key: &SettingsKey,
    value: &str,
) -> Result<(), Error> {
    match common.filter(|_| key.is_repository()) {
        Some(common) => {
            settings.repository =
                workspace_runtime::repository_settings::update(store, common, |current| {
                    swap_in(settings, |scopes| &mut scopes.repository, current, key, value)
                })?;
        }
        None => {
            settings.app = operational_settings::update_app_settings(store, |current| {
                swap_in(settings, |scopes| &mut scopes.app, current, key, value)
            })?;
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct RepositorySettingsScope {
    #[serde(serialize_with = "serialize_resolved_repository")]
    repository: RepositorySettings,
}

fn resolved_repository(settings: &RepositorySettings) -> Result<serde_json::Value, Error> {
    let mut value = setting_value(settings)?;
    for descriptor in repository_descriptors() {
        let resolved = settings
            .toggle(descriptor.id)
            .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })?;
        let pointer = format!("/{}", descriptor.id.key().replace('.', "/"));
        *value
            .pointer_mut(&pointer)
            .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })? =
            serde_json::Value::Bool(resolved);
    }
    Ok(value)
}

fn serialize_resolved_repository<S: serde::Serializer>(
    settings: &RepositorySettings,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    resolved_repository(settings).map_err(serde::ser::Error::custom)?.serialize(serializer)
}

fn setting_output(key: SettingsKey, settings: &SettingsScopes) -> Result<Output, Failure> {
    let value = key.value(settings)?;
    setting_value_output(value)
}

fn setting_value_output(value: serde_json::Value) -> Result<Output, Failure> {
    let text = match &value {
        serde_json::Value::String(value) => value.clone(),
        _ => value.to_string(),
    };
    Output::new(SETTINGS_GET_COMMAND, &value, format!("{text}\n"))
}

fn path_output(path: Result<std::path::PathBuf, Error>) -> Result<Output, Failure> {
    let path = path?;
    let text = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
    Output::new(SETTINGS_PATH_COMMAND, &text, format!("{text}\n"))
}

impl SettingsCommand {
    pub fn require_repository_scope(&self) -> Result<(), Error> {
        let (Self::Get { key } | Self::Set { key, .. } | Self::Unset { key }) = self else {
            return Ok(());
        };
        if SettingsKey::parse(key)?.is_repository() {
            Ok(())
        } else {
            Err(Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })
        }
    }
}

pub fn run_app_settings(command: SettingsCommand) -> Result<Output, Failure> {
    let directory = data_dir::app_data_dir()?;
    let store = store::open_peer_sql_store(&directory)?;
    let mut settings = SettingsScopes {
        app: operational_settings::app_settings(&store)?,
        signing: git_engine::get_signing_settings(
            None,
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )?,
        repository: RepositorySettings::default(),
        agents_runs: agents_runs_display(None),
        agents_tools: BTreeMap::new(),
        agents_notes: AGENTS_NOTES_OFF,
        agents_web: AGENTS_NOTES_OFF,
    };
    let command_name = match command {
        SettingsCommand::Show => SETTINGS_SHOW_COMMAND,
        SettingsCommand::Path => return path_output(store::global_settings_path(&store)),
        SettingsCommand::Get { key } => {
            return setting_output(SettingsKey::parse_app(&key)?, &settings);
        }
        SettingsCommand::Set { key, value } => {
            let key = SettingsKey::parse_app(&key)?;
            let value = key.checked_value(&value)?;
            if key.signing_config_key().is_some() {
                key.store_signing_value(value)?;
            } else {
                apply_key(&store, None, &mut settings, &key, value)?;
            }
            SETTINGS_SET_COMMAND
        }
        SettingsCommand::Unset { key } => {
            let key = SettingsKey::parse_app(&key)?;
            let value = key.unset_value(&settings)?;
            if key.signing_config_key().is_some() {
                key.store_signing_value(&value)?;
            } else {
                apply_key(&store, None, &mut settings, &key, &value)?;
            }
            SETTINGS_UNSET_COMMAND
        }
    };
    Output::new(
        command_name,
        &AppSettingsScope { app: settings.app },
        SETTINGS_APP_LABEL.to_owned(),
    )
}

macro_rules! settings_keys {
    ($settings:ident, $value:ident;
        fields { $($variant:ident => $name:literal, $($field:ident).+, $parsed:expr;)* }
        signing { $($signing:ident => $signing_name:literal, $($signing_field:ident).+;)* }
    ) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum SettingsKey {
            Repository(SettingId),
            $($variant,)*
            KeyboardBinding(String),
            KeyboardResetAll,
            $($signing,)*
        }

        const SETTINGS_KEYS: &[(&str, SettingsKey)] = &[
            $(($name, SettingsKey::$variant),)*
            ("keyboard.repo-fetch", SettingsKey::KeyboardBinding(String::new())),
            ("keyboard.resetAll", SettingsKey::KeyboardResetAll),
            $(($signing_name, SettingsKey::$signing),)*
        ];

        impl SettingsKey {
            fn value(&self, $settings: &SettingsScopes) -> Result<serde_json::Value, Error> {
                match self {
                    Self::Repository(_) => self.repository_value(&$settings.repository),
                    $(Self::$variant => setting_value(&$settings.$($field).+),)*
                    Self::KeyboardBinding(id) => match $settings.app.keyboard.bindings.get(id) {
                        Some(value) => setting_value(value),
                        None => Ok(serde_json::Value::Null),
                    },
                    Self::KeyboardResetAll => setting_value(&$settings.app.keyboard.bindings),
                    $(Self::$signing => setting_value(&$settings.$($signing_field).+),)*
                }
            }

            fn apply(&self, $settings: &mut SettingsScopes, $value: &str) -> Result<(), Error> {
                match self {
                    Self::Repository(key) => {
                        let operation = RepositorySettingsOperation::set(
                            *key, parse_setting($value)?,
                        )
                        .ok_or_else(|| Error::Validation {
                            reason: SETTINGS_UNKNOWN_KEY.to_owned(),
                        })?;
                        $settings.repository.apply(operation);
                    }
                    $(Self::$variant => $settings.$($field).+ = $parsed,)*
                    Self::KeyboardBinding(id) => {
                        if $value == SETTINGS_DEFAULT_VALUE {
                            $settings.app.keyboard.bindings.remove(id);
                        } else {
                            $settings.app.keyboard.bindings.insert(id.clone(), $value.to_owned());
                        }
                    }
                    Self::KeyboardResetAll => {
                        if $value != SETTINGS_RESET_ALL_VALUE {
                            return Err(invalid_setting());
                        }
                        $settings.app.keyboard.bindings.clear();
                    }
                    $(Self::$signing => {},)*
                }
                Ok(())
            }
        }
    };
}

settings_keys! {
    settings, value;
    fields {
        AutomaticFetchScope => "app.automaticFetch.scope",
            app.automatic_fetch.scope, string_setting(value)?;
        AutomaticFetchInterval => "app.automaticFetch.interval",
            app.automatic_fetch.interval, string_setting(value)?;
        AutomaticFetchPrune => "app.automaticFetch.prune",
            app.automatic_fetch.prune, parse_setting(value)?;
        RestoreSessionOnLaunch => "app.general.restoreSessionOnLaunch",
            app.general.restore_session_on_launch, parse_setting(value)?;
        AskBeforeMultilinePaste => "app.general.askBeforeMultilinePaste",
            app.general.ask_before_multiline_paste, parse_setting(value)?;
        AppearanceDensity => "app.appearance.density",
            app.appearance.density, string_setting(value)?;
        AppearanceTheme => "app.appearance.theme",
            app.appearance.theme, string_setting(value)?;
        AppearanceAccent => "app.appearance.accent",
            app.appearance.accent, string_setting(value)?;
        AppearanceSyntaxScheme => "app.appearance.syntaxScheme",
            app.appearance.syntax_scheme, string_setting(value)?;
        AppearanceSyntaxColors => "app.appearance.syntaxColors",
            app.appearance.syntax_colors, syntax_colors(value)?;
        AppearanceFontSizePx => "app.appearance.fontSizePx",
            app.appearance.font_size_px, parse_setting(value)?;
        AppearanceScalePercent => "app.appearance.scalePercent",
            app.appearance.scale_percent, default_number(value, DEFAULT_INTERFACE_SCALE_PERCENT)?;
        AppearanceGraphHoverLineage => "app.appearance.graphHoverLineage",
            app.appearance.graph_hover_lineage, string_setting(value)?;
        AppearanceMarkAgentCommits => "app.appearance.markAgentCommits",
            app.appearance.mark_agent_commits, parse_setting(value)?;
        VersionCheckAutomatic => "app.versionCheck.automatic",
            app.version_check.automatic, parse_setting(value)?;
        DiffLayout => "app.diffLayout",
            app.diff_layout, string_setting(value)?;
        DiffScope => "app.diffScope",
            app.diff_scope, string_setting(value)?;
        AfterReviewSubmit => "app.afterReviewSubmit",
            app.after_review_submit, string_setting(value)?;
        ReviewOrder => "app.reviewOrder",
            app.review_order, json_setting(value)?;
        DependencyNetworkMode => "app.dependencyInsights.networkMode",
            app.dependency_insights.network_mode, string_setting(value)?;
        DependencyEnabledEcosystems => "app.dependencyInsights.enabledEcosystems",
            app.dependency_insights.enabled_ecosystems, json_setting(value)?;
        DependencySyncCadenceHours => "app.dependencyInsights.syncCadenceHours",
            app.dependency_insights.sync_cadence_hours, parse_setting(value)?;
        DependencyCorpusBudgetBytes => "app.dependencyInsights.corpusBudgetBytes",
            app.dependency_insights.corpus_budget_bytes, parse_setting(value)?;
        BranchIntegrationDefaultOperation => "app.branchIntegration.defaultOperation",
            app.branch_integration.default_operation, string_setting(value)?;
        BranchIntegrationShowChoiceMenu => "app.branchIntegration.showChoiceMenu",
            app.branch_integration.show_choice_menu, parse_setting(value)?;
        PerformanceOfflineQuotaBytes => "app.performance.offlineQuotaBytes",
            app.performance.offline_quota_bytes,
            default_number(
                value,
                shared_types::PerformanceSettings::default().offline_quota_bytes,
            )?;
        PerformanceShowEngineMetrics => "app.performance.showEngineMetrics",
            app.performance.show_engine_metrics, parse_setting(value)?;
        AgentsReviewerCli => "app.agents.reviewerCli",
            app.agents.reviewer_cli, string_setting(value)?;
        AgentsFeatureCli => "app.agents.featureCli",
            app.agents.feature_cli, string_setting(value)?;
        AgentsConflictCli => "app.agents.conflictCli",
            app.agents.conflict_cli, string_setting(value)?;
        AgentsMaxConcurrentAgents => "app.agents.maxConcurrentAgents",
            app.agents.max_concurrent_agents, parse_setting(value)?;
        AgentsContinueWithOtherAccountAtLimit => "app.agents.continueWithOtherAccountAtLimit",
            app.agents.continue_with_other_account_at_limit, parse_setting(value)?;
        AgentsCodexModel => "app.agents.codexModel",
            app.agents.codex_model, default_model(value)?;
        AgentsClaudeCodeModel => "app.agents.claudeCodeModel",
            app.agents.claude_code_model, default_model(value)?;
        AgentsAntigravityModel => "app.agents.antigravityModel",
            app.agents.antigravity_model, default_model(value)?;
        SandboxingNetworkPolicy => "app.sandboxing.networkPolicy",
            app.sandboxing.network_policy, string_setting(value)?;
        SandboxingCpuCount => "app.sandboxing.cpuCount",
            app.sandboxing.cpu_count, parse_setting(value)?;
        SandboxingMemoryBytes => "app.sandboxing.memoryBytes",
            app.sandboxing.memory_bytes, parse_setting(value)?;
        SandboxingRuntimeSeconds => "app.sandboxing.runtimeSeconds",
            app.sandboxing.runtime_seconds, parse_setting(value)?;
        SandboxingOutputBytes => "app.sandboxing.outputBytes",
            app.sandboxing.output_bytes, parse_setting(value)?;
        SandboxingMicrovmScratchRoot => "app.sandboxing.microvmScratchRoot",
            app.sandboxing.microvm_scratch_root,
            (value != SETTINGS_DEFAULT_VALUE).then(|| value.to_owned());
        WorktreeDefaultParentTemplate => "app.worktrees.defaultParentTemplate",
            app.worktrees.default_parent_template, value.to_owned();
        WorktreeBranchPrefix => "app.worktrees.branchPrefix",
            app.worktrees.branch_prefix, value.to_owned();
        FeedbackLastEmail => "app.feedback.lastEmail",
            app.feedback.last_email, reporter_email(value)?;
        ShareWeeklyTotals => "app.presence.shareWeeklyTotals",
            app.presence.share_weekly_totals, parse_setting(value)?;
        ShowPointer => "app.presence.showPointer",
            app.presence.show_pointer, string_setting(value)?;
        TeamRelay => "app.presence.relay",
            app.presence.relay, string_setting(value)?;
        TeamRelayUrl => "app.presence.relayUrl",
            app.presence.relay_url,
            if value == SETTINGS_DEFAULT_VALUE {
                String::new()
            } else {
                shared_types::ascii_relay_url(value.to_owned())
            };
        NotifyChecks => "app.notifications.checks",
            app.notifications.checks, string_setting(value)?;
        NotifyAgentWaiting => "app.notifications.agentWaiting",
            app.notifications.agent_waiting, parse_setting(value)?;
        NotifyAgentFinished => "app.notifications.agentFinished",
            app.notifications.agent_finished, parse_setting(value)?;
        NotifyAgentFailed => "app.notifications.agentFailed",
            app.notifications.agent_failed, parse_setting(value)?;
        NotifyNightBuild => "app.notifications.nightBuild",
            app.notifications.night_build, parse_setting(value)?;
        NotifyReviewRequested => "app.notifications.reviewRequested",
            app.notifications.review_requested, parse_setting(value)?;
        NotifyReviewReceived => "app.notifications.reviewReceived",
            app.notifications.review_received, parse_setting(value)?;
        NotifyTitles => "app.notifications.titles",
            app.notifications.titles, parse_setting(value)?;
        NotifyQuietHours => "app.notifications.quietHours",
            app.notifications.quiet_hours, parse_setting(value)?;
        NotifyQuietFrom => "app.notifications.quietFrom",
            app.notifications.quiet_from, value.to_owned();
        NotifyQuietUntil => "app.notifications.quietUntil",
            app.notifications.quiet_until, value.to_owned();
        NotifyNightSummaryAt => "app.notifications.nightSummaryAt",
            app.notifications.night_summary_at, value.to_owned();
    }
    signing {
        SigningFormat => "signing.format", signing.global.format;
        SigningKey => "signing.key", signing.global.key;
        SigningCommits => "signing.commitSign", signing.global.commit_sign;
        SigningTags => "signing.tagSign", signing.global.tag_sign;
        SigningGpgProgram => "signing.gpgProgram", signing.global.gpg_program;
        SigningSshProgram => "signing.sshProgram", signing.global.ssh_program;
    }
}

fn repository_descriptors() -> impl Iterator<Item = &'static SettingDescriptor> {
    SETTING_DESCRIPTORS.iter().filter(|descriptor| descriptor.scope == SettingScope::Repository)
}

impl SettingsKey {
    fn is_repository(&self) -> bool {
        matches!(self, Self::Repository(_))
    }

    fn repository_value(&self, settings: &RepositorySettings) -> Result<serde_json::Value, Error> {
        match self {
            Self::Repository(key) => settings
                .toggle(*key)
                .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })
                .and_then(|value| setting_value(&value)),
            _ => Err(Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() }),
        }
    }

    fn repository_operation(&self, value: bool) -> Option<RepositorySettingsOperation> {
        match self {
            Self::Repository(key) => RepositorySettingsOperation::set(*key, value),
            _ => None,
        }
    }

    fn remote_refusal(&self) -> Option<Failure> {
        if self.is_repository() {
            None
        } else if self.signing_config_key().is_some() {
            Some(
                Error::Validation { reason: SETTINGS_SIGNING_REMOTE_UNSUPPORTED.to_owned() }.into(),
            )
        } else {
            Some(Error::Validation { reason: SETTINGS_APP_REMOTE_UNSUPPORTED.to_owned() }.into())
        }
    }

    fn parse(key: &str) -> Result<Self, Error> {
        if let Some(descriptor_key) = key.strip_prefix(SETTINGS_REPOSITORY_PREFIX) {
            return repository_descriptors()
                .find(|descriptor| descriptor.id.key() == descriptor_key)
                .map(|descriptor| Self::Repository(descriptor.id))
                .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() });
        }
        let canonical = if SETTINGS_APP_KEY_ALIASES.iter().any(|alias| key.starts_with(alias)) {
            format!("app.{key}")
        } else {
            key.to_owned()
        };
        let entry = SETTINGS_KEYS.iter().find(|(name, _)| *name == canonical);
        match entry {
            Some((_, Self::KeyboardBinding(_))) => {
                Ok(Self::KeyboardBinding(key[SETTINGS_KEYBOARD_PREFIX.len()..].to_owned()))
            }
            Some((_, variant)) => Ok(variant.clone()),
            None if key.starts_with(SETTINGS_KEYBOARD_PREFIX) => {
                Ok(Self::KeyboardBinding(key[SETTINGS_KEYBOARD_PREFIX.len()..].to_owned()))
            }
            None => Err(Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() }),
        }
    }

    fn parse_app(key: &str) -> Result<Self, Error> {
        match Self::parse(key)? {
            Self::Repository(_) => {
                Err(Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })
            }
            other => Ok(other),
        }
    }

    fn signing_config_key(&self) -> Option<&'static str> {
        match self {
            Self::SigningFormat => Some("gpg.format"),
            Self::SigningKey => Some("user.signingkey"),
            Self::SigningCommits => Some("commit.gpgsign"),
            Self::SigningTags => Some("tag.gpgsign"),
            Self::SigningGpgProgram => Some("gpg.program"),
            Self::SigningSshProgram => Some("gpg.ssh.program"),
            _ => None,
        }
    }

    fn store_signing_value(&self, value: &str) -> Result<(), Error> {
        let config_key = self
            .signing_config_key()
            .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })?;
        git_engine::set_global_signing_value(config_key, value)
    }

    fn unset_value(&self, settings: &SettingsScopes) -> Result<String, Error> {
        if self.signing_config_key().is_some() {
            return Ok(String::new());
        }
        let value = match self {
            Self::KeyboardResetAll => return Ok(SETTINGS_RESET_ALL_VALUE.to_owned()),
            Self::KeyboardBinding(_) => serde_json::Value::Null,
            Self::Repository(_) => self.repository_value(&RepositorySettings::default())?,
            _ => {
                let mut defaults = settings.clone();
                defaults.app = AppSettings::default();
                self.value(&defaults)?
            }
        };
        Ok(match value {
            serde_json::Value::Null => SETTINGS_DEFAULT_VALUE.to_owned(),
            serde_json::Value::String(value) => value,
            other => other.to_string(),
        })
    }

    fn checked_value<'a>(&self, value: &'a str) -> Result<&'a str, Error> {
        match self {
            Self::FeedbackLastEmail => Ok(value),
            _ => crate::parse_text(value).map(|_| value),
        }
    }
}

fn invalid_setting() -> Error {
    Error::Validation { reason: SETTINGS_BAD_VALUE.to_owned() }
}

fn parse_setting<T: std::str::FromStr>(value: &str) -> Result<T, Error> {
    value.parse().map_err(|_| invalid_setting())
}

fn json_setting<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, Error> {
    serde_json::from_str(value).map_err(|_| invalid_setting())
}

fn string_setting<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, Error> {
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
        .map_err(|_| invalid_setting())
}

fn default_number<T: std::str::FromStr>(value: &str, default: T) -> Result<T, Error> {
    if value == SETTINGS_DEFAULT_VALUE { Ok(default) } else { parse_setting(value) }
}

fn default_model(value: &str) -> Result<Option<ModelField>, Error> {
    if value == SETTINGS_DEFAULT_VALUE { Ok(None) } else { string_setting(value).map(Some) }
}

fn syntax_colors(value: &str) -> Result<std::collections::BTreeMap<String, String>, Error> {
    let colors = json_setting(value)?;
    shared_types::durable::check_syntax_colors(&colors).map_err(|_| invalid_setting())?;
    Ok(colors)
}

fn reporter_email(value: &str) -> Result<String, Error> {
    if !value.is_empty() && !providers::feedback::valid_reporter_email(value) {
        return Err(invalid_setting());
    }
    Ok(value.to_owned())
}

fn setting_value<T: Serialize>(value: &T) -> Result<serde_json::Value, Error> {
    serde_json::to_value(value)
        .map_err(|_| Error::Validation { reason: SETTINGS_VALUE_SERIALIZATION.to_owned() })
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
    identity_changed: bool,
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
            | RepoCommand::Recent { .. }
    )
}

async fn open_remote(path: PathBuf, global: &GlobalArgs) -> Result<Output, Failure> {
    let label = global
        .grant
        .clone()
        .ok_or_else(|| Error::Validation { reason: REMOTE_GRANT_REQUIRED.to_owned() })?;
    let repository_path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?
        .to_owned();
    let operation = LiveOperation::RegisterRepository {
        label: ProtocolText::try_from(label)?,
        label_policy: LabelPolicy::Exact,
        repository_path,
    };
    let (result, warning) = live_client::request(global, operation).await?;
    expect_variant!(result, LiveResult::RepositoryRegistered(registered), OPEN_COMMAND);
    let text = format!(
        "{}\n{}\n",
        views::sanitize(registered.label.as_str()),
        views::sanitize(&registered.repository_path)
    );
    Ok(Output::new(OPEN_COMMAND, &registered, text)?.with_warning(warning))
}

pub async fn run_global(command: RepoCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() {
        return match command {
            RepoCommand::Open { path } => open_remote(path, global).await,
            _ => Err(Error::Validation { reason: REMOTE_GLOBAL_UNSUPPORTED.to_owned() }.into()),
        };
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
        RepoCommand::Recent { command } => match command {
            RecentCommand::List { profile } => {
                let mut entries =
                    workspace_runtime::recent_repositories::list(&store, profile.into()).await?;
                let recorded = workspace_runtime::recent_repositories::recorded_identities(
                    &store,
                    store::DurableGrantee::Cli,
                )?;
                workspace_runtime::recent_repositories::classify(
                    &mut entries,
                    &recorded,
                    &RemoteSessions::process_without_sessions(),
                )?;
                let text = entries
                    .iter()
                    .map(|entry| {
                        format!(
                            "{}\n",
                            views::sanitize(&workspace_runtime::recent_repositories::describe(
                                entry
                            ))
                        )
                    })
                    .collect::<String>();
                Output::new(RECENT_LIST_COMMAND, &entries, text)
            }
            RecentCommand::Set { profile, entries } => {
                let entries: Vec<RecentRepositoryEntry> =
                    serde_json::from_str(&entries).map_err(|error| Error::Validation {
                        reason: format!("{RECENT_ENTRIES_INVALID}: {error}"),
                    })?;
                workspace_runtime::recent_repositories::replace(&store, profile.into(), entries)
                    .await?;
                Output::new(RECENT_SET_COMMAND, &(), "Recent repositories saved\n".to_owned())
            }
            RecentCommand::Remove { entry } => {
                let forgotten = ForgottenAnswers::Repository(entry.path.clone());
                let path = entry.path.clone();
                let removed =
                    store.remove_recent_repository(entry.profile.into(), entry.path).await?;
                let places = forget_preview_places(Arc::new(store), preview_values(), path).await;
                let kept = data_dir::app_data_dir()
                    .and_then(|directory| ExplainAnswers::File(directory).forget(&forgotten));
                let text = format!("{}\n", views::sanitize(&removed.path));
                Ok(Output::new(RECENT_REMOVE_COMMAND, &removed, text)?
                    .with_warning(kept.err().or(places.err()).map(|error| error.to_string())))
            }
            RecentCommand::Relocate { entry, to } => {
                let canonical = workspace_runtime::dashboard_session::relocate_recent(
                    &Arc::new(store),
                    &Arc::new(RepositoryScope::default()),
                    entry.profile.into(),
                    &entry.path,
                    to,
                )
                .await?;
                let text = format!("{}\n", views::sanitize(&canonical.to_string_lossy()));
                Output::new(RECENT_RELOCATE_COMMAND, &canonical, text)
            }
            RecentCommand::Pin { entry } => {
                set_pinned(&store, entry, true, RECENT_PIN_COMMAND).await
            }
            RecentCommand::Unpin { entry } => {
                set_pinned(&store, entry, false, RECENT_UNPIN_COMMAND).await
            }
        },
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
                GrantCommand::Regrant { path } => {
                    let canonical = operational_repository::open_repository(&store, &scope, &path)?;
                    let endpoint = RepositoryEndpoint::Local { path: canonical.clone() };
                    Output::new(
                        GRANT_REGRANT_COMMAND,
                        &endpoint,
                        format!("{}\n", canonical.display()),
                    )
                }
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
                                identity_changed: grant.identity_changed,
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
        _ => Err(result_mismatch("repo")),
    }
}

fn settings_text(settings: &SettingsScopes) -> String {
    let mut tools: String = settings
        .agents_tools
        .iter()
        .map(|(group, permission)| format!(", {AGENTS_TOOLS_PREFIX}{group} {permission}"))
        .collect();
    if !tools.is_empty() {
        tools.push_str(AGENTS_TOOLS_CONDITION);
    }
    format!(
        "{SETTINGS_APP_LABEL}: {SETTINGS_REVIEW_ORDER_LABEL} v{}, {SETTINGS_DEPENDENCY_SCAN_LABEL} {}, {SETTINGS_BRANCH_INTEGRATION_LABEL} {:?}, {SETTINGS_WORKTREES_LABEL} {:?}, {SETTINGS_SIGNING_LABEL} {:?}; {SETTINGS_REPOSITORY_LABEL}: {SETTINGS_STRUCTURAL_MERGE_LABEL} {}, {AGENTS_RUNS_LABEL} {}{tools}, {AGENTS_NOTES_KEY} {}, {AGENTS_WEB_KEY} {}\n",
        settings.app.review_order.version,
        if settings.app.dependency_insights.network_mode.is_online() {
            SETTINGS_ONLINE
        } else {
            SETTINGS_OFFLINE
        },
        settings.app.branch_integration.default_operation,
        settings.app.worktrees,
        settings.signing.global,
        if settings.repository.structural_merge() { SETTINGS_ENABLED } else { SETTINGS_DISABLED },
        settings.agents_runs,
        settings.agents_notes,
        settings.agents_web,
    )
}

fn repository_settings_text(settings: &RepositorySettings) -> String {
    format!(
        "{SETTINGS_REPOSITORY_LABEL}: {SETTINGS_STRUCTURAL_MERGE_LABEL} {}\n",
        if settings.structural_merge() { SETTINGS_ENABLED } else { SETTINGS_DISABLED },
    )
}

pub async fn run(command: RepoCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        RepoCommand::Settings { command } => {
            if target.remote_settings_target() {
                return run_remote_settings(command, target).await;
            }
            let Target::Local(local) = target else {
                return Err(result_mismatch(SETTINGS_SHOW_COMMAND));
            };
            let metadata =
                git_engine::repository_metadata(local.path().to_str().ok_or_else(|| {
                    Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() }
                })?)?;
            let directory = data_dir::app_data_dir()?;
            let store = store::open_peer_sql_store(&directory)?;
            let mut settings = SettingsScopes {
                app: operational_settings::app_settings(&store)?,
                signing: git_engine::get_signing_settings(
                    Some(local.path().to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?),
                    git_engine::GitEnvironmentPolicy::HonourCaller,
                )?,
                repository: workspace_runtime::repository_settings::read(
                    &store,
                    metadata.common(),
                )?,
                agents_runs: agents_runs_display(show_repository_choice(
                    &store,
                    metadata.common(),
                )?),
                agents_tools: agents_tools_display(
                    show_tool_permissions(&store, metadata.common()).await?,
                ),
                agents_notes: agents_notes_display(show_agent_notes_allowed(
                    &store,
                    metadata.common(),
                )?),
                agents_web: agents_notes_display(show_provider_web_allowed(
                    &store,
                    metadata.common(),
                )?),
            };
            let command_name = match command {
                SettingsCommand::Show => SETTINGS_SHOW_COMMAND,
                SettingsCommand::Path => {
                    let common = metadata.common().to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?;
                    return path_output(store::repository_settings_path(&store, common));
                }
                SettingsCommand::Get { key } if key == AGENTS_RUNS_KEY => {
                    return setting_value_output(serde_json::Value::String(
                        settings.agents_runs.clone(),
                    ));
                }
                SettingsCommand::Get { key } if key == AGENTS_NOTES_KEY => {
                    return setting_value_output(serde_json::Value::from(settings.agents_notes));
                }
                SettingsCommand::Get { key } if key == AGENTS_WEB_KEY => {
                    return setting_value_output(serde_json::Value::from(settings.agents_web));
                }
                SettingsCommand::Get { key } if key.starts_with(AGENTS_TOOLS_PREFIX) => {
                    let group = agents_tool_group(&key)?.key();
                    let permission = settings.agents_tools.get(group).ok_or_else(|| {
                        Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() }
                    })?;
                    return setting_value_output(serde_json::Value::from(*permission));
                }
                SettingsCommand::Get { key } => {
                    return setting_output(SettingsKey::parse(&key)?, &settings);
                }
                SettingsCommand::Set { key, value } if key == AGENTS_RUNS_KEY => {
                    let choice =
                        gitvane_core::agent_run_choice_copy::parse_agent_run_choice(&value)
                            .ok_or_else(|| Error::Validation {
                                reason: SETTINGS_BAD_VALUE.to_owned(),
                            })?;
                    set_repository_choice(&store, metadata.common(), choice)?;
                    settings.agents_runs =
                        gitvane_core::agent_run_choice_copy::agent_run_choice_key(choice)
                            .to_owned();
                    SETTINGS_SET_COMMAND
                }
                SettingsCommand::Set { key, value }
                    if key == AGENTS_NOTES_KEY || key == AGENTS_WEB_KEY =>
                {
                    let allowed = match value.as_str() {
                        AGENTS_NOTES_ON => true,
                        AGENTS_NOTES_OFF => false,
                        _ => {
                            return Err(Error::Validation {
                                reason: SETTINGS_BAD_VALUE.to_owned(),
                            }
                            .into());
                        }
                    };
                    super::history::require_terminal(AGENTS_TOOLS_NEED_TERMINAL)?;
                    if key == AGENTS_WEB_KEY {
                        set_provider_web_allowed(&store, metadata.common(), allowed)?;
                        settings.agents_web = agents_notes_display(allowed);
                    } else {
                        set_agent_notes_allowed(&store, metadata.common(), allowed)?;
                        settings.agents_notes = agents_notes_display(allowed);
                    }
                    SETTINGS_SET_COMMAND
                }
                SettingsCommand::Set { key, value } if key.starts_with(AGENTS_TOOLS_PREFIX) => {
                    let group = agents_tool_group(&key)?;
                    let permission = ToolPermission::parse(&value).ok_or_else(|| {
                        Error::Validation { reason: SETTINGS_BAD_VALUE.to_owned() }
                    })?;
                    super::history::require_terminal(AGENTS_TOOLS_NEED_TERMINAL)?;
                    set_tool_permission(&store, metadata.common(), group, permission)?;
                    settings.agents_tools.insert(group.key(), permission.key());
                    SETTINGS_SET_COMMAND
                }
                SettingsCommand::Set { key, value } => {
                    let key = SettingsKey::parse(&key)?;
                    let value = key.checked_value(&value)?;
                    match key {
                        repository if repository.is_repository() => {
                            apply_key(
                                &store,
                                Some(metadata.common()),
                                &mut settings,
                                &repository,
                                value,
                            )?;
                        }
                        signing if signing.signing_config_key().is_some() => {
                            signing.store_signing_value(value)?;
                            settings.signing = git_engine::get_signing_settings(
                                Some(local.path().to_str().ok_or_else(|| Error::Validation {
                                    reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                                })?),
                                git_engine::GitEnvironmentPolicy::HonourCaller,
                            )?;
                        }
                        app => {
                            apply_key(&store, Some(metadata.common()), &mut settings, &app, value)?
                        }
                    }
                    SETTINGS_SET_COMMAND
                }
                SettingsCommand::Unset { key } if is_agents_key(&key) => {
                    return Err(
                        Error::Validation { reason: SETTINGS_NOT_UNSETTABLE.to_owned() }.into()
                    );
                }
                SettingsCommand::Unset { key } => {
                    let key = SettingsKey::parse(&key)?;
                    let value = key.unset_value(&settings)?;
                    if key.signing_config_key().is_some() {
                        key.store_signing_value(&value)?;
                        settings.signing = git_engine::get_signing_settings(
                            Some(local.path().to_str().ok_or_else(|| Error::Validation {
                                reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                            })?),
                            git_engine::GitEnvironmentPolicy::HonourCaller,
                        )?;
                    } else {
                        apply_key(&store, Some(metadata.common()), &mut settings, &key, &value)?;
                    }
                    SETTINGS_UNSET_COMMAND
                }
            };
            Output::new(command_name, &settings, settings_text(&settings))
        }
        RepoCommand::ConfirmFork { commit } => {
            let Target::Local(local) = target else {
                return Err(confirm_fork_remote_refusal());
            };
            let metadata =
                git_engine::repository_metadata(local.path().to_str().ok_or_else(|| {
                    Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() }
                })?)?;
            let directory = data_dir::app_data_dir()?;
            let store = store::open_peer_sql_store(&directory)?;
            confirm_fork_commit(&store, metadata.common(), &commit)?;
            let text = format!(
                "{}\n",
                gitvane_core::agent_run_choice_copy::agent_run_fork_confirmed_text(
                    &crate::views::short_sha(&commit)
                )
            );
            Output::new(CONFIRM_FORK_COMMAND, &commit, text)
        }
        RepoCommand::Rules { command } => rules::run_rules(command, target),
        RepoCommand::Skills { command } => rules::run_skills(command, target),
        RepoCommand::Servers { command } => rules::run_servers(command, target),
        RepoCommand::Identity => {
            let (repository, repository_path) = match target {
                Target::Local(local) => (
                    Some(repository_identity_from_directory(local.path())?.as_str().to_owned()),
                    None,
                ),
                Target::Remote(_) => (None, Some(target.repository_path()?.to_owned())),
            };
            let result = target.read(ReadOperation::CommitIdentity {}).await?;
            expect_read!(result, CommitIdentity(commit), IDENTITY_COMMAND);
            let result = target.read(ReadOperation::ChangeToken {}).await?;
            expect_read!(result, ChangeToken(change_token), IDENTITY_COMMAND);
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
                expect_read!(result, WorktreeState(state), STATE_COMMAND);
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
            expect_read!(result, WorktreeStates(states), STATE_COMMAND);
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

async fn run_remote_settings(command: SettingsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        SettingsCommand::Path => {
            Err(Error::Validation { reason: SETTINGS_APP_REMOTE_UNSUPPORTED.to_owned() }.into())
        }
        SettingsCommand::Show => {
            let repository = target.repository_settings(RepositorySettingsOperation::Show).await?;
            let text = repository_settings_text(&repository);
            Output::new(SETTINGS_SHOW_COMMAND, &RepositorySettingsScope { repository }, text)
        }
        SettingsCommand::Get { key }
        | SettingsCommand::Set { key, .. }
        | SettingsCommand::Unset { key }
            if is_agents_key(&key) =>
        {
            Err(agents_runs_remote_refusal())
        }
        SettingsCommand::Get { key } => {
            let key = SettingsKey::parse(&key)?;
            let repository = target.repository_settings(RepositorySettingsOperation::Show).await?;
            setting_value_output(key.repository_value(&repository)?)
        }
        SettingsCommand::Set { key, value } => {
            let key = SettingsKey::parse(&key)?;
            set_remote_setting(target, SETTINGS_SET_COMMAND, key, &value).await
        }
        SettingsCommand::Unset { key } => {
            let key = SettingsKey::parse(&key)?;
            let value = key.repository_value(&RepositorySettings::default())?.to_string();
            set_remote_setting(target, SETTINGS_UNSET_COMMAND, key, &value).await
        }
    }
}

async fn set_remote_setting(
    target: &Target,
    command: &'static str,
    key: SettingsKey,
    value: &str,
) -> Result<Output, Failure> {
    let enabled =
        value.parse().map_err(|_| Error::Validation { reason: SETTINGS_BAD_VALUE.to_owned() })?;
    let operation = key
        .repository_operation(enabled)
        .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })?;
    let repository = target.repository_settings(operation).await?;
    let text = repository_settings_text(&repository);
    Output::new(command, &RepositorySettingsScope { repository }, text)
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
        expect_read!(result, ChangeToken(token), WATCH_COMMAND);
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
