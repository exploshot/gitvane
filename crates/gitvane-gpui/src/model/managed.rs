use std::path::Path;

use gitvane_core::model_providers::{ModelProviderAvailability, ModelProviderSnapshot};
use gitvane_core::provider_accounts::{SavedAccountUnavailable, SavedAccounts};
use shared_errors::{Error, Result};
use shared_types::agent_runtime::IsolationClass;
use shared_types::provider::ProviderTokenKind;
use shared_types::settings_schema::{AGENT_CLI_KEYS, CLAUDE_CODE_CLI_OPTION, CODEX_CLI_OPTION};
use shared_types::user_guest_layer::UserLayerStatus;
use shared_types::{AgentSettingsStatus, StoreIdentity};
use workspace_runtime::guest_layers::GuestLayerStatus;

use crate::copy;
use crate::model::{CommandKind, CommandReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedPage {
    GitAccounts,
    ModelProviders,
    GuestImage,
    UserLayers,
    EngineRemotes,
    About,
}

impl ManagedPage {
    pub const ALL: [Self; 6] = [
        Self::GitAccounts,
        Self::ModelProviders,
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
    ActivateLayer(String),
    RemoveLayer(String),
    BuildLayer { name: String, packages: Vec<String>, flake_ref: Option<String> },
    RefreshLayers,
    FetchGuestLayer(String),
    RemoveGuestLayer(String),
    RemoveAllGuestLayers,
    PruneGuestLayers,
    RefreshGuestLayers,
    RefreshStorage,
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
            Self::RefreshStorage => copy::JOB_REFRESHING_STORAGE,
            Self::BuildLayer { .. } => copy::JOB_BUILDING_LAYER,
            Self::RefreshLayers => copy::JOB_REFRESHING_LAYERS,
            _ => copy::JOB_CHANGING_MANAGED,
        }
    }

    pub fn failure(&self, error: &Error) -> &'static str {
        match self {
            Self::Fetch(_) => CommandKind::Fetch.failure(error),
            Self::Push(_) => CommandKind::Push.failure(error),
            Self::BuildLayer { .. } => copy::LAYER_BUILD_FAILED,
            _ => copy::MANAGED_MUTATION_FAILED,
        }
    }

    pub fn builds_layer(&self) -> bool {
        matches!(self, Self::BuildLayer { .. })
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

fn unavailable_detail(entry: &SavedAccountUnavailable) -> String {
    match entry.credential_store_reason {
        Some(reason) => copy::credential_note(reason).to_owned(),
        None => entry.detail.clone(),
    }
}

pub fn git_account_rows(accounts: &SavedAccounts) -> Vec<ManagedRow> {
    let saved = accounts.accounts.iter().map(|saved| {
        let account = &saved.account;
        let token = match saved.token_kind {
            ProviderTokenKind::PersonalAccess => copy::TOKEN_PERSONAL,
            ProviderTokenKind::OAuth => copy::TOKEN_OAUTH,
        };
        let verdict = saved
            .compatibility
            .as_ref()
            .map(|found| copy::compatibility_verdict(found.verdict, &found.minimum_version));
        row(
            &account.connection_id,
            &account.login,
            copy::account_detail(&account.web_origin, token, verdict),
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
            unavailable_detail(entry),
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
            let detail = copy::layer_detail(
                state,
                layer.unverified,
                layer.sha256.as_deref(),
                layer.bytes,
                layer.nixpkgs_revision.as_deref(),
            );
            row(&layer.name, &layer.name, detail, actions)
        })
        .collect()
}

pub fn about_rows(
    name: &str,
    version: &str,
    data_dir: &Path,
    settings_file: &Path,
    identity: &StoreIdentity,
) -> Vec<ManagedRow> {
    let mut rows: Vec<ManagedRow> = [
        (copy::ABOUT_NAME, name.to_owned()),
        (copy::ABOUT_VERSION, version.to_owned()),
        (copy::ABOUT_DATA_DIRECTORY, data_dir.display().to_string()),
        (copy::ABOUT_SETTINGS_FILE, settings_file.display().to_string()),
        (copy::ABOUT_SCHEMA, identity.schema_version.to_string()),
        (copy::STORAGE_FILE, identity.file_name.clone()),
        (copy::STORAGE_GRAPH_ROWS, identity.commit_graph_cache_rows.to_string()),
        (copy::STORAGE_VIEW_ROWS, identity.worktree_view_state_rows.to_string()),
        (copy::STORAGE_SETTINGS_ROWS, identity.app_settings_rows.to_string()),
        (copy::STORAGE_SESSION_ROWS, identity.workspace_session_rows.to_string()),
    ]
    .into_iter()
    .map(|(title, detail)| row(title, title, detail, Vec::new()))
    .collect();
    rows.push(row(
        copy::STORAGE_REFRESH_ID,
        copy::STORAGE_REFRESH_TITLE,
        copy::STORAGE_REFRESH_DETAIL,
        vec![action(copy::STORAGE_REFRESH, ManagedCommand::RefreshStorage)],
    ));
    rows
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
        CODEX_CLI_OPTION => status.codex_installed,
        CLAUDE_CODE_CLI_OPTION => status.claude_code_installed,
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
    CliGate { enabled: installed != Some(false), status: label }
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
