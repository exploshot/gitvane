use std::path::Path;

use git_engine::signing::{COMMIT_KEY, FALSE, FORMAT_KEY, OPENPGP, SSH, TAG_KEY, TRUE, X509};
use gitvane_core::model_providers::{ModelProviderAvailability, ModelProviderSnapshot};
use gitvane_core::provider_accounts::SavedAccounts;
use shared_errors::{Error, Result};
use shared_types::AgentSettingsStatus;
use shared_types::agent_runtime::IsolationClass;
use shared_types::provider::ProviderTokenKind;
use shared_types::user_guest_layer::UserLayerStatus;
use shared_types::{SigningFormat, SigningSettings};
use workspace_runtime::guest_layers::GuestLayerStatus;

use crate::copy;
use crate::model::{CommandKind, CommandReport};

const SIGNING_FORMATS: [&str; 3] = [OPENPGP, SSH, X509];
const AGENT_CLI_KEYS: [&str; 3] = ["agents.reviewerCli", "agents.featureCli", "agents.conflictCli"];
const CODEX_OPTION: &str = "codex";
const CLAUDE_CODE_OPTION: &str = "claudeCode";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedPage {
    GitAccounts,
    ModelProviders,
    CommitSigning,
    GuestImage,
    UserLayers,
    EngineRemotes,
    About,
}

impl ManagedPage {
    pub const ALL: [Self; 7] = [
        Self::GitAccounts,
        Self::ModelProviders,
        Self::CommitSigning,
        Self::GuestImage,
        Self::UserLayers,
        Self::EngineRemotes,
        Self::About,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedCommand {
    Disconnect(String),
    SetModelEnabled { account: String, enabled: bool, revision: String },
    RemoveModel { account: String, revision: String },
    SetSigning { key: &'static str, value: &'static str },
    ActivateLayer(String),
    RemoveLayer(String),
    FetchGuestLayer(String),
    RemoveGuestLayer(String),
    RemoveAllGuestLayers,
    PruneGuestLayers,
    RefreshGuestLayers,
    RevokeConsent(String),
    Fetch(String),
    Push(String),
}

impl ManagedCommand {
    pub fn job(&self) -> &'static str {
        match self {
            Self::Fetch(_) => CommandKind::Fetch.job(),
            Self::Push(_) => CommandKind::Push.job(),
            Self::FetchGuestLayer(_) => copy::JOB_FETCHING_GUEST_LAYER,
            Self::RemoveGuestLayer(_) => copy::JOB_REMOVING_GUEST_LAYER,
            Self::RemoveAllGuestLayers => copy::JOB_REMOVING_ALL_GUEST_LAYERS,
            Self::PruneGuestLayers => copy::JOB_PRUNING_GUEST_LAYERS,
            Self::RefreshGuestLayers => copy::JOB_REFRESHING_GUEST_LAYERS,
            _ => copy::JOB_CHANGING_MANAGED,
        }
    }

    pub fn failure(&self, error: &Error) -> &'static str {
        match self {
            Self::Fetch(_) => CommandKind::Fetch.failure(error),
            Self::Push(_) => CommandKind::Push.failure(error),
            _ => copy::MANAGED_MUTATION_FAILED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineOutcome {
    pub report: CommandReport,
    pub warning: Option<String>,
    pub rows: Vec<ManagedRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedAction {
    pub label: String,
    pub command: ManagedCommand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedState {
    Loading,
    Loaded(Vec<ManagedRow>),
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedDetail {
    Text(String),
    Unset,
}

impl From<String> for ManagedDetail {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<&str> for ManagedDetail {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<&String> for ManagedDetail {
    fn from(text: &String) -> Self {
        Self::Text(text.clone())
    }
}

impl From<&Option<String>> for ManagedDetail {
    fn from(value: &Option<String>) -> Self {
        match value {
            Some(text) => Self::Text(text.clone()),
            None => Self::Unset,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedRow {
    pub id: String,
    pub title: String,
    pub detail: ManagedDetail,
    pub actions: Vec<ManagedAction>,
}

pub(super) fn action(label: impl Into<String>, command: ManagedCommand) -> ManagedAction {
    ManagedAction { label: label.into(), command }
}

pub(super) fn row(
    id: impl Into<String>,
    title: impl Into<String>,
    detail: impl Into<ManagedDetail>,
    actions: Vec<ManagedAction>,
) -> ManagedRow {
    ManagedRow { id: id.into(), title: title.into(), detail: detail.into(), actions }
}

fn on_off(on: bool) -> &'static str {
    if on { copy::VALUE_ON } else { copy::VALUE_OFF }
}

pub fn git_account_rows(accounts: &SavedAccounts) -> Vec<ManagedRow> {
    let saved = accounts.accounts.iter().map(|saved| {
        let account = &saved.account;
        let token = match saved.token_kind {
            ProviderTokenKind::PersonalAccess => copy::TOKEN_PERSONAL,
            ProviderTokenKind::OAuth => copy::TOKEN_OAUTH,
        };
        row(
            &account.connection_id,
            &account.login,
            format!("{} - {token}", account.web_origin),
            vec![action(
                copy::ACTION_DISCONNECT,
                ManagedCommand::Disconnect(account.connection_id.clone()),
            )],
        )
    });
    let unavailable = accounts.unavailable.iter().map(|entry| {
        row(
            &entry.connection_id,
            format!("{} ({})", entry.connection_id, copy::UNAVAILABLE_ACCOUNT),
            &entry.detail,
            vec![action(
                copy::ACTION_DISCONNECT,
                ManagedCommand::Disconnect(entry.connection_id.clone()),
            )],
        )
    });
    saved.chain(unavailable).collect()
}

pub fn model_provider_rows(snapshot: &ModelProviderSnapshot) -> Vec<ManagedRow> {
    snapshot
        .accounts
        .iter()
        .map(|account| {
            let toggle = action(
                if account.enabled { copy::ACTION_DISABLE } else { copy::ACTION_ENABLE },
                ManagedCommand::SetModelEnabled {
                    account: account.id.clone(),
                    enabled: !account.enabled,
                    revision: snapshot.revision.clone(),
                },
            );
            row(
                &account.id,
                &account.label,
                format!(
                    "{} - {} - {}",
                    availability_label(account.availability),
                    on_off(account.enabled),
                    account.concurrency_cap
                ),
                vec![
                    toggle,
                    action(
                        copy::ACTION_REMOVE,
                        ManagedCommand::RemoveModel {
                            account: account.id.clone(),
                            revision: snapshot.revision.clone(),
                        },
                    ),
                ],
            )
        })
        .collect()
}

fn availability_label(availability: ModelProviderAvailability) -> &'static str {
    match availability {
        ModelProviderAvailability::Ready => copy::MODEL_READY,
        ModelProviderAvailability::SignedIn => copy::MODEL_SIGNED_IN,
        ModelProviderAvailability::SignedOut => copy::MODEL_SIGNED_OUT,
        ModelProviderAvailability::Unreachable => copy::MODEL_UNREACHABLE,
        ModelProviderAvailability::Unavailable => copy::MODEL_UNAVAILABLE,
    }
}

fn format_name(format: SigningFormat) -> &'static str {
    match format {
        SigningFormat::Openpgp => OPENPGP,
        SigningFormat::Ssh => SSH,
        SigningFormat::X509 => X509,
    }
}

fn toggle_action(
    on: bool,
    key: &'static str,
    enable: &'static str,
    disable: &'static str,
) -> ManagedAction {
    let (label, value) = if on { (disable, FALSE) } else { (enable, TRUE) };
    action(label, ManagedCommand::SetSigning { key, value })
}

pub fn signing_rows(settings: &SigningSettings) -> Vec<ManagedRow> {
    let global = &settings.global;
    let current = format_name(global.format);
    let formats = SIGNING_FORMATS
        .iter()
        .filter(|name| **name != current)
        .map(|name| {
            action(
                format!("{} {name}", copy::ACTION_FORMAT_PREFIX),
                ManagedCommand::SetSigning { key: FORMAT_KEY, value: name },
            )
        })
        .collect();
    vec![
        row(FORMAT_KEY, copy::SIGNING_FORMAT_TITLE, current, formats),
        row(
            COMMIT_KEY,
            copy::SIGNING_COMMITS_TITLE,
            on_off(global.commit_sign),
            vec![toggle_action(
                global.commit_sign,
                COMMIT_KEY,
                copy::ACTION_SIGN_COMMITS,
                copy::ACTION_STOP_SIGNING_COMMITS,
            )],
        ),
        row(
            TAG_KEY,
            copy::SIGNING_TAGS_TITLE,
            on_off(global.tag_sign),
            vec![toggle_action(
                global.tag_sign,
                TAG_KEY,
                copy::ACTION_SIGN_TAGS,
                copy::ACTION_STOP_SIGNING_TAGS,
            )],
        ),
        row(copy::SIGNING_KEY_TITLE, copy::SIGNING_KEY_TITLE, &global.key, Vec::new()),
        row(
            copy::SIGNING_GPG_PROGRAM_TITLE,
            copy::SIGNING_GPG_PROGRAM_TITLE,
            &global.gpg_program,
            Vec::new(),
        ),
        row(
            copy::SIGNING_SSH_PROGRAM_TITLE,
            copy::SIGNING_SSH_PROGRAM_TITLE,
            &global.ssh_program,
            Vec::new(),
        ),
    ]
}

pub fn layer_rows(layers: &[UserLayerStatus]) -> Vec<ManagedRow> {
    layers
        .iter()
        .map(|layer| {
            let state = match (layer.corrupt, layer.incompatible, layer.active) {
                (true, _, _) => copy::LAYER_CORRUPT,
                (_, true, _) => copy::LAYER_INCOMPATIBLE,
                (_, _, true) => copy::LAYER_ACTIVE,
                _ => copy::LAYER_INACTIVE,
            };
            let activate =
                action(copy::ACTION_ACTIVATE, ManagedCommand::ActivateLayer(layer.name.clone()));
            let remove =
                action(copy::ACTION_REMOVE, ManagedCommand::RemoveLayer(layer.name.clone()));
            let actions = if layer.active || layer.corrupt || layer.incompatible {
                vec![remove]
            } else {
                vec![activate, remove]
            };
            row(&layer.name, &layer.name, state, actions)
        })
        .collect()
}

pub fn about_rows(
    version: &str,
    data_dir: &Path,
    settings_file: &Path,
    schema: u32,
) -> Vec<ManagedRow> {
    [
        (copy::ABOUT_VERSION, version.to_owned()),
        (copy::ABOUT_DATA_DIRECTORY, data_dir.display().to_string()),
        (copy::ABOUT_SETTINGS_FILE, settings_file.display().to_string()),
        (copy::ABOUT_SCHEMA, schema.to_string()),
    ]
    .into_iter()
    .map(|(title, detail)| row(title, title, detail, Vec::new()))
    .collect()
}

fn guest_layer_state(layer: &GuestLayerStatus) -> &'static str {
    match (layer.corrupt, layer.fetching, layer.installed) {
        (true, _, _) => copy::GUEST_LAYER_DIGEST_MISMATCH,
        (_, true, _) => copy::GUEST_LAYER_FETCHING,
        (_, _, true) => copy::GUEST_LAYER_INSTALLED,
        _ => copy::GUEST_LAYER_ABSENT,
    }
}

fn guest_layer_row(label: &str, layer: &GuestLayerStatus) -> ManagedRow {
    let present = layer.installed || layer.corrupt;
    let fetch_label = if present { copy::GUEST_LAYER_UPDATE } else { copy::GUEST_LAYER_FETCH };
    let mut actions =
        vec![action(fetch_label, ManagedCommand::FetchGuestLayer(layer.name.clone()))];
    if present {
        actions.push(action(
            copy::ACTION_REMOVE,
            ManagedCommand::RemoveGuestLayer(layer.name.clone()),
        ));
    }
    let detail = copy::guest_layer_detail(
        guest_layer_state(layer),
        layer.version.as_deref(),
        layer.shipped_bytes,
        layer.installed_bytes,
        &layer.pinned_digest,
    );
    row(&layer.name, label, detail, actions)
}

pub fn guest_layer_rows(layers: &[GuestLayerStatus]) -> Result<Vec<ManagedRow>> {
    let mut rows = copy::GUEST_LAYER_LABELS
        .iter()
        .map(|(name, label)| {
            let layer = layers.iter().find(|layer| layer.name == *name).ok_or_else(|| {
                Error::Validation { reason: format!("{}: {name}", copy::GUEST_LAYER_MISSING) }
            })?;
            Ok(guest_layer_row(label, layer))
        })
        .collect::<Result<Vec<_>>>()?;
    rows.push(row(
        copy::GUEST_LAYER_ALL_ID,
        copy::GUEST_LAYER_ALL_TITLE,
        copy::GUEST_LAYER_ALL_DETAIL,
        vec![
            action(copy::GUEST_LAYER_REFRESH, ManagedCommand::RefreshGuestLayers),
            action(copy::GUEST_LAYER_PRUNE, ManagedCommand::PruneGuestLayers),
            action(copy::GUEST_LAYER_REMOVE_ALL, ManagedCommand::RemoveAllGuestLayers),
        ],
    ));
    Ok(rows)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliGate {
    pub enabled: bool,
    pub status: Option<&'static str>,
}

pub fn cli_gate(key: &str, option: &str, status: Option<&AgentSettingsStatus>) -> CliGate {
    if !AGENT_CLI_KEYS.contains(&key) {
        return CliGate { enabled: true, status: None };
    }
    let installed = status.and_then(|status| match option {
        CODEX_OPTION => status.codex_installed,
        CLAUDE_CODE_OPTION => status.claude_code_installed,
        _ => None,
    });
    let guest =
        status.is_some_and(|status| status.effective_backend == Some(IsolationClass::MicroVm));
    let label = match (installed, guest) {
        (Some(true), true) => Some(copy::AGENT_CLI_GUEST_INSTALLED),
        (Some(true), false) => Some(copy::AGENT_CLI_INSTALLED),
        (Some(false), true) => Some(copy::AGENT_CLI_GUEST_MISSING),
        (Some(false), false) => Some(copy::AGENT_CLI_MISSING),
        (None, _) => None,
    };
    CliGate { enabled: installed == Some(true), status: label }
}

pub fn agent_status_rows(status: &AgentSettingsStatus) -> Vec<ManagedRow> {
    let endpoint = match (status.mcp_endpoint_enabled, &status.mcp_endpoint_address) {
        (true, Some(address)) => address.clone(),
        (true, None) => copy::AGENT_MCP_AVAILABLE.to_owned(),
        (false, _) => copy::AGENT_MCP_UNAVAILABLE.to_owned(),
    };
    vec![
        row(
            copy::AGENT_BACKEND_ID,
            copy::AGENT_BACKEND_TITLE,
            copy::agent_backend_detail(status.effective_backend, status.fallback_reason.as_ref()),
            Vec::new(),
        ),
        row(copy::AGENT_MCP_ID, copy::AGENT_MCP_TITLE, endpoint, Vec::new()),
    ]
}
