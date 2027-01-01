use crate::symbols;
use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use chrono::NaiveDate;
use gitvane_core::antigravity::{
    ANTIGRAVITY_ACCESS_URL, ANTIGRAVITY_TERMS_URL, AntigravityAvailability,
};
use gitvane_core::companion::PairingStage;
use gitvane_core::model_providers::{
    ModelKeyService, ModelProviderAccount, ModelProviderAvailability, ModelProviderLane,
    ModelProviderSnapshot, SignInPlace,
};
use gitvane_core::provider_accounts::{SavedAccountUnavailable, SavedAccounts};
use gitvane_core::vm_sign_in::{SignInStep, takes_pasted_code};
use shared_errors::{Error, Result};
use shared_types::account_registry::{
    AccountToolKind, LoginEmail, OPENROUTER_SERVICE_URL, RunSpendingLimit,
};
use shared_types::agent_runtime::IsolationClass;
use shared_types::ai_help::AiHelpSettings;
use shared_types::companion::{CompanionCapability, CompanionDevice};
use shared_types::provider::{ProviderCompatibilityVerdict, ProviderKind, ProviderTokenKind};
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{AGENT_CLI_KEYS, SettingScope};
use shared_types::user_guest_layer::UserLayerStatus;
use shared_types::{
    AgentSettingsStatus, RepositoryTrackerBinding, StoreIdentity, TrackerConnection, TrackerSource,
};
use workspace_runtime::guest_layers::{self, GuestLayerStatus};
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotUsage;

use crate::atoms::{BadgeTone, IconName};
use crate::copy::{self, About};
use crate::element_ids;
use crate::model::times::message_label;
use crate::model::{CommandKind, CommandReport, KeyText, ModelSignIn};
use crate::system_notifications::Availability;
use crate::theme;

pub const GUEST_IMAGE_LICENCES_URL: &str =
    "https://github.com/exploshot/gitvane/blob/main/docs/guest-image-licenses.md";

const TOKEN_EXPIRY_WARNING_DAYS: i64 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedPage {
    GitAccounts,
    TeamSpace,
    ModelProviders,
    AiHelp,
    GuestImage,
    UserLayers,
    EngineRemotes,
    RepositoryAccess,
    Companion,
    About,
}

impl ManagedPage {
    pub const ALL: [Self; 10] = [
        Self::GitAccounts,
        Self::TeamSpace,
        Self::ModelProviders,
        Self::AiHelp,
        Self::GuestImage,
        Self::UserLayers,
        Self::EngineRemotes,
        Self::RepositoryAccess,
        Self::Companion,
        Self::About,
    ];

    pub const fn in_scope(self, scope: SettingScope) -> bool {
        match scope {
            SettingScope::Global => true,
            SettingScope::Repository => matches!(self, Self::EngineRemotes),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedCommand {
    Disconnect(String),
    RemoveTracker(TrackerConnection),
    RemoveLeftoverCredentials(TrackerConnection),
    BeginRemoveTracker(TrackerConnection),
    BeginEditTracker(TrackerConnection),
    SetModelEnabled { account: String, enabled: bool, revision: String },
    RemoveModel { account: String, revision: String },
    RenameModel { account: String, label: String, revision: String },
    BeginRenameModel { account: String, label: String, revision: String },
    BeginRemoveModel { account: String, label: String, revision: String },
    SetModelConcurrency { account: String, cap: usize, revision: String },
    ReorderModels { order: Vec<String>, revision: String },
    AddModel { service: ModelKeyService, label: String, key: KeyText, cap: usize },
    BeginReplaceModelKey(String),
    ReplaceModelKey { account: String, key: KeyText },
    TestModelKey(String),
    SetModelAutomatic { account: String, automatic_use: bool, revision: String },
    BeginModelLimit { account: String, limit: RunSpendingLimit, revision: String },
    SetModelLimit { account: String, limit: RunSpendingLimit, revision: String },
    ConnectModel(AccountToolKind),
    SignInModel { account: String, tool: AccountToolKind, place: SignInPlace },
    CancelModelLogin(String),
    BeginAntigravityTerms { account: Option<String>, sign_in: bool },
    ConfirmAntigravityTerms { account: Option<String> },
    AcceptAntigravityTerms,
    OpenLink(String),
    BeginAddModelKey,
    SubmitModelCode { account: String, code: KeyText },
    SignOutModel(String),
    DownloadAntigravity,
    SetModelMenu(Option<String>),
    CopyText(String, &'static str),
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
    BeginRevokeConsent { key: String, destination: String },
    RevokeConsent(String),
    PairCompanion,
    SettleCompanion { device: String, confirmed: bool },
    AllowCompanion { device: String, capabilities: Vec<CompanionCapability>, allowed: bool },
    BeginRevokeCompanion { device: String, name: String },
    RevokeCompanion(String),
    ManageCompanion(Box<CompanionDevice>),
    ShowCompanionPairing(Box<PairingStage>),
    ShowCompanionDetails(Vec<ManagedRow>),
    Fetch(String),
    Push(String),
    SetAiHelpSettings(AiHelpSettings),
    RevokeAiHelpConsent { id: String },
}

impl ManagedCommand {
    pub fn sign_in_tool(&self) -> Option<AccountToolKind> {
        match self {
            Self::ConnectModel(tool) | Self::SignInModel { tool, .. } => Some(*tool),
            Self::ConfirmAntigravityTerms { .. } => Some(AccountToolKind::Antigravity),
            _ => None,
        }
    }

    pub fn sign_in_place(&self) -> Option<SignInPlace> {
        match self {
            Self::SignInModel { place, .. } => Some(*place),
            _ => self.sign_in_tool().map(SignInPlace::usual),
        }
    }

    pub fn virtual_machine_sign_in(&self) -> Option<AccountToolKind> {
        match self.sign_in_place()? {
            SignInPlace::VirtualMachine { .. } => self.sign_in_tool(),
            SignInPlace::ThisComputer => None,
        }
    }

    pub fn job(&self) -> &'static str {
        match self {
            Self::Fetch(_) => CommandKind::Fetch.job(),
            Self::Push(_) => CommandKind::Push.job(),
            Self::FetchGuestLayer(_) => copy::JOB_FETCHING_GUEST_LAYER.as_str(),
            Self::RemoveGuestLayer(_) => copy::JOB_REMOVING_GUEST_LAYER.as_str(),
            Self::RemoveAllGuestLayers => copy::JOB_REMOVING_ALL_GUEST_LAYERS.as_str(),
            Self::PruneGuestLayers => copy::JOB_PRUNING_GUEST_LAYERS.as_str(),
            Self::AddModel { .. } => copy::JOB_ADDING_MODEL.as_str(),
            Self::ReplaceModelKey { .. } => copy::JOB_REPLACING_MODEL_KEY.as_str(),
            Self::TestModelKey(_) => copy::JOB_TESTING_MODEL_KEY.as_str(),
            Self::DownloadAntigravity => copy::JOB_DOWNLOADING_ANTIGRAVITY.as_str(),
            Self::SignOutModel(_) => copy::JOB_SIGNING_OUT_ANTIGRAVITY.as_str(),
            Self::RefreshGuestLayers => copy::JOB_REFRESHING_GUEST_LAYERS.as_str(),
            Self::RefreshStorage => copy::JOB_REFRESHING_STORAGE.as_str(),
            Self::BuildLayer { .. } => copy::JOB_BUILDING_LAYER.as_str(),
            Self::RefreshLayers => copy::JOB_REFRESHING_LAYERS.as_str(),
            Self::PairCompanion => copy::JOB_PAIRING_COMPANION.as_str(),
            Self::SetAiHelpSettings(_) => copy::JOB_SAVING_AI_HELP_SETTINGS.as_str(),
            Self::RevokeAiHelpConsent { .. } => copy::JOB_REVOKING_AI_HELP_CONSENT.as_str(),
            _ => copy::JOB_CHANGING_MANAGED.as_str(),
        }
    }

    pub fn model_claims(&self) -> Vec<String> {
        match self {
            Self::SetModelEnabled { account, .. }
            | Self::RemoveModel { account, .. }
            | Self::RenameModel { account, .. }
            | Self::BeginRenameModel { account, .. }
            | Self::BeginRemoveModel { account, .. }
            | Self::SetModelConcurrency { account, .. }
            | Self::SetModelAutomatic { account, .. }
            | Self::BeginModelLimit { account, .. }
            | Self::SetModelLimit { account, .. }
            | Self::ReplaceModelKey { account, .. }
            | Self::BeginReplaceModelKey(account)
            | Self::TestModelKey(account)
            | Self::SignOutModel(account)
            | Self::SignInModel { account, .. } => vec![account.clone()],
            Self::ReorderModels { order, .. } => order.clone(),
            Self::ConnectModel(tool) => vec![copy::tool_name(*tool).to_owned()],
            Self::DownloadAntigravity | Self::AcceptAntigravityTerms => {
                vec![copy::MODEL_ANTIGRAVITY_NAME.to_owned()]
            }
            Self::BeginAntigravityTerms { account: Some(account), .. }
            | Self::ConfirmAntigravityTerms { account: Some(account) } => vec![account.clone()],
            Self::BeginAntigravityTerms { account: None, .. }
            | Self::ConfirmAntigravityTerms { account: None } => {
                vec![copy::tool_name(AccountToolKind::Antigravity).to_owned()]
            }
            _ => Vec::new(),
        }
    }

    pub fn failure(&self, error: &Error) -> &'static str {
        match self {
            Self::Fetch(_) => CommandKind::Fetch.failure(error).as_str(),
            Self::Push(_) => CommandKind::Push.failure(error).as_str(),
            Self::BuildLayer { .. } => copy::LAYER_BUILD_FAILED.as_str(),
            Self::DownloadAntigravity => copy::MODEL_ANTIGRAVITY_DOWNLOAD_FAILED.as_str(),
            Self::SignOutModel(_) => copy::MODEL_ANTIGRAVITY_SIGN_OUT_FAILED.as_str(),
            Self::SubmitModelCode { .. } => copy::MODEL_ANTIGRAVITY_CODE_FAILED.as_str(),
            Self::PairCompanion => match error {
                Error::CredentialStoreUnavailable { reason } => {
                    copy::credential_note(*reason).as_str()
                }
                _ => copy::COMPANION_PAIRING_FAILED.as_str(),
            },
            Self::AllowCompanion { .. } => copy::COMPANION_PERMISSION_FAILED.as_str(),
            Self::FetchGuestLayer(name) if name == guest_layers::BASE_LAYER_NAME => {
                copy::GUEST_IMAGE_FETCH_FAILED.as_str()
            }
            Self::FetchGuestLayer(_) => copy::GUEST_LAYER_FETCH_FAILED.as_str(),
            Self::AddModel { .. } | Self::ReplaceModelKey { .. } | Self::TestModelKey(_)
                if matches!(error, Error::ModelKeyRefused { .. }) =>
            {
                copy::MODEL_KEY_TEST_FAILED.as_str()
            }
            _ if matches!(error, Error::ModelKeyRemovalFailed) => copy::MODEL_KEY_KEPT.as_str(),
            Self::SetAiHelpSettings(_) => copy::AI_HELP_SAVE_FAILED.as_str(),
            Self::RevokeAiHelpConsent { .. } => copy::AI_HELP_REVOKE_FAILED.as_str(),
            _ => copy::MANAGED_MUTATION_FAILED.as_str(),
        }
    }

    pub fn changes_provider_accounts(&self) -> bool {
        matches!(
            self,
            Self::Disconnect(_) | Self::RemoveTracker(_) | Self::RemoveLeftoverCredentials(_)
        )
    }

    pub fn changes_companion(&self) -> bool {
        matches!(
            self,
            Self::AllowCompanion { .. } | Self::SettleCompanion { .. } | Self::RevokeCompanion(_)
        )
    }

    pub fn builds_layer(&self) -> bool {
        matches!(self, Self::BuildLayer { .. })
    }
}

#[derive(Debug, Default)]
pub struct ModelBusy(BTreeSet<String>);

impl ModelBusy {
    pub fn blocks(&self, command: &ManagedCommand) -> bool {
        command.model_claims().iter().any(|claim| self.0.contains(claim))
    }

    pub fn begin(&mut self, command: &ManagedCommand) {
        self.0.extend(command.model_claims());
    }

    pub fn end(&mut self, command: &ManagedCommand) {
        for claim in command.model_claims() {
            self.0.remove(&claim);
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
    pub unavailable: Option<&'static str>,
    pub primary: bool,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardMark {
    Account(IconName),
    SignedIn,
    SigningIn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedRow {
    pub id: String,
    pub title: String,
    pub detail: ManagedDetail,
    pub actions: Vec<ManagedAction>,
    pub provider: Option<ProviderKind>,
    pub card: Option<CardMark>,
    pub tracker: bool,
    pub failure: Option<(&'static str, String)>,
    pub badge: Option<(&'static str, BadgeTone)>,
    pub hint: Option<String>,
    pub about: &'static About,
}

pub(super) fn action(label: impl Into<String>, command: ManagedCommand) -> ManagedAction {
    ManagedAction { label: label.into(), command, unavailable: None, primary: false }
}

pub(super) fn unavailable_action(
    label: impl Into<String>,
    command: ManagedCommand,
    reason: &'static str,
) -> ManagedAction {
    ManagedAction { unavailable: Some(reason), ..action(label, command) }
}

pub(super) fn row(
    id: impl Into<String>,
    title: impl Into<String>,
    detail: impl Into<ManagedDetail>,
    actions: Vec<ManagedAction>,
    about: &'static About,
) -> ManagedRow {
    ManagedRow {
        about,
        id: id.into(),
        title: title.into(),
        detail: detail.into(),
        actions,
        provider: None,
        card: None,
        tracker: false,
        failure: None,
        badge: None,
        hint: None,
    }
}

fn unavailable_detail(entry: &SavedAccountUnavailable) -> String {
    match entry.credential_store_reason {
        Some(reason) => copy::credential_state(reason).to_owned(),
        None => entry.detail.clone(),
    }
}

pub fn note_token_expiry(
    rows: &mut [ManagedRow],
    connection_id: &str,
    day: Option<NaiveDate>,
    today: NaiveDate,
) {
    for row in rows.iter_mut().filter(|row| row.id == connection_id) {
        let line = match day {
            Some(day) if day <= today => copy::TOKEN_EXPIRED.to_owned(),
            Some(day) => copy::token_expires(day),
            None => copy::TOKEN_EXPIRY_UNKNOWN.to_owned(),
        };
        row.hint = Some(match row.hint.take() {
            Some(hint) => [hint, line].join(symbols::DOT_SEPARATOR),
            None => line,
        });
        if let Some(warning) = day.and_then(|day| token_expiry_warning(day, today)) {
            row.badge = Some((warning.as_str(), BadgeTone::Warning));
        }
    }
}

pub fn token_expiry_warning(day: NaiveDate, today: NaiveDate) -> Option<::texts::Text> {
    match (day - today).num_days() {
        ..=0 => Some(copy::TOKEN_EXPIRED),
        1..=TOKEN_EXPIRY_WARNING_DAYS => Some(copy::TOKEN_EXPIRES_SOON),
        _ => None,
    }
}

pub fn git_account_rows(accounts: &SavedAccounts) -> Vec<ManagedRow> {
    let saved = accounts.accounts.iter().map(|saved| {
        let account = &saved.account;
        let token = match saved.token_kind {
            ProviderTokenKind::PersonalAccess => copy::TOKEN_PERSONAL,
            ProviderTokenKind::OAuth => copy::TOKEN_OAUTH,
        };
        let verdict = saved.compatibility.as_ref();
        let below = verdict
            .is_some_and(|found| found.verdict == ProviderCompatibilityVerdict::BelowMinimum);
        let hint =
            std::iter::once(token.to_owned())
                .chain(verdict.map(|found| {
                    copy::compatibility_verdict(found.verdict, &found.minimum_version)
                }))
                .collect::<Vec<_>>()
                .join(symbols::DOT_SEPARATOR);
        ManagedRow {
            provider: Some(account.kind),
            hint: Some(hint),
            badge: below.then_some((copy::COMPATIBILITY_BELOW.as_str(), BadgeTone::Warning)),
            ..row(
                &account.connection_id,
                &account.login,
                copy::origin_host(&account.web_origin),
                vec![action(
                    copy::ACTION_DISCONNECT,
                    ManagedCommand::Disconnect(account.connection_id.clone()),
                )],
                &copy::ABOUT_ROW_ACCOUNT_SAVED,
            )
        }
    });
    let unavailable = accounts.unavailable.iter().map(|entry| {
        row(
            &entry.connection_id,
            copy::unavailable_account(&entry.connection_id),
            unavailable_detail(entry),
            vec![action(
                copy::ACTION_DISCONNECT,
                ManagedCommand::Disconnect(entry.connection_id.clone()),
            )],
            match entry.credential_store_reason {
                Some(reason) => copy::credential_about(reason),
                None => &copy::ABOUT_ROW_ACCOUNT_UNAVAILABLE,
            },
        )
    });
    saved.chain(unavailable).collect()
}

pub fn has_trackers(rows: &[ManagedRow]) -> bool {
    rows.iter().any(|row| row.tracker)
}

pub fn tracker_detail(
    tracker: &TrackerConnection,
    binding: Option<&RepositoryTrackerBinding>,
) -> String {
    match binding {
        Some(binding) => copy::labelled(
            copy::REPO_SETTINGS_PREFIXES,
            binding.prefixes.join(symbols::LIST_SEPARATOR),
        ),
        None => tracker.base_url.clone(),
    }
}

const fn tracker_kind(source: TrackerSource) -> ::texts::Text {
    match source {
        TrackerSource::YouTrack => copy::ACCOUNT_YOUTRACK,
        TrackerSource::Jira => copy::ACCOUNT_JIRA,
    }
}

pub fn tracker_rows(trackers: &[TrackerConnection]) -> Vec<ManagedRow> {
    trackers
        .iter()
        .map(|tracker| ManagedRow {
            tracker: true,
            hint: Some(tracker_kind(tracker.source).to_owned()),
            ..row(
                format!("tracker:{}", tracker.connection_id),
                &tracker.label,
                tracker_detail(tracker, None),
                vec![
                    action(
                        copy::REPO_SETTINGS_EDIT,
                        ManagedCommand::BeginEditTracker(tracker.clone()),
                    ),
                    action(
                        copy::ACCOUNT_REPLACE_TOKEN_ACTION,
                        ManagedCommand::BeginEditTracker(tracker.clone()),
                    ),
                    action(
                        copy::ACTION_DISCONNECT,
                        ManagedCommand::BeginRemoveTracker(tracker.clone()),
                    ),
                ],
                &copy::ABOUT_ROW_TRACKER,
            )
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelLogin {
    pub account_id: String,
    pub tool: AccountToolKind,
    pub new_account: bool,
    pub place: SignInPlace,
    pub terminal_fallback: bool,
    pub sign_in_url: Option<String>,
    pub sign_in_step: Option<SignInStep>,
    pub page_url: Option<String>,
}

struct Tile {
    id: &'static str,
    tool: AccountToolKind,
    about: &'static About,
}

const TILES: [Tile; 3] = [
    Tile {
        id: element_ids::MODEL_TILE_CLAUDE_ID,
        tool: AccountToolKind::ClaudeCode,
        about: &copy::ABOUT_ROW_MODEL_CLAUDE,
    },
    Tile {
        id: element_ids::MODEL_TILE_CODEX_ID,
        tool: AccountToolKind::Codex,
        about: &copy::ABOUT_ROW_MODEL_CODEX,
    },
    Tile {
        id: element_ids::MODEL_TILE_ANTIGRAVITY_ID,
        tool: AccountToolKind::Antigravity,
        about: &copy::ABOUT_ROW_MODEL_ANTIGRAVITY,
    },
];

fn cli_available(snapshot: &ModelProviderSnapshot, tool: AccountToolKind) -> Option<bool> {
    match tool {
        AccountToolKind::ClaudeCode => snapshot.claude_available,
        AccountToolKind::Codex => snapshot.codex_available,
        AccountToolKind::Antigravity => {
            Some(snapshot.antigravity == AntigravityAvailability::Ready)
        }
    }
}

fn terms_action() -> ManagedAction {
    action(
        copy::MODEL_ANTIGRAVITY_TERMS,
        ManagedCommand::OpenLink(ANTIGRAVITY_TERMS_URL.to_owned()),
    )
}

fn after_terms(
    snapshot: &ModelProviderSnapshot,
    tool: AccountToolKind,
    account: Option<String>,
    command: ManagedCommand,
) -> ManagedCommand {
    if tool == AccountToolKind::Antigravity && !snapshot.antigravity_terms_confirmed {
        ManagedCommand::BeginAntigravityTerms { account, sign_in: true }
    } else {
        command
    }
}

fn missing_tool(
    snapshot: &ModelProviderSnapshot,
    tool: AccountToolKind,
) -> (String, Vec<ManagedAction>) {
    let install = match tool {
        AccountToolKind::ClaudeCode => copy::MODEL_CLAUDE_INSTALL,
        AccountToolKind::Codex => copy::MODEL_CODEX_INSTALL,
        AccountToolKind::Antigravity => {
            let (state, download) = antigravity_download(snapshot.antigravity);
            let actions = download
                .map(|label| action(label, ManagedCommand::DownloadAntigravity))
                .into_iter()
                .chain(std::iter::once(terms_action()))
                .collect();
            return (state.to_owned(), actions);
        }
    };
    let label = copy::model_install_action(copy::tool_name(tool));
    (
        copy::MODEL_CLI_MISSING.to_owned(),
        vec![action(
            label,
            ManagedCommand::CopyText(install.to_owned(), copy::COPIED_COMMAND.as_str()),
        )],
    )
}

fn login_state(login: &ModelLogin) -> &'static str {
    match (login.tool, &login.sign_in_url) {
        (AccountToolKind::Antigravity, None) => copy::antigravity_step(login.sign_in_step).as_str(),
        (_, None) if login.sign_in_step.is_some() => {
            copy::antigravity_step(login.sign_in_step).as_str()
        }
        (tool, Some(_)) if takes_pasted_code(tool) => copy::MODEL_ANTIGRAVITY_WAITING.as_str(),
        _ if login.terminal_fallback => copy::MODEL_TERMINAL_WAITING.as_str(),
        _ => copy::MODEL_WAITING.as_str(),
    }
}

fn login_command(snapshot: &ModelProviderSnapshot, login: &ModelLogin) -> Option<String> {
    snapshot
        .accounts
        .iter()
        .find(|account| account.id == login.account_id)
        .and_then(|account| account.login_command.as_ref())
        .filter(|_| login.terminal_fallback)
        .map(|command| copy::labelled(copy::MODEL_TERMINAL_COMMAND, command))
}

fn copy_login_action(account: &ModelProviderAccount) -> Option<ManagedAction> {
    if !matches!(account.lane, ModelProviderLane::Subscription) {
        return None;
    }
    let command = account.login_command.as_ref()?;
    Some(action(
        copy::MODEL_ACTION_COPY_LOGIN,
        ManagedCommand::CopyText(command.clone(), copy::COPIED_COMMAND.as_str()),
    ))
}

fn login_actions(snapshot: &ModelProviderSnapshot, login: &ModelLogin) -> Vec<ManagedAction> {
    let mut actions = Vec::new();
    if login.terminal_fallback
        && let Some(account) = snapshot
            .accounts
            .iter()
            .find(|account| account.id == login.account_id && account.tool == login.tool)
    {
        actions.extend(copy_login_action(account));
    }
    if let Some(url) = &login.page_url {
        actions
            .push(action(copy::MODEL_ACTION_OPEN_SIGN_IN, ManagedCommand::OpenLink(url.clone())));
    }
    actions.push(action(
        copy::MODEL_ACTION_CANCEL,
        ManagedCommand::CancelModelLogin(login.account_id.clone()),
    ));
    actions
}

fn tile_row(snapshot: &ModelProviderSnapshot, logins: &[ModelLogin], tile: &Tile) -> ManagedRow {
    let name = copy::tool_name(tile.tool);
    let antigravity = tile.tool == AccountToolKind::Antigravity;
    let found = match cli_available(snapshot, tile.tool) {
        Some(true) if antigravity => copy::MODEL_ANTIGRAVITY_READY.as_str(),
        Some(true) => copy::MODEL_CLI_FOUND.as_str(),
        Some(false) => {
            let (state, actions) = missing_tool(snapshot, tile.tool);
            return row(tile.id, name, state, actions, tile.about);
        }
        None => copy::MODEL_CLI_CHECK_FAILED.as_str(),
    };
    let joined = logins.iter().find(|login| login.new_account && login.tool == tile.tool);
    if let Some(login) = joined {
        let pending = row(tile.id, name, found, Vec::new(), tile.about);
        return signing_in(pending, snapshot, login);
    }
    let command = ManagedCommand::ConnectModel(tile.tool);
    let mut connect = action(name, after_terms(snapshot, tile.tool, None, command));
    connect.unavailable = (!logins.is_empty()).then_some(copy::MODEL_REASON_SIGN_IN_FIRST.as_str());
    let actions = std::iter::once(connect).chain(antigravity.then(terms_action)).collect();
    row(tile.id, name, found, actions, tile.about)
}

fn signing_in(row: ManagedRow, snapshot: &ModelProviderSnapshot, login: &ModelLogin) -> ManagedRow {
    ManagedRow {
        detail: login_state(login).into(),
        actions: login_actions(snapshot, login),
        hint: login_command(snapshot, login),
        card: Some(CardMark::SigningIn),
        ..row
    }
}

fn joining(logins: &[ModelLogin], account: &ModelProviderAccount) -> bool {
    logins.iter().any(|login| login.new_account && login.account_id == account.id)
}

fn key_row() -> ManagedRow {
    row(
        element_ids::MODEL_ADD_KEY_ID,
        copy::MODEL_ADD_TITLE,
        String::new(),
        vec![action(copy::MODEL_ADD_TITLE, ManagedCommand::BeginAddModelKey)],
        &copy::ABOUT_ROW_MODEL_ADD_KEY,
    )
}

fn capacity_row(snapshot: &ModelProviderSnapshot, listed: usize) -> ManagedRow {
    let line = match listed {
        0 => copy::MODEL_NO_ACCOUNT.to_owned(),
        _ => copy::model_capacity(snapshot.available_capacity),
    };
    row(
        element_ids::MODEL_CAPACITY_ID,
        line,
        String::new(),
        Vec::new(),
        &copy::ABOUT_ROW_MODEL_CAPACITY,
    )
}

fn model_status(
    snapshot: &ModelProviderSnapshot,
    account: &ModelProviderAccount,
) -> Result<String> {
    if !account.enabled {
        return Ok(match account.running {
            0 => copy::EFFECT_DISABLED.to_owned(),
            running => copy::model_disabled_running(running),
        });
    }
    if account.key_refusal.is_some() {
        return Ok(copy::MODEL_KEY_REFUSED.to_owned());
    }
    if matches!(account.lane, ModelProviderLane::Subscription)
        && matches!(account.availability, ModelProviderAvailability::Unavailable)
    {
        match cli_available(snapshot, account.tool) {
            Some(true) => {}
            Some(false) => return Ok(copy::MODEL_CLI_MISSING.to_owned()),
            None => return Ok(copy::MODEL_CLI_CHECK_FAILED.to_owned()),
        }
    }
    match account.availability {
        ModelProviderAvailability::SignedOut
        | ModelProviderAvailability::Unavailable
        | ModelProviderAvailability::Unreachable
        | ModelProviderAvailability::Checking
        | ModelProviderAvailability::ExperimentalOff => {
            return Ok(availability_label(account).to_owned());
        }
        _ => {}
    }
    if let Some(cooling) = &account.cooling {
        let millis = u64::try_from(cooling.until_ms)
            .map_err(|_| Error::Validation { reason: copy::MODEL_COOLING_INVALID.to_owned() })?;
        let at = UNIX_EPOCH + Duration::from_millis(millis);
        return Ok(copy::model_cooling(&message_label(at, &chrono::Local), cooling.estimated));
    }
    if account.running > 0 {
        return Ok(copy::model_count(account.running, copy::MODEL_RUNNING.as_str()));
    }
    Ok(availability_label(account).to_owned())
}

fn lane_label(account: &ModelProviderAccount) -> &str {
    match account.lane {
        ModelProviderLane::Service => match account.service_url.as_deref() {
            Some(url) if url != OPENROUTER_SERVICE_URL => url,
            _ => copy::MODEL_LANE_OPENROUTER.as_str(),
        },
        ModelProviderLane::Subscription => copy::MODEL_LANE_SUBSCRIPTION.as_str(),
        ModelProviderLane::ApiKey => copy::MODEL_LANE_API_KEY.as_str(),
        ModelProviderLane::Local => copy::MODEL_LANE_LOCAL.as_str(),
    }
}

fn key_program_actions(
    snapshot: &ModelProviderSnapshot,
    account: &ModelProviderAccount,
) -> Vec<ManagedAction> {
    if account.tool != AccountToolKind::Antigravity
        || !account.paid_by_key()
        || matches!(account.availability, ModelProviderAvailability::ExperimentalOff)
    {
        return Vec::new();
    }
    let terms = (!snapshot.antigravity_terms_confirmed).then(|| {
        let command = ManagedCommand::BeginAntigravityTerms {
            account: Some(account.id.clone()),
            sign_in: false,
        };
        action(copy::MODEL_ANTIGRAVITY_TERMS_ACCEPT, command)
    });
    let download = antigravity_download(snapshot.antigravity)
        .1
        .map(|label| action(label, ManagedCommand::DownloadAntigravity));
    terms.into_iter().chain(download).collect()
}

fn antigravity_download(
    availability: AntigravityAvailability,
) -> (&'static str, Option<&'static str>) {
    match availability {
        AntigravityAvailability::Ready => (copy::MODEL_ANTIGRAVITY_READY.as_str(), None),
        AntigravityAvailability::LauncherRequired => (
            copy::MODEL_ANTIGRAVITY_LAUNCHER_REQUIRED.as_str(),
            Some(copy::MODEL_ANTIGRAVITY_DOWNLOAD_LAUNCHER.as_str()),
        ),
        AntigravityAvailability::DownloadRequired => (
            copy::MODEL_ANTIGRAVITY_DOWNLOAD_REQUIRED.as_str(),
            Some(copy::MODEL_ANTIGRAVITY_DOWNLOAD.as_str()),
        ),
    }
}

fn account_actions(
    snapshot: &ModelProviderSnapshot,
    account: &ModelProviderAccount,
    index: usize,
) -> Vec<ManagedAction> {
    let revision = snapshot.revision.clone();
    let id = account.id.clone();
    let subscription = matches!(account.lane, ModelProviderLane::Subscription);
    let personal = account.tool == AccountToolKind::Antigravity;
    let toggle_label = if account.enabled { copy::ACTION_DISABLE } else { copy::ACTION_ENABLE };
    let mut actions = vec![action(
        toggle_label,
        ManagedCommand::SetModelEnabled {
            account: id.clone(),
            enabled: !account.enabled,
            revision: revision.clone(),
        },
    )];
    let in_machine = account.vm_sign_ins.is_some_and(|count| count > 0);
    if subscription && personal && in_machine {
        actions.push(action(
            copy::MODEL_ANTIGRAVITY_SIGN_OUT,
            ManagedCommand::SignOutModel(id.clone()),
        ));
        actions.push(action(
            copy::MODEL_ANTIGRAVITY_REMOVE_ACCESS,
            ManagedCommand::OpenLink(ANTIGRAVITY_ACCESS_URL.to_owned()),
        ));
    }
    if subscription && !personal && in_machine {
        let another = ModelSignIn { account: id.clone(), tool: account.tool, another: true };
        actions.push(action(copy::MODEL_ACTION_ADD_SIGN_IN, another.command()));
    }
    actions.extend(copy_login_action(account));
    actions.extend(key_program_actions(snapshot, account));
    if account.paid_by_key()
        && !matches!(account.availability, ModelProviderAvailability::ExperimentalOff)
    {
        actions.extend([
            action(copy::MODEL_ACTION_TEST_KEY, ManagedCommand::TestModelKey(id.clone())),
            action(
                copy::MODEL_ACTION_REPLACE_KEY,
                ManagedCommand::BeginReplaceModelKey(id.clone()),
            ),
            action(
                if account.automatic_use {
                    copy::MODEL_ACTION_ONLY_CHOSEN
                } else {
                    copy::MODEL_ACTION_AUTOMATIC
                },
                ManagedCommand::SetModelAutomatic {
                    account: id.clone(),
                    automatic_use: !account.automatic_use,
                    revision: revision.clone(),
                },
            ),
        ]);
        actions.extend(account.run_limit.map(|limit| {
            action(
                copy::MODEL_ACTION_LIMIT,
                ManagedCommand::BeginModelLimit {
                    account: id.clone(),
                    limit,
                    revision: revision.clone(),
                },
            )
        }));
    }
    actions.push(action(
        copy::MODEL_ACTION_RENAME,
        ManagedCommand::BeginRenameModel {
            account: id.clone(),
            label: account.label.clone(),
            revision: revision.clone(),
        },
    ));
    let reduced =
        account.concurrency_cap.checked_sub(1).filter(|cap| *cap >= theme::MODEL_MIN_CONCURRENCY);
    let concurrency = |label, cap| {
        action(
            label,
            ManagedCommand::SetModelConcurrency {
                account: id.clone(),
                cap,
                revision: revision.clone(),
            },
        )
    };
    actions.extend(reduced.map(|cap| concurrency(copy::MODEL_ACTION_FEWER_RUNS, cap)));
    if !personal {
        actions.push(concurrency(
            copy::MODEL_ACTION_MORE_RUNS,
            account.concurrency_cap.saturating_add(1),
        ));
    }
    let order: Vec<String> = snapshot.accounts.iter().map(|other| other.id.clone()).collect();
    let moved = |from: usize, to: usize| {
        let mut order = order.clone();
        order.swap(from, to);
        ManagedCommand::ReorderModels { order, revision: revision.clone() }
    };
    actions.push(match index.checked_sub(1) {
        Some(above) => action(copy::MODEL_ACTION_MOVE_UP, moved(index, above)),
        None => unavailable_action(
            copy::MODEL_ACTION_MOVE_UP,
            moved(index, index),
            copy::MODEL_REASON_FIRST.as_str(),
        ),
    });
    actions.push(if index + 1 < snapshot.accounts.len() {
        action(copy::MODEL_ACTION_MOVE_DOWN, moved(index, index + 1))
    } else {
        unavailable_action(
            copy::MODEL_ACTION_MOVE_DOWN,
            moved(index, index),
            copy::MODEL_REASON_LAST.as_str(),
        )
    });
    actions.push(action(
        copy::ACTION_REMOVE,
        ManagedCommand::BeginRemoveModel {
            account: id.clone(),
            label: account.label.clone(),
            revision: revision.clone(),
        },
    ));
    actions
}

fn account_icon(account: &ModelProviderAccount) -> IconName {
    match (&account.lane, account.tool) {
        (ModelProviderLane::Subscription, AccountToolKind::ClaudeCode) => IconName::Sparkles,
        (ModelProviderLane::Subscription, AccountToolKind::Codex) => IconName::Terminal,
        (ModelProviderLane::Subscription, AccountToolKind::Antigravity) => IconName::Zap,
        _ => IconName::KeyRound,
    }
}

fn account_row(
    snapshot: &ModelProviderSnapshot,
    account: &ModelProviderAccount,
    index: usize,
    login: Option<&ModelLogin>,
) -> Result<ManagedRow> {
    let tool = copy::tool_name(account.tool);
    let other_name = (tool != account.label).then(|| tool.to_owned());
    let subscription = matches!(account.lane, ModelProviderLane::Subscription);
    let status = model_status(snapshot, account)?;
    let mut facts = Vec::new();
    if subscription {
        let in_halves = [
            copy::MODEL_SIGNED_IN.as_str(),
            copy::MODEL_SIGNED_OUT.as_str(),
            copy::MODEL_READY.as_str(),
        ];
        facts.extend(Some(status).filter(|status| !in_halves.contains(&status.as_str())));
        if let LoginEmail::Known(email) = &account.login_email {
            facts.push(email.clone());
        }
        facts.extend(other_name.clone());
    } else {
        facts.extend([status, lane_label(account).to_owned()]);
    }
    let mut failure = None;
    if account.login_email == LoginEmail::Unreadable {
        failure = Some((copy::MODEL_LOGIN_EMAIL_UNREADABLE.as_str(), account.label.clone()));
    }
    facts.push(copy::model_count(account.concurrency_cap, copy::MODEL_PARALLEL.as_str()));
    facts.extend(account.model.clone());
    facts.extend(account.run_limit.map(copy::model_run_limit));
    if account.paid_by_key() {
        facts.push(
            if account.automatic_use {
                copy::MODEL_AUTOMATIC.as_str()
            } else {
                copy::MODEL_ONLY_CHOSEN.as_str()
            }
            .to_owned(),
        );
    }
    facts.extend(account.key_check.as_ref().map(texts::outcomes::key_check));
    facts.extend(account.key_refusal.map(texts::errors::shown_reason));
    let facts = facts.join(symbols::DOT_SEPARATOR);
    let (detail, hint) =
        if subscription { (String::new(), Some(facts)) } else { (facts, other_name) };
    let actions = match login {
        Some(_) => Vec::new(),
        None => account_actions(snapshot, account, index),
    };
    Ok(ManagedRow {
        card: Some(CardMark::Account(account_icon(account))),
        failure,
        hint,
        ..row(&account.id, &account.label, detail, actions, &copy::ABOUT_ROW_MODEL_ACCOUNT)
    })
}

fn sign_in_button(signed_in: bool, again: &str, command: ManagedCommand) -> ManagedAction {
    if signed_in {
        action(again, command)
    } else {
        ManagedAction { primary: true, ..action(copy::MODEL_ACTION_SIGN_IN, command) }
    }
}

fn computer_row(
    snapshot: &ModelProviderSnapshot,
    account: &ModelProviderAccount,
    state: ModelProviderAvailability,
) -> ManagedRow {
    let signed_in = matches!(state, ModelProviderAvailability::SignedIn);
    let label = match state {
        ModelProviderAvailability::SignedIn => copy::MODEL_SIGNED_IN.as_str(),
        ModelProviderAvailability::SignedOut => copy::MODEL_NOT_SIGNED_IN.as_str(),
        ModelProviderAvailability::Checking => copy::MODEL_CHECKING.as_str(),
        _ => copy::MODEL_UNAVAILABLE.as_str(),
    };
    let command = ManagedCommand::SignInModel {
        account: account.id.clone(),
        tool: account.tool,
        place: SignInPlace::ThisComputer,
    };
    let mut button =
        sign_in_button(signed_in, copy::MODEL_ACTION_SIGN_IN_AGAIN_HERE.as_str(), command);
    if cli_available(snapshot, account.tool) == Some(false) {
        button.unavailable = Some(copy::MODEL_REASON_CLI_MISSING.as_str());
    }
    let shown = row(
        format!("{}{}", account.id, element_ids::MODEL_THIS_COMPUTER_SUFFIX),
        copy::MODEL_THIS_COMPUTER.as_str(),
        label,
        vec![button],
        &copy::ABOUT_ROW_MODEL_THIS_COMPUTER,
    );
    ManagedRow { card: signed_in.then_some(CardMark::SignedIn), ..shown }
}

fn machine_row(
    snapshot: &ModelProviderSnapshot,
    account: &ModelProviderAccount,
    count: usize,
) -> ManagedRow {
    let sign_in = ModelSignIn { account: account.id.clone(), tool: account.tool, another: false };
    let command = after_terms(snapshot, account.tool, Some(account.id.clone()), sign_in.command());
    let again = copy::MODEL_ACTION_SIGN_IN_AGAIN_MACHINE;
    let mut button = sign_in_button(count > 0, again.as_str(), command);
    let personal = account.tool == AccountToolKind::Antigravity;
    if personal && cli_available(snapshot, account.tool) == Some(false) {
        button.unavailable = Some(copy::MODEL_REASON_CLI_MISSING.as_str());
    }
    let actions = if personal && !account.enabled { Vec::new() } else { vec![button] };
    let shown = row(
        format!("{}{}", account.id, element_ids::MODEL_VIRTUAL_MACHINE_SUFFIX),
        copy::MODEL_VIRTUAL_MACHINE,
        copy::model_vm_sign_ins(count),
        actions,
        &copy::ABOUT_ROW_MODEL_VIRTUAL_MACHINE,
    );
    ManagedRow { card: (count > 0).then_some(CardMark::SignedIn), ..shown }
}

fn sign_in_rows(
    snapshot: &ModelProviderSnapshot,
    account: &ModelProviderAccount,
    login: Option<&ModelLogin>,
) -> impl Iterator<Item = ManagedRow> {
    let here = login.filter(|login| login.place == SignInPlace::ThisComputer);
    let there = login.filter(|login| login.place != SignInPlace::ThisComputer);
    let followed = |shown: ManagedRow, login: Option<&ModelLogin>| match login {
        Some(login) => signing_in(shown, snapshot, login),
        None => shown,
    };
    let computer = account
        .on_this_computer
        .or(here.map(|_| ModelProviderAvailability::SignedOut))
        .map(|state| followed(computer_row(snapshot, account, state), here));
    let machine = account
        .vm_sign_ins
        .or(there.map(|_| 0))
        .map(|count| followed(machine_row(snapshot, account, count), there));
    computer.into_iter().chain(machine)
}

pub fn model_provider_rows(
    snapshot: &ModelProviderSnapshot,
    logins: &[ModelLogin],
) -> Result<Vec<ManagedRow>> {
    let mut accounts = Vec::new();
    let mut listed = 0;
    for (index, account) in snapshot.accounts.iter().enumerate() {
        if joining(logins, account) {
            continue;
        }
        listed += 1;
        let login = logins.iter().find(|login| login.account_id == account.id);
        accounts.push(account_row(snapshot, account, index, login)?);
        accounts.extend(sign_in_rows(snapshot, account, login));
    }
    let tiles = TILES.iter().map(|tile| tile_row(snapshot, logins, tile));
    Ok(std::iter::once(capacity_row(snapshot, listed))
        .chain(accounts)
        .chain(tiles)
        .chain([key_row()])
        .collect())
}

fn availability_label(account: &ModelProviderAccount) -> ::texts::Text {
    match account.availability {
        ModelProviderAvailability::SignedOut if account.paid_by_key() => copy::MODEL_KEY_NOT_STORED,
        ModelProviderAvailability::ExperimentalOff => copy::MODEL_EXPERIMENTAL_OFF,
        ModelProviderAvailability::Ready => copy::MODEL_READY,
        ModelProviderAvailability::SignedIn => copy::MODEL_SIGNED_IN,
        ModelProviderAvailability::SignedOut => copy::MODEL_SIGNED_OUT,
        ModelProviderAvailability::Unreachable => copy::MODEL_UNREACHABLE,
        ModelProviderAvailability::Unavailable => copy::MODEL_UNAVAILABLE,
        ModelProviderAvailability::Checking => copy::MODEL_CHECKING,
    }
}

pub fn layer_rows(layers: &[UserLayerStatus]) -> Vec<ManagedRow> {
    layers
        .iter()
        .map(|layer| {
            let state = match (layer.corrupt, layer.incompatible, layer.active) {
                (true, _, _) => (copy::LAYER_CORRUPT.as_str(), BadgeTone::Danger),
                (_, true, _) => (copy::LAYER_INCOMPATIBLE.as_str(), BadgeTone::Warning),
                (_, _, true) => (copy::LAYER_ACTIVE.as_str(), BadgeTone::Success),
                _ => (copy::LAYER_INACTIVE.as_str(), BadgeTone::Neutral),
            };
            let activate = action(
                copy::ACTION_ACTIVATE.as_str(),
                ManagedCommand::ActivateLayer(layer.name.clone()),
            );
            let remove = action(
                copy::ACTION_REMOVE.as_str(),
                ManagedCommand::RemoveLayer(layer.name.clone()),
            );
            let actions = if layer.active || layer.corrupt || layer.incompatible {
                vec![remove]
            } else {
                vec![activate, remove]
            };
            let hint = copy::layer_hint(
                layer.sha256.as_deref(),
                layer.bytes,
                layer.nixpkgs_revision.as_deref(),
            );
            let detail = match layer.unverified {
                true => copy::LAYER_UNVERIFIED.to_owned(),
                false => layer.bytes.map(copy::layer_size).into_iter().collect(),
            };
            ManagedRow {
                hint,
                badge: Some(state),
                ..row(&layer.name, &layer.name, detail, actions, &copy::ABOUT_ROW_LAYER)
            }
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
        (copy::ABOUT_NAME, name.to_owned(), &copy::ABOUT_ROW_PROGRAM_NAME),
        (copy::ABOUT_VERSION, version.to_owned(), &copy::ABOUT_ROW_PROGRAM_VERSION),
        (
            copy::ABOUT_DATA_DIRECTORY,
            copy::home_relative(data_dir),
            &copy::ABOUT_ROW_DATA_DIRECTORY,
        ),
        (
            copy::ABOUT_SETTINGS_FILE,
            copy::home_relative(settings_file),
            &copy::ABOUT_ROW_SETTINGS_FILE,
        ),
        (copy::ABOUT_SCHEMA, identity.schema_version.to_string(), &copy::ABOUT_ROW_SCHEMA),
        (copy::STORAGE_FILE, identity.file_name.clone(), &copy::ABOUT_ROW_CACHE_FILE),
        (
            copy::STORAGE_GRAPH_ROWS,
            identity.commit_graph_cache_rows.to_string(),
            &copy::ABOUT_ROW_CACHED_GRAPH,
        ),
        (
            copy::STORAGE_VIEW_ROWS,
            identity.worktree_view_state_rows.to_string(),
            &copy::ABOUT_ROW_CACHED_VIEWS,
        ),
        (
            copy::STORAGE_SETTINGS_ROWS,
            identity.app_settings_rows.to_string(),
            &copy::ABOUT_ROW_CACHED_SETTINGS,
        ),
        (
            copy::STORAGE_SESSION_ROWS,
            identity.workspace_session_rows.to_string(),
            &copy::ABOUT_ROW_CACHED_SESSIONS,
        ),
    ]
    .into_iter()
    .map(|(title, detail, about)| row(title, title, detail, Vec::new(), about))
    .collect();
    rows.push(row(
        element_ids::STORAGE_REFRESH_ID,
        copy::STORAGE_REFRESH_TITLE,
        String::new(),
        vec![action(copy::STORAGE_REFRESH, ManagedCommand::RefreshStorage)],
        &copy::ABOUT_ROW_STORAGE_REFRESH,
    ));
    rows
}

fn guest_layer_state(layer: &GuestLayerStatus, hashed: bool) -> (&'static str, BadgeTone) {
    match (layer.corrupt, layer.fetching, layer.installed) {
        (true, _, _) => (copy::GUEST_LAYER_UPDATE_NEEDED.as_str(), BadgeTone::Warning),
        (_, true, _) => (copy::GUEST_LAYER_FETCHING.as_str(), BadgeTone::Info),
        (_, _, true) if hashed => (copy::GUEST_LAYER_INSTALLED.as_str(), BadgeTone::Success),
        (_, _, true) => (copy::GUEST_LAYER_CHECKING.as_str(), BadgeTone::Info),
        _ => (copy::GUEST_LAYER_ABSENT.as_str(), BadgeTone::Neutral),
    }
}

fn guest_layer_row(label: &str, layer: &GuestLayerStatus, hashed: bool) -> ManagedRow {
    let fetch = |label| action(label, ManagedCommand::FetchGuestLayer(layer.name.clone()));
    let remove =
        || action(copy::ACTION_REMOVE, ManagedCommand::RemoveGuestLayer(layer.name.clone()));
    let actions = match (layer.corrupt, layer.installed) {
        (true, _) => vec![fetch(copy::GUEST_LAYER_UPDATE), remove()],
        (false, true) => vec![remove()],
        (false, false) => vec![fetch(copy::GUEST_LAYER_FETCH)],
    };
    let detail = copy::guest_layer_detail(
        layer.version.as_deref(),
        layer.shipped_bytes,
        (layer.installed_bytes, layer.partial_bytes),
        &layer.pinned_digest,
    );
    ManagedRow {
        badge: Some(guest_layer_state(layer, hashed)),
        hint: (!layer.pinned_digest.is_empty()).then(|| layer.pinned_digest.clone()),
        ..row(&layer.name, label, detail, actions, &copy::ABOUT_ROW_GUEST_LAYER)
    }
}

pub fn guest_layer_rows(layers: &[GuestLayerStatus], hashed: bool) -> Result<Vec<ManagedRow>> {
    let mut rows = copy::GUEST_LAYER_LABELS
        .iter()
        .map(|(name, label)| match layers.iter().find(|layer| layer.name == *name) {
            Some(layer) => Ok(guest_layer_row(label.as_str(), layer, hashed)),
            None => {
                Err(Error::Validation { reason: copy::labelled(copy::GUEST_LAYER_MISSING, name) })
            }
        })
        .collect::<Result<Vec<_>>>()?;
    rows.push(row(
        element_ids::GUEST_LAYER_ALL_ID,
        copy::GUEST_LAYER_ALL_TITLE,
        String::new(),
        vec![
            action(copy::LAYER_REFRESH, ManagedCommand::RefreshGuestLayers),
            action(copy::GUEST_LAYER_PRUNE, ManagedCommand::PruneGuestLayers),
            action(copy::GUEST_LAYER_REMOVE_ALL, ManagedCommand::RemoveAllGuestLayers),
        ],
        &copy::ABOUT_ROW_GUEST_ALL,
    ));
    Ok(rows)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliGate {
    pub enabled: bool,
    pub status: Option<&'static str>,
}

pub fn cli_gate(
    id: Option<SettingId>,
    option: SettingChoice,
    status: Option<&AgentSettingsStatus>,
) -> CliGate {
    if !id.is_some_and(|id| AGENT_CLI_KEYS.contains(&id)) {
        return CliGate { enabled: true, status: None };
    }
    let installed = match (option, status) {
        (SettingChoice::Codex, Some(status)) => status.codex_installed,
        (SettingChoice::ClaudeCode, Some(status)) => status.claude_code_installed,
        _ => return CliGate { enabled: false, status: None },
    };
    let guest =
        status.is_some_and(|status| status.effective_backend == Some(IsolationClass::MicroVm));
    let label = match (installed, guest) {
        (Some(true), _) => None,
        (Some(false), true) => Some(copy::AGENT_CLI_GUEST_MISSING),
        (Some(false), false) => Some(copy::AGENT_CLI_MISSING),
        (None, _) => Some(copy::AGENT_CLI_UNKNOWN),
    };
    CliGate { enabled: installed != Some(false), status: label.map(|text| text.as_str()) }
}

pub fn snapshot_usage_rows(usage: &PullRequestSnapshotUsage) -> Vec<ManagedRow> {
    vec![ManagedRow {
        hint: Some(copy::snapshot_usage_split(usage)),
        ..row(
            element_ids::SNAPSHOT_USAGE_ID,
            copy::SNAPSHOT_USAGE_TITLE,
            copy::snapshot_usage_total(usage),
            Vec::new(),
            &copy::ABOUT_ROW_SNAPSHOT_USAGE,
        )
    }]
}

pub fn agent_status_loading_rows() -> Vec<ManagedRow> {
    [
        (element_ids::AGENT_BACKEND_ID, copy::AGENT_BACKEND_TITLE, &copy::ABOUT_ROW_AGENT_BACKEND),
        (element_ids::AGENT_MCP_ID, copy::AGENT_MCP_TITLE, &copy::ABOUT_ROW_AGENT_MCP),
    ]
    .map(|(id, title, about)| {
        row(id, title, copy::JOB_LOADING_AGENT_STATUS.to_owned(), Vec::new(), about)
    })
    .into()
}

pub fn agent_status_rows(status: &AgentSettingsStatus) -> Vec<ManagedRow> {
    let endpoint = match (status.mcp_endpoint_enabled, &status.mcp_endpoint_address) {
        (true, Some(address)) => address.clone(),
        (true, None) => copy::AGENT_MCP_AVAILABLE.to_owned(),
        (false, _) => copy::AGENT_MCP_UNAVAILABLE.to_owned(),
    };
    let missing = status.fallback_reason.and_then(copy::micro_vm_missing);
    vec![
        ManagedRow {
            hint: status
                .fallback_reason
                .filter(|_| missing.is_none())
                .map(texts::errors::shown_reason),
            ..row(
                element_ids::AGENT_BACKEND_ID,
                copy::AGENT_BACKEND_TITLE.as_str(),
                match (missing, status.fallback_reason) {
                    (Some((state, _)), _) => state,
                    (None, Some(_)) => copy::AGENT_BACKEND_DIRECT.as_str(),
                    (None, None) => copy::agent_backend_detail(status.effective_backend).as_str(),
                },
                Vec::new(),
                match missing {
                    Some((_, about)) => about,
                    None => &copy::ABOUT_ROW_AGENT_BACKEND,
                },
            )
        },
        row(
            element_ids::AGENT_MCP_ID,
            copy::AGENT_MCP_TITLE.as_str(),
            endpoint,
            Vec::new(),
            &copy::ABOUT_ROW_AGENT_MCP,
        ),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryState {
    Off,
    Checking,
    Answered(Availability),
}

pub fn delivery_rows(state: DeliveryState) -> Vec<ManagedRow> {
    let detail = match state {
        DeliveryState::Off => copy::NOTIFICATION_DELIVERY_OFF.as_str(),
        DeliveryState::Checking => copy::NOTIFICATION_DELIVERY_CHECKING.as_str(),
        DeliveryState::Answered(Ok(())) => copy::NOTIFICATION_DELIVERY_READY.as_str(),
        DeliveryState::Answered(Err(reason)) => copy::notification_rejection(reason),
    };
    vec![row(
        element_ids::NOTIFICATION_DELIVERY_ID,
        copy::NOTIFICATION_DELIVERY_TITLE,
        detail.to_owned(),
        Vec::new(),
        match state {
            DeliveryState::Answered(Err(reason)) => copy::delivery_about(reason),
            _ => &copy::ABOUT_ROW_DELIVERY,
        },
    )]
}
