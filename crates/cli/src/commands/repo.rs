use crate::GlobalArgs;
use crate::data_dir;
use crate::live_client;
use crate::reply::{Failure, Output, expect_read, expect_variant, result_mismatch};
use crate::target::{REPOSITORY_PATH_NOT_UTF8, Target};
use crate::views;
use clap::{Args, Subcommand};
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
    AppSettings, CommitIdentity, RepositoryEndpoint, RepositorySettings,
    RepositoryUnavailableReason,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::live_control::{LiveOperation, LiveResult};
use workspace_runtime::operational_repository;
use workspace_runtime::operational_settings;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::recent_repositories::RemoteSessions;
use workspace_runtime::repository_registry::LabelPolicy;
use workspace_runtime::repository_scope::{RepositoryScope, repository_identity_from_directory};
use workspace_runtime::repository_watch::{
    RepositoryWatchEvent, RepositoryWatchService, RepositoryWatchSubscription,
};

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
const SETTINGS_GET_ABOUT: &str = "Get one application setting";
const SETTINGS_KEY_HELP: &str = "Typed setting key with app. or repository. scope";
const SETTINGS_VALUE_HELP: &str = "Value for the selected key";
const SETTINGS_APP_LABEL: &str = "application";
const SETTINGS_REPOSITORY_LABEL: &str = "repository";
const SETTINGS_REVIEW_ORDER_LABEL: &str = "review order";
const SETTINGS_DEPENDENCY_SCAN_LABEL: &str = "dependency scan";
const SETTINGS_BRANCH_INTEGRATION_LABEL: &str = "branch integration";
const SETTINGS_WORKTREES_LABEL: &str = "worktrees";
const SETTINGS_SIGNING_LABEL: &str = "signing";
const SETTINGS_STRUCTURAL_MERGE_LABEL: &str = "structural merge";
const SETTINGS_OS_SANDBOX_AGENTS_LABEL: &str = "OS sandbox agents (weaker isolation)";
const SETTINGS_ONLINE: &str = "online";
const SETTINGS_OFFLINE: &str = "offline";
const SETTINGS_ENABLED: &str = "enabled";
const SETTINGS_DISABLED: &str = "disabled";
const SETTINGS_APP_KEY_ALIASES: &[&str] = &[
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
const PATH_CANONICALIZE_COMMAND: &str = "repo.path.canonicalize";
const PATH_PROBE_COMMAND: &str = "repo.path.probe";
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

pub fn validate_settings_target(
    command: &super::Command,
    global: &GlobalArgs,
) -> Result<(), Failure> {
    if global.remote.is_none() && global.daemon.is_none() {
        return Ok(());
    }
    match command {
        super::Command::Settings { .. } => Err(remote_settings_refusal()),
        super::Command::Repo {
            command:
                RepoCommand::Settings {
                    command: SettingsCommand::Get { key } | SettingsCommand::Set { key, .. },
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
}

#[derive(Debug, Clone, Copy, clap::ValueEnum, PartialEq, Eq)]
pub enum RecentProfileArg {
    Release,
    Development,
    E2e,
}

impl From<RecentProfileArg> for RecentRepositoryProfile {
    fn from(profile: RecentProfileArg) -> Self {
        match profile {
            RecentProfileArg::Release => Self::Release,
            RecentProfileArg::Development => Self::Development,
            RecentProfileArg::E2e => Self::E2e,
        }
    }
}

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
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsScope {
    app: AppSettings,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsScopes {
    app: AppSettings,
    signing: shared_types::SigningSettings,
    #[serde(serialize_with = "serialize_resolved_repository")]
    repository: RepositorySettings,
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
        let (Self::Get { key } | Self::Set { key, .. }) = self else {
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
    };
    Output::new(
        command_name,
        &AppSettingsScope { app: settings.app },
        SETTINGS_APP_LABEL.to_owned(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SettingsKey {
    Repository(SettingId),
    RestoreSessionOnLaunch,
    AppearanceDensity,
    AppearanceTheme,
    AppearanceAccent,
    AppearanceSyntaxScheme,
    AppearanceSyntaxColors,
    AppearanceFontSizePx,
    AppearanceScalePercent,
    AppearanceContentWidth,
    AppearanceGraphHoverLineage,
    DiffLayout,
    DiffScope,
    AfterReviewSubmit,
    ReviewOrder,
    DependencyNetworkMode,
    DependencyEnabledEcosystems,
    DependencySyncCadenceHours,
    DependencyCorpusBudgetBytes,
    BranchIntegrationDefaultOperation,
    BranchIntegrationShowChoiceMenu,
    PerformanceGraphPageSize,
    PerformanceGraphNodeLimit,
    PerformanceRefreshIntervalMs,
    PerformanceReconciliationIntervalMs,
    PerformanceOfflineQuotaBytes,
    PerformanceShowEngineMetrics,
    KeyboardBinding(String),
    KeyboardResetAll,
    AgentsReviewerCli,
    AgentsFeatureCli,
    AgentsConflictCli,
    AgentsMaxConcurrentAgents,
    AgentsCodexModel,
    AgentsClaudeCodeModel,
    AgentsAntigravityModel,
    SandboxingIsolationBackend,
    SandboxingNetworkPolicy,
    SandboxingCpuCount,
    SandboxingMemoryBytes,
    SandboxingRuntimeSeconds,
    SandboxingOutputBytes,
    SandboxingMicrovmScratchRoot,
    WorktreeDefaultParentTemplate,
    WorktreeBranchPrefix,
    WorktreePruneStaleOnOpen,
    FeedbackLastEmail,
    ShowPointer,
    ShareWeeklyTotals,
    TeamRelay,
    TeamRelayUrl,
    SigningFormat,
    SigningKey,
    SigningCommits,
    SigningTags,
    SigningGpgProgram,
    SigningSshProgram,
}

const SETTINGS_KEYS: &[(&str, SettingsKey)] = &[
    ("app.general.restoreSessionOnLaunch", SettingsKey::RestoreSessionOnLaunch),
    ("app.appearance.density", SettingsKey::AppearanceDensity),
    ("app.appearance.theme", SettingsKey::AppearanceTheme),
    ("app.appearance.accent", SettingsKey::AppearanceAccent),
    ("app.appearance.syntaxScheme", SettingsKey::AppearanceSyntaxScheme),
    ("app.appearance.syntaxColors", SettingsKey::AppearanceSyntaxColors),
    ("app.appearance.fontSizePx", SettingsKey::AppearanceFontSizePx),
    ("app.appearance.scalePercent", SettingsKey::AppearanceScalePercent),
    ("app.appearance.contentWidth", SettingsKey::AppearanceContentWidth),
    ("app.appearance.graphHoverLineage", SettingsKey::AppearanceGraphHoverLineage),
    ("app.diffLayout", SettingsKey::DiffLayout),
    ("app.diffScope", SettingsKey::DiffScope),
    ("app.afterReviewSubmit", SettingsKey::AfterReviewSubmit),
    ("app.reviewOrder", SettingsKey::ReviewOrder),
    ("app.dependencyInsights.networkMode", SettingsKey::DependencyNetworkMode),
    ("app.dependencyInsights.enabledEcosystems", SettingsKey::DependencyEnabledEcosystems),
    ("app.dependencyInsights.syncCadenceHours", SettingsKey::DependencySyncCadenceHours),
    ("app.dependencyInsights.corpusBudgetBytes", SettingsKey::DependencyCorpusBudgetBytes),
    ("app.branchIntegration.defaultOperation", SettingsKey::BranchIntegrationDefaultOperation),
    ("app.branchIntegration.showChoiceMenu", SettingsKey::BranchIntegrationShowChoiceMenu),
    ("app.performance.graphPageSize", SettingsKey::PerformanceGraphPageSize),
    ("app.performance.graphNodeLimit", SettingsKey::PerformanceGraphNodeLimit),
    ("app.performance.refreshIntervalMs", SettingsKey::PerformanceRefreshIntervalMs),
    ("app.performance.reconciliationIntervalMs", SettingsKey::PerformanceReconciliationIntervalMs),
    ("app.performance.offlineQuotaBytes", SettingsKey::PerformanceOfflineQuotaBytes),
    ("app.performance.showEngineMetrics", SettingsKey::PerformanceShowEngineMetrics),
    ("keyboard.repo-fetch", SettingsKey::KeyboardBinding(String::new())),
    ("keyboard.resetAll", SettingsKey::KeyboardResetAll),
    ("app.agents.reviewerCli", SettingsKey::AgentsReviewerCli),
    ("app.agents.featureCli", SettingsKey::AgentsFeatureCli),
    ("app.agents.conflictCli", SettingsKey::AgentsConflictCli),
    ("app.agents.maxConcurrentAgents", SettingsKey::AgentsMaxConcurrentAgents),
    ("app.agents.codexModel", SettingsKey::AgentsCodexModel),
    ("app.agents.claudeCodeModel", SettingsKey::AgentsClaudeCodeModel),
    ("app.agents.antigravityModel", SettingsKey::AgentsAntigravityModel),
    ("app.sandboxing.isolationBackend", SettingsKey::SandboxingIsolationBackend),
    ("app.sandboxing.networkPolicy", SettingsKey::SandboxingNetworkPolicy),
    ("app.sandboxing.cpuCount", SettingsKey::SandboxingCpuCount),
    ("app.sandboxing.memoryBytes", SettingsKey::SandboxingMemoryBytes),
    ("app.sandboxing.runtimeSeconds", SettingsKey::SandboxingRuntimeSeconds),
    ("app.sandboxing.outputBytes", SettingsKey::SandboxingOutputBytes),
    ("app.sandboxing.microvmScratchRoot", SettingsKey::SandboxingMicrovmScratchRoot),
    ("app.worktrees.defaultParentTemplate", SettingsKey::WorktreeDefaultParentTemplate),
    ("app.worktrees.branchPrefix", SettingsKey::WorktreeBranchPrefix),
    ("app.worktrees.pruneStaleOnOpen", SettingsKey::WorktreePruneStaleOnOpen),
    ("app.feedback.lastEmail", SettingsKey::FeedbackLastEmail),
    ("app.presence.showPointer", SettingsKey::ShowPointer),
    ("app.presence.shareWeeklyTotals", SettingsKey::ShareWeeklyTotals),
    ("app.presence.relay", SettingsKey::TeamRelay),
    ("app.presence.relayUrl", SettingsKey::TeamRelayUrl),
    ("signing.format", SettingsKey::SigningFormat),
    ("signing.key", SettingsKey::SigningKey),
    ("signing.commitSign", SettingsKey::SigningCommits),
    ("signing.tagSign", SettingsKey::SigningTags),
    ("signing.gpgProgram", SettingsKey::SigningGpgProgram),
    ("signing.sshProgram", SettingsKey::SigningSshProgram),
];

fn repository_descriptors() -> impl Iterator<Item = &'static SettingDescriptor> {
    SETTING_DESCRIPTORS.iter().filter(|descriptor| descriptor.scope == SettingScope::Repository)
}

pub fn settings_key_names() -> impl Iterator<Item = String> {
    repository_descriptors()
        .map(|descriptor| format!("{SETTINGS_REPOSITORY_PREFIX}{}", descriptor.id.key()))
        .chain(SETTINGS_KEYS.iter().map(|(name, _)| (*name).to_owned()))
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

    fn value(&self, settings: &SettingsScopes) -> Result<serde_json::Value, Error> {
        match self {
            Self::Repository(_) => self.repository_value(&settings.repository),
            Self::RestoreSessionOnLaunch => {
                setting_value(&settings.app.general.restore_session_on_launch)
            }
            Self::AppearanceDensity => setting_value(&settings.app.appearance.density),
            Self::AppearanceTheme => setting_value(&settings.app.appearance.theme),
            Self::AppearanceAccent => setting_value(&settings.app.appearance.accent),
            Self::AppearanceSyntaxScheme => setting_value(&settings.app.appearance.syntax_scheme),
            Self::AppearanceSyntaxColors => setting_value(&settings.app.appearance.syntax_colors),
            Self::AppearanceFontSizePx => setting_value(&settings.app.appearance.font_size_px),
            Self::AppearanceScalePercent => setting_value(&settings.app.appearance.scale_percent),
            Self::AppearanceContentWidth => setting_value(&settings.app.appearance.content_width),
            Self::AppearanceGraphHoverLineage => {
                setting_value(&settings.app.appearance.graph_hover_lineage)
            }
            Self::DiffLayout => setting_value(&settings.app.diff_layout),
            Self::DiffScope => setting_value(&settings.app.diff_scope),
            Self::AfterReviewSubmit => setting_value(&settings.app.after_review_submit),
            Self::ReviewOrder => setting_value(&settings.app.review_order),
            Self::DependencyNetworkMode => {
                setting_value(&settings.app.dependency_insights.network_mode)
            }
            Self::DependencyEnabledEcosystems => {
                setting_value(&settings.app.dependency_insights.enabled_ecosystems)
            }
            Self::DependencySyncCadenceHours => {
                setting_value(&settings.app.dependency_insights.sync_cadence_hours)
            }
            Self::DependencyCorpusBudgetBytes => {
                setting_value(&settings.app.dependency_insights.corpus_budget_bytes)
            }
            Self::BranchIntegrationDefaultOperation => {
                setting_value(&settings.app.branch_integration.default_operation)
            }
            Self::BranchIntegrationShowChoiceMenu => {
                setting_value(&settings.app.branch_integration.show_choice_menu)
            }
            Self::PerformanceGraphPageSize => {
                setting_value(&settings.app.performance.graph_page_size)
            }
            Self::PerformanceGraphNodeLimit => {
                setting_value(&settings.app.performance.graph_node_limit)
            }
            Self::PerformanceRefreshIntervalMs => {
                setting_value(&settings.app.performance.refresh_interval_ms)
            }
            Self::PerformanceReconciliationIntervalMs => {
                setting_value(&settings.app.performance.reconciliation_interval_ms)
            }
            Self::PerformanceOfflineQuotaBytes => {
                setting_value(&settings.app.performance.offline_quota_bytes)
            }
            Self::PerformanceShowEngineMetrics => {
                setting_value(&settings.app.performance.show_engine_metrics)
            }
            Self::KeyboardBinding(id) => match settings.app.keyboard.bindings.get(id) {
                Some(value) => setting_value(value),
                None => Ok(serde_json::Value::Null),
            },
            Self::KeyboardResetAll => setting_value(&settings.app.keyboard.bindings),
            Self::AgentsReviewerCli => setting_value(&settings.app.agents.reviewer_cli),
            Self::AgentsFeatureCli => setting_value(&settings.app.agents.feature_cli),
            Self::AgentsConflictCli => setting_value(&settings.app.agents.conflict_cli),
            Self::AgentsMaxConcurrentAgents => {
                setting_value(&settings.app.agents.max_concurrent_agents)
            }
            Self::AgentsCodexModel => setting_value(&settings.app.agents.codex_model),
            Self::AgentsClaudeCodeModel => setting_value(&settings.app.agents.claude_code_model),
            Self::AgentsAntigravityModel => setting_value(&settings.app.agents.antigravity_model),
            Self::SandboxingIsolationBackend => {
                setting_value(&settings.app.sandboxing.isolation_backend)
            }
            Self::SandboxingNetworkPolicy => setting_value(&settings.app.sandboxing.network_policy),
            Self::SandboxingCpuCount => setting_value(&settings.app.sandboxing.cpu_count),
            Self::SandboxingMemoryBytes => setting_value(&settings.app.sandboxing.memory_bytes),
            Self::SandboxingRuntimeSeconds => {
                setting_value(&settings.app.sandboxing.runtime_seconds)
            }
            Self::SandboxingOutputBytes => setting_value(&settings.app.sandboxing.output_bytes),
            Self::SandboxingMicrovmScratchRoot => {
                setting_value(&settings.app.sandboxing.microvm_scratch_root)
            }
            Self::WorktreeDefaultParentTemplate => {
                setting_value(&settings.app.worktrees.default_parent_template)
            }
            Self::WorktreeBranchPrefix => setting_value(&settings.app.worktrees.branch_prefix),
            Self::WorktreePruneStaleOnOpen => {
                setting_value(&settings.app.worktrees.prune_stale_on_open)
            }
            Self::FeedbackLastEmail => setting_value(&settings.app.feedback.last_email),
            Self::ShowPointer => setting_value(&settings.app.presence.show_pointer),
            Self::ShareWeeklyTotals => setting_value(&settings.app.presence.share_weekly_totals),
            Self::TeamRelay => setting_value(&settings.app.presence.relay),
            Self::TeamRelayUrl => setting_value(&settings.app.presence.relay_url),
            Self::SigningFormat => setting_value(&settings.signing.global.format),
            Self::SigningKey => setting_value(&settings.signing.global.key),
            Self::SigningCommits => setting_value(&settings.signing.global.commit_sign),
            Self::SigningTags => setting_value(&settings.signing.global.tag_sign),
            Self::SigningGpgProgram => setting_value(&settings.signing.global.gpg_program),
            Self::SigningSshProgram => setting_value(&settings.signing.global.ssh_program),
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
            None if key.starts_with(SETTINGS_KEYBOARD_PREFIX) => SETTINGS_KEYS
                .iter()
                .find_map(|(_, variant)| match variant {
                    Self::KeyboardBinding(_) => Some(Self::KeyboardBinding(
                        key[SETTINGS_KEYBOARD_PREFIX.len()..].to_owned(),
                    )),
                    _ => None,
                })
                .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() }),
            None => Err(Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() }),
        }
    }

    fn parse_app(key: &str) -> Result<Self, Error> {
        let parsed = Self::parse(key)?;
        match parsed {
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

    fn checked_value<'a>(&self, value: &'a str) -> Result<&'a str, Error> {
        match self {
            Self::FeedbackLastEmail => Ok(value),
            _ => crate::parse_text(value).map(|_| value),
        }
    }

    fn apply(&self, settings: &mut SettingsScopes, value: &str) -> Result<(), Error> {
        let invalid = || Error::Validation { reason: SETTINGS_BAD_VALUE.to_owned() };
        let string = || serde_json::Value::String(value.to_owned());
        let model = || -> Result<Option<ModelField>, Error> {
            if value == SETTINGS_DEFAULT_VALUE {
                Ok(None)
            } else {
                serde_json::from_value(string()).map(Some).map_err(|_| invalid())
            }
        };
        let number = |default: u32| -> Result<u32, Error> {
            if value == SETTINGS_DEFAULT_VALUE {
                Ok(default)
            } else {
                value.parse().map_err(|_| invalid())
            }
        };
        let bytes = |default: u64| -> Result<u64, Error> {
            if value == SETTINGS_DEFAULT_VALUE {
                Ok(default)
            } else {
                value.parse().map_err(|_| invalid())
            }
        };
        match self {
            Self::Repository(key) => {
                let operation = RepositorySettingsOperation::set(
                    *key,
                    value.parse().map_err(|_| invalid())?,
                )
                .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })?;
                settings.repository.apply(operation);
            }
            Self::RestoreSessionOnLaunch => {
                settings.app.general.restore_session_on_launch =
                    value.parse().map_err(|_| invalid())?
            }
            Self::AppearanceDensity => {
                settings.app.appearance.density =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AppearanceTheme => {
                settings.app.appearance.theme =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AppearanceAccent => {
                settings.app.appearance.accent =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AppearanceSyntaxScheme => {
                settings.app.appearance.syntax_scheme =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AppearanceSyntaxColors => {
                let colors = serde_json::from_str(value).map_err(|_| invalid())?;
                shared_types::durable::check_syntax_colors(&colors).map_err(|_| invalid())?;
                settings.app.appearance.syntax_colors = colors
            }
            Self::AppearanceFontSizePx => {
                settings.app.appearance.font_size_px = value.parse().map_err(|_| invalid())?
            }
            Self::AppearanceScalePercent => {
                settings.app.appearance.scale_percent = if value == SETTINGS_DEFAULT_VALUE {
                    DEFAULT_INTERFACE_SCALE_PERCENT
                } else {
                    value.parse().map_err(|_| invalid())?
                }
            }
            Self::AppearanceContentWidth => {
                settings.app.appearance.content_width =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AppearanceGraphHoverLineage => {
                settings.app.appearance.graph_hover_lineage =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::DiffLayout => {
                settings.app.diff_layout =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::DiffScope => {
                settings.app.diff_scope = serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AfterReviewSubmit => {
                settings.app.after_review_submit =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::ReviewOrder => {
                settings.app.review_order = serde_json::from_str(value).map_err(|_| invalid())?
            }
            Self::DependencyNetworkMode => {
                settings.app.dependency_insights.network_mode =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::DependencyEnabledEcosystems => {
                settings.app.dependency_insights.enabled_ecosystems =
                    serde_json::from_str(value).map_err(|_| invalid())?
            }
            Self::DependencySyncCadenceHours => {
                settings.app.dependency_insights.sync_cadence_hours =
                    value.parse().map_err(|_| invalid())?
            }
            Self::DependencyCorpusBudgetBytes => {
                settings.app.dependency_insights.corpus_budget_bytes =
                    value.parse().map_err(|_| invalid())?
            }
            Self::BranchIntegrationDefaultOperation => {
                settings.app.branch_integration.default_operation =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::BranchIntegrationShowChoiceMenu => {
                settings.app.branch_integration.show_choice_menu =
                    value.parse().map_err(|_| invalid())?
            }
            Self::PerformanceGraphPageSize => {
                settings.app.performance.graph_page_size =
                    number(shared_types::PerformanceSettings::default().graph_page_size)?
            }
            Self::PerformanceGraphNodeLimit => {
                settings.app.performance.graph_node_limit =
                    number(shared_types::PerformanceSettings::default().graph_node_limit)?
            }
            Self::PerformanceRefreshIntervalMs => {
                settings.app.performance.refresh_interval_ms =
                    number(shared_types::PerformanceSettings::default().refresh_interval_ms)?
            }
            Self::PerformanceReconciliationIntervalMs => {
                settings.app.performance.reconciliation_interval_ms =
                    number(shared_types::PerformanceSettings::default().reconciliation_interval_ms)?
            }
            Self::PerformanceOfflineQuotaBytes => {
                settings.app.performance.offline_quota_bytes =
                    bytes(shared_types::PerformanceSettings::default().offline_quota_bytes)?
            }
            Self::PerformanceShowEngineMetrics => {
                settings.app.performance.show_engine_metrics =
                    value.parse().map_err(|_| invalid())?
            }
            Self::KeyboardBinding(id) => {
                if value == SETTINGS_DEFAULT_VALUE {
                    settings.app.keyboard.bindings.remove(id);
                } else {
                    settings.app.keyboard.bindings.insert(id.clone(), value.to_owned());
                }
            }
            Self::KeyboardResetAll => {
                if value != SETTINGS_RESET_ALL_VALUE {
                    return Err(invalid());
                }
                settings.app.keyboard.bindings.clear();
            }
            Self::AgentsReviewerCli => {
                settings.app.agents.reviewer_cli =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AgentsFeatureCli => {
                settings.app.agents.feature_cli =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AgentsConflictCli => {
                settings.app.agents.conflict_cli =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::AgentsMaxConcurrentAgents => {
                settings.app.agents.max_concurrent_agents = value.parse().map_err(|_| invalid())?
            }
            Self::AgentsCodexModel => settings.app.agents.codex_model = model()?,
            Self::AgentsClaudeCodeModel => settings.app.agents.claude_code_model = model()?,
            Self::AgentsAntigravityModel => settings.app.agents.antigravity_model = model()?,
            Self::SandboxingIsolationBackend => {
                settings.app.sandboxing.isolation_backend =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::SandboxingNetworkPolicy => {
                settings.app.sandboxing.network_policy =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::SandboxingCpuCount => {
                settings.app.sandboxing.cpu_count = value.parse().map_err(|_| invalid())?
            }
            Self::SandboxingMemoryBytes => {
                settings.app.sandboxing.memory_bytes = value.parse().map_err(|_| invalid())?
            }
            Self::SandboxingRuntimeSeconds => {
                settings.app.sandboxing.runtime_seconds = value.parse().map_err(|_| invalid())?
            }
            Self::SandboxingOutputBytes => {
                settings.app.sandboxing.output_bytes = value.parse().map_err(|_| invalid())?
            }
            Self::SandboxingMicrovmScratchRoot => {
                settings.app.sandboxing.microvm_scratch_root =
                    (value != SETTINGS_DEFAULT_VALUE).then(|| value.to_owned())
            }
            Self::WorktreeDefaultParentTemplate => {
                settings.app.worktrees.default_parent_template = value.to_owned()
            }
            Self::WorktreeBranchPrefix => settings.app.worktrees.branch_prefix = value.to_owned(),
            Self::WorktreePruneStaleOnOpen => {
                settings.app.worktrees.prune_stale_on_open = value.parse().map_err(|_| invalid())?
            }
            Self::FeedbackLastEmail => {
                if !value.is_empty() && !providers::feedback::valid_reporter_email(value) {
                    return Err(invalid());
                }
                settings.app.feedback.last_email = value.to_owned()
            }
            Self::ShareWeeklyTotals => {
                settings.app.presence.share_weekly_totals = value.parse().map_err(|_| invalid())?
            }
            Self::ShowPointer => {
                settings.app.presence.show_pointer =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::TeamRelay => {
                settings.app.presence.relay =
                    serde_json::from_value(string()).map_err(|_| invalid())?
            }
            Self::TeamRelayUrl => {
                settings.app.presence.relay_url = if value == SETTINGS_DEFAULT_VALUE {
                    String::new()
                } else {
                    shared_types::ascii_relay_url(value.to_owned())
                }
            }
            Self::SigningFormat
            | Self::SigningKey
            | Self::SigningCommits
            | Self::SigningTags
            | Self::SigningGpgProgram
            | Self::SigningSshProgram => {}
        }
        Ok(())
    }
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
                let removed =
                    store.remove_recent_repository(entry.profile.into(), entry.path).await?;
                let text = format!("{}\n", views::sanitize(&removed.path));
                Output::new(RECENT_REMOVE_COMMAND, &removed, text)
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
    format!(
        "{SETTINGS_APP_LABEL}: {SETTINGS_REVIEW_ORDER_LABEL} v{}, {SETTINGS_DEPENDENCY_SCAN_LABEL} {}, {SETTINGS_BRANCH_INTEGRATION_LABEL} {:?}, {SETTINGS_WORKTREES_LABEL} {:?}, {SETTINGS_SIGNING_LABEL} {:?}; {SETTINGS_REPOSITORY_LABEL}: {SETTINGS_STRUCTURAL_MERGE_LABEL} {}, {SETTINGS_OS_SANDBOX_AGENTS_LABEL} {}\n",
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
        if settings.repository.os_sandbox_agents() { SETTINGS_ENABLED } else { SETTINGS_DISABLED },
    )
}

fn repository_settings_text(settings: &RepositorySettings) -> String {
    format!(
        "{SETTINGS_REPOSITORY_LABEL}: {SETTINGS_STRUCTURAL_MERGE_LABEL} {}, {SETTINGS_OS_SANDBOX_AGENTS_LABEL} {}\n",
        if settings.structural_merge() { SETTINGS_ENABLED } else { SETTINGS_DISABLED },
        if settings.os_sandbox_agents() { SETTINGS_ENABLED } else { SETTINGS_DISABLED },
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
            };
            let command_name = match command {
                SettingsCommand::Show => SETTINGS_SHOW_COMMAND,
                SettingsCommand::Path => {
                    let common = metadata.common().to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?;
                    return path_output(store::repository_settings_path(&store, common));
                }
                SettingsCommand::Get { key } => {
                    return setting_output(SettingsKey::parse(&key)?, &settings);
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
            };
            Output::new(command_name, &settings, settings_text(&settings))
        }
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
        SettingsCommand::Get { key } => {
            let key = SettingsKey::parse(&key)?;
            let repository = target.repository_settings(RepositorySettingsOperation::Show).await?;
            setting_value_output(key.repository_value(&repository)?)
        }
        SettingsCommand::Set { key, value } => {
            let key = SettingsKey::parse(&key)?;
            let enabled = value
                .parse()
                .map_err(|_| Error::Validation { reason: SETTINGS_BAD_VALUE.to_owned() })?;
            let operation = key
                .repository_operation(enabled)
                .ok_or_else(|| Error::Validation { reason: SETTINGS_UNKNOWN_KEY.to_owned() })?;
            let repository = target.repository_settings(operation).await?;
            let text = repository_settings_text(&repository);
            Output::new(SETTINGS_SET_COMMAND, &RepositorySettingsScope { repository }, text)
        }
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
