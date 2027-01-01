use super::RepositoryKind;
use crate::symbols;
use std::path::PathBuf;

use shared_types::AgentRunId;
use std::rc::Rc;
use workspace_runtime::agent_runs::KeptRow;

use gitvane_core::issue_references::{
    IssueReferenceKind, ReferenceBinding, parse_issue_references,
};
use gitvane_core::remote_integrations::{
    RemoteIntegration, RemoteIntegrationStatus, remote_integrations,
};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderAccount, ProviderKind, ProviderRepository};
use shared_types::repository_settings::{RepositorySettings, RepositorySettingsOperation};
use shared_types::{
    RemoteEntry, RepositoryAgentChoice, RepositoryTrackerBinding, TrackerConnection,
    TrackerProjectLookupFailure, TrackerSource,
};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};
use workspace_runtime::tool_permissions::{AgentToolSettings, ToolGroup, ToolPermission};

use crate::copy;

use super::issues::lookup_failure_detail;
use super::managed::tracker_detail;
use super::times::grant_time_label;
use super::{
    CardTarget, ManagementConfirmation, RepositoryRulesModel, ReviewSettingsAction,
    ReviewSettingsForm, RulesAction, is_browsable,
};

const ISSUE_PATH: &str = "issues";
const COMMIT_PATH: &str = "commit";
const GITLAB_SEPARATOR: &str = "-/";
const YOUTRACK_ISSUE_PATH: &str = "/issue/";
const JIRA_ISSUE_PATH: &str = "/browse/";
const MIN_COMMIT_PREFIX: usize = 7;
const MAX_COMMIT_OID: usize = 64;

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RepositorySettingsTab {
        General => (
            copy::REPO_SETTINGS_TAB_GENERAL.as_str(),
            copy::REPO_SETTINGS_GROUP_OVERVIEW.as_str(),
            "general",
        ),
        Integrations => (
            copy::REPO_SETTINGS_TAB_INTEGRATIONS.as_str(),
            copy::REPO_SETTINGS_GROUP_REMOTES.as_str(),
            "integrations",
        ),
        Rules => (
            copy::REPO_SETTINGS_TAB_RULES.as_str(),
            copy::REPO_SETTINGS_TAB_RULES.as_str(),
            "rules",
        ),
        Access => (
            copy::REPO_SETTINGS_TAB_ACCESS.as_str(),
            copy::REPO_SETTINGS_GROUP_GRANTS.as_str(),
            "access",
        ),
        Agents => (
            copy::REPO_SETTINGS_TAB_AGENTS.as_str(),
            copy::REPO_SETTINGS_GROUP_AGENTS.as_str(),
            "agents",
        ),
    }
    label: &'static str = 0;
    group_title: &'static str = 1;
    slug: &'static str = 2;
}

impl RepositorySettingsTab {
    pub const ALL: [Self; 5] =
        [Self::General, Self::Integrations, Self::Rules, Self::Access, Self::Agents];

    pub fn offered(kind: RepositoryKind) -> &'static [Self] {
        match kind.history_only() {
            true => &[Self::General],
            false => &Self::ALL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositorySettingsAction {
    Select(RepositorySettingsTab),
    Rules(RulesAction),
    Close,
    Authorize,
    ToggleStructuralMerge,
    RevokeGrant(String),
    ConfirmRevoke,
    CancelRevoke,
    ConnectRemote(String),
    DisconnectRemote(String),
    RemoveTracker(String),
    EditTracker(String),
    ChooseProjects(String),
    SetAgentChoice(RepositoryAgentChoice),
    OpenAgentsDocs,
    Reviews(ReviewSettingsAction),
    SetToolPermission(ToolGroup, ToolPermission),
    ForgetLfsAddress,
    SetAgentNotes(bool),
    SetProviderWeb(bool),
    OpenKept(PathBuf),
    DiscardKept(AgentRunId),
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RevokeRefusal {
        OpenRepository => (copy::REPO_SETTINGS_REVOKE_OPEN_REPOSITORY.as_str(),),
        Stale => (copy::REPO_SETTINGS_REVOKE_STALE.as_str(),),
    }
    line: &'static str = 0;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositorySettingsRow {
    pub about: &'static copy::About,
    pub label: String,
    pub detail: String,
    pub actions: Vec<(RepositorySettingsAction, &'static str)>,
    pub toggled: Option<bool>,
}

impl RepositorySettingsRow {
    fn plain(about: &'static copy::About, label: &str, detail: impl Into<String>) -> Self {
        let (label, detail) = (label.to_owned(), detail.into());
        Self { about, label, detail, actions: Vec::new(), toggled: None }
    }

    fn toggle(
        about: &'static copy::About,
        label: &str,
        detail: &str,
        enabled: bool,
        action: RepositorySettingsAction,
    ) -> Self {
        let verb = if enabled { copy::ACTION_DISABLE } else { copy::ACTION_ENABLE };
        Self {
            about,
            label: label.to_owned(),
            detail: detail.to_owned(),
            actions: vec![(action, verb.as_str())],
            toggled: Some(enabled),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryGrantRow {
    pub identity: String,
    pub path: String,
    pub granted: String,
    pub active: bool,
    pub identity_changed: bool,
    pub common: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFolder {
    pub path: String,
    pub common: Option<PathBuf>,
}

impl RepositoryGrantRow {
    pub fn holds(&self, folder: &OpenFolder) -> bool {
        self.path == folder.path
            || folder
                .common
                .as_deref()
                .zip(self.common.as_deref())
                .is_some_and(|(folder, grant)| folder.starts_with(grant))
    }
}

fn covering(grants: &[RepositoryGrantRow], folder: &OpenFolder) -> Rc<[RepositoryGrantRow]> {
    grants
        .iter()
        .filter(|grant| grant.holds(folder))
        .max_by_key(|grant| {
            let depth = grant.common.as_ref().map(|common| common.as_os_str().len());
            (grant.path == folder.path, depth)
        })
        .cloned()
        .into_iter()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryAccessBody {
    pub authorizing: bool,
    pub grants: Option<Rc<[RepositoryGrantRow]>>,
    pub open: Rc<[OpenFolder]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAccessSettingsBody {
    pub current: Option<RepositoryAgentChoice>,
    pub loaded: bool,
    pub active_runs: usize,
    pub tools: Option<AgentToolSettings>,
    pub tools_saving: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositorySettingsBody {
    Notice(&'static str, &'static copy::About),
    Rows(Vec<RepositorySettingsRow>),
    Access(RepositoryAccessBody),
    AgentAccess(AgentAccessSettingsBody),
}

impl RepositorySettingsBody {
    pub fn row_count(&self) -> usize {
        match self {
            Self::Rows(rows) => rows.len(),
            Self::Notice(..) | Self::Access(_) | Self::AgentAccess(_) => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryHead<'a> {
    Branch(&'a str),
    Detached,
}

impl<'a> RepositoryHead<'a> {
    fn label(self) -> &'a str {
        match self {
            Self::Branch(name) => name,
            Self::Detached => copy::DETACHED_HEAD.as_str(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RepositorySettingsContext<'a> {
    pub kind: RepositoryKind,
    pub path: &'a str,
    pub remote: bool,
    pub head: RepositoryHead<'a>,
    pub remotes: &'a [RemoteEntry],
}

#[derive(Default)]
pub struct DetectedTrackerBindings {
    pub detected: Vec<RepositoryTrackerBinding>,
    pub lookup_failures: Vec<TrackerProjectLookupFailure>,
}

struct LinkedRepository {
    full_path: Rc<str>,
    web_url: String,
    kind: ProviderKind,
}

#[derive(Default)]
pub struct RepositorySettingsModel {
    tab: Option<RepositorySettingsTab>,
    settings: Option<RepositorySettings>,
    accounts: Option<Vec<ProviderAccount>>,
    trackers: Vec<TrackerConnection>,
    bindings: Vec<RepositoryTrackerBinding>,
    issue_prefixes: Rc<[String]>,
    lookup_report: Option<String>,
    provider: Option<LinkedRepository>,
    grants: Option<Rc<[RepositoryGrantRow]>>,
    open: Rc<[OpenFolder]>,
    unreadable: usize,
    reported_unreadable: usize,
    reported_identity_changes: Vec<String>,
    pending_change: Option<PendingChange>,
    authorizing: bool,
    unavailable: bool,
    agent_choice: Option<RepositoryAgentChoice>,
    agent_choice_remote: bool,
    agent_choice_loaded: bool,
    active_agent_runs: usize,
    working_agent_runs: usize,
    pub reviews: ReviewSettingsForm,
    pub rules: RepositoryRulesModel,
    pub kept: Option<(i64, Vec<KeptRow>)>,
    tool_permissions: Option<AgentToolSettings>,
    tool_permissions_saving: bool,
    tool_permissions_revision: u64,
    lfs_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingChange {
    DiscardKept(AgentRunId),
    Revoke(String),
    Disconnect(String),
    RemoveTracker(String),
    StopActiveAgentRuns,
    AllowOnThisComputer,
    CheckOwnReviews,
}

fn integration_line(status: &RemoteIntegrationStatus) -> String {
    match status {
        RemoteIntegrationStatus::Unknown => copy::REPO_SETTINGS_PROVIDER_UNKNOWN.to_owned(),
        RemoteIntegrationStatus::Unchecked(kind) => copy::provider_label(*kind).to_owned(),
        RemoteIntegrationStatus::NotConnected(kind) => {
            [copy::provider_label(*kind).as_str(), copy::REPO_SETTINGS_NOT_CONNECTED.as_str()]
                .join(symbols::DETAIL_SEPARATOR)
        }
        RemoteIntegrationStatus::Connected { kind, logins } => {
            let connected = format!(
                "{} {}",
                copy::REPO_SETTINGS_CONNECTED_AS,
                logins.join(symbols::LIST_SEPARATOR)
            );
            [copy::provider_label(*kind).as_str(), &connected].join(symbols::DETAIL_SEPARATOR)
        }
    }
}

fn state_text(enabled: bool) -> ::texts::Text {
    if enabled { copy::EFFECT_ENABLED } else { copy::EFFECT_DISABLED }
}

fn agent_choice_rank(choice: RepositoryAgentChoice) -> u8 {
    match choice {
        RepositoryAgentChoice::OnThisComputer => 0,
        RepositoryAgentChoice::InMicroVm => 1,
        RepositoryAgentChoice::NotAllowed => 2,
    }
}

fn is_stricter_agent_choice(previous: RepositoryAgentChoice, next: RepositoryAgentChoice) -> bool {
    agent_choice_rank(next) > agent_choice_rank(previous)
}

fn grant_entry(grant: &RepositoryGrantView) -> Result<RepositoryGrantRow> {
    let granted = grant_time_label(grant.granted_at_unix_seconds, &grant.canonical_path)?;
    Ok(RepositoryGrantRow {
        identity: grant.identity.clone(),
        path: grant.canonical_path.clone(),
        granted: format!("{}: {}", copy::REPO_SETTINGS_GRANT_GRANTED, granted),
        active: grant.active,
        identity_changed: grant.identity_changed,
        common: None,
    })
}

impl RepositorySettingsModel {
    pub fn tab(&self) -> Option<RepositorySettingsTab> {
        self.tab
    }

    pub fn open(&mut self, tab: RepositorySettingsTab) {
        self.tab = Some(tab);
        self.pending_change = None;
    }

    pub fn close(&mut self) {
        self.tab = None;
        self.pending_change = None;
    }

    pub fn set_authorizing(&mut self, authorizing: bool) {
        self.authorizing = authorizing;
    }

    pub fn mark_unavailable(&mut self) {
        self.unavailable = true;
    }

    pub fn set_settings(&mut self, settings: RepositorySettings) {
        self.settings = Some(settings);
    }

    pub fn set_lfs_address(&mut self, address: Option<String>) {
        self.lfs_address = address;
    }

    pub fn lfs_address_row(&self) -> Option<RepositorySettingsRow> {
        self.lfs_address.as_ref().map(|address| RepositorySettingsRow {
            about: &copy::ABOUT_REPOSITORY_LFS_ADDRESS,
            label: copy::REPO_SETTINGS_LFS_ADDRESS.to_owned(),
            detail: address.clone(),
            actions: vec![(
                RepositorySettingsAction::ForgetLfsAddress,
                copy::REPO_SETTINGS_LFS_FORGET.as_str(),
            )],
            toggled: None,
        })
    }

    pub fn accounts(&self) -> Option<&[ProviderAccount]> {
        self.accounts.as_deref()
    }

    pub fn set_accounts(&mut self, accounts: Vec<ProviderAccount>) {
        self.accounts = Some(accounts);
    }

    pub fn set_trackers(&mut self, trackers: Vec<TrackerConnection>) {
        self.trackers = trackers;
    }

    pub fn set_bindings(&mut self, bindings: Vec<RepositoryTrackerBinding>) {
        let mut prefixes = self.issue_prefixes.to_vec();
        for prefix in bindings.iter().flat_map(|binding| &binding.prefixes) {
            if !prefixes.contains(prefix) {
                prefixes.push(prefix.clone());
            }
        }
        self.issue_prefixes = prefixes.into();
        self.bindings = bindings;
    }

    pub fn set_detected(&mut self, loaded: DetectedTrackerBindings) {
        self.issue_prefixes =
            loaded.detected.iter().flat_map(|binding| binding.prefixes.iter().cloned()).collect();
        self.lookup_report = lookup_failure_detail(&loaded.lookup_failures);
    }

    pub fn take_lookup_report(&mut self) -> Option<String> {
        self.lookup_report.take()
    }

    pub fn provider_linked(&self) -> bool {
        self.provider.is_some()
    }

    pub fn set_provider(&mut self, linked: Option<(ProviderRepository, ProviderKind)>) {
        self.provider = linked.map(|(repository, kind)| LinkedRepository {
            full_path: repository.full_path.into(),
            web_url: repository.web_url,
            kind,
        });
    }

    pub fn shared_issue_binding(&self) -> (Rc<[String]>, Option<Rc<str>>) {
        let path = self.provider.as_ref().map(|provider| Rc::clone(&provider.full_path));
        (Rc::clone(&self.issue_prefixes), path)
    }

    pub fn issue_binding(&self) -> ReferenceBinding<'_> {
        ReferenceBinding {
            prefixes: &self.issue_prefixes,
            provider_path: self.provider.as_ref().map(|provider| &*provider.full_path),
        }
    }

    pub fn binding(&self, connection_id: &str) -> Option<&RepositoryTrackerBinding> {
        self.bindings.iter().find(|binding| binding.connection_id == connection_id)
    }

    pub fn markdown_link_target(&self, url: &str) -> Option<CardTarget> {
        self.provider
            .as_ref()
            .and_then(|provider| provider_link(url, provider))
            .or_else(|| self.trackers.iter().find_map(|tracker| tracker_link(url, tracker)))
    }

    pub fn tracker(&self, connection_id: &str) -> Option<&TrackerConnection> {
        self.trackers.iter().find(|tracker| tracker.connection_id == connection_id)
    }

    pub fn disconnect_targets(&self, remotes: &[RemoteEntry], remote: &str) -> Result<Vec<String>> {
        let not_connected = || Error::Validation { reason: copy::remote_not_connected(remote) };
        let integration = self
            .integrations(remotes)?
            .into_iter()
            .find(|integration| integration.name == remote)
            .ok_or_else(not_connected)?;
        let RemoteIntegrationStatus::Connected { kind, logins } = integration.status else {
            return Err(not_connected());
        };
        let targets: Vec<String> = self
            .accounts
            .iter()
            .flatten()
            .filter(|account| account.kind == kind && logins.contains(&account.login))
            .map(|account| account.connection_id.clone())
            .collect();
        if targets.is_empty() {
            return Err(not_connected());
        }
        Ok(targets)
    }

    pub fn connect_kind(
        &self,
        remotes: &[RemoteEntry],
        remote: &str,
    ) -> Result<Option<ProviderKind>> {
        Ok(self.integrations(remotes)?.into_iter().find_map(|integration| {
            match (integration.name == remote, integration.status) {
                (true, RemoteIntegrationStatus::NotConnected(kind)) => Some(kind),
                _ => None,
            }
        }))
    }

    pub fn agent_choice(&self) -> Option<RepositoryAgentChoice> {
        self.agent_choice
    }

    pub fn agent_choice_remote(&self) -> bool {
        self.agent_choice_remote
    }

    pub fn set_agent_choice_loaded(&mut self, choice: Option<RepositoryAgentChoice>) {
        self.agent_choice_remote = false;
        self.agent_choice_loaded = true;
        self.agent_choice = choice;
    }

    pub fn mark_agent_choice_remote(&mut self) {
        self.agent_choice_remote = true;
        self.agent_choice_loaded = true;
        self.agent_choice = None;
    }

    pub fn tool_permissions_revision(&self) -> u64 {
        self.tool_permissions_revision
    }

    pub fn load_tool_permissions(&mut self, revision: u64, permissions: AgentToolSettings) {
        if !self.tool_permissions_saving && self.tool_permissions_revision == revision {
            self.tool_permissions = Some(permissions);
        }
    }

    pub fn begin_tool_permission_save(&mut self) -> bool {
        if self.tool_permissions_saving {
            return false;
        }
        self.tool_permissions_saving = true;
        true
    }

    pub fn finish_tool_permission_save(&mut self, permissions: Option<AgentToolSettings>) {
        self.tool_permissions_saving = false;
        self.tool_permissions_revision += 1;
        if permissions.is_some() {
            self.tool_permissions = permissions;
        }
    }

    pub fn set_active_agent_runs(&mut self, count: usize) {
        self.active_agent_runs = count;
        self.working_agent_runs = count;
    }

    pub fn set_agent_run_counts(&mut self, stoppable: usize, working: usize) {
        self.active_agent_runs = stoppable;
        self.working_agent_runs = working;
    }

    pub fn set_agent_choice(&mut self, choice: RepositoryAgentChoice) {
        let previous = self.agent_choice;
        self.agent_choice = Some(choice);
        if self.active_agent_runs > 0
            && previous.is_some_and(|previous| is_stricter_agent_choice(previous, choice))
        {
            self.pending_change = Some(PendingChange::StopActiveAgentRuns);
        }
    }

    pub fn set_grants(&mut self, grants: RepositoryGrantList) -> Result<()> {
        let entries = grants.grants.iter().map(grant_entry).collect::<Result<Vec<_>>>()?;
        self.pending_change = None;
        self.grants = Some(entries.into());
        self.unreadable = grants.unreadable_count;
        Ok(())
    }

    pub fn locate(&mut self, open: &[PathBuf], mut common: impl FnMut(&str) -> Option<PathBuf>) {
        self.grants = self.grants.take().map(|rows| {
            rows.iter()
                .map(|row| RepositoryGrantRow { common: common(&row.path), ..row.clone() })
                .collect()
        });
        self.open = open
            .iter()
            .map(|path| {
                let path = path.display().to_string();
                OpenFolder { common: common(&path), path }
            })
            .collect();
    }

    pub fn take_unreadable_report(&mut self) -> Option<usize> {
        if self.unreadable == self.reported_unreadable {
            return None;
        }
        self.reported_unreadable = self.unreadable;
        (self.unreadable > 0).then_some(self.unreadable)
    }

    pub fn take_identity_change_report(&mut self) -> Option<Vec<String>> {
        let changed: Vec<String> = self
            .grants
            .iter()
            .flat_map(|rows| rows.iter())
            .filter(|row| row.identity_changed)
            .map(|row| row.path.clone())
            .collect();
        if changed == self.reported_identity_changes {
            return None;
        }
        self.reported_identity_changes = changed.clone();
        (!changed.is_empty()).then_some(changed)
    }

    pub fn toggle_operation(
        &self,
        action: RepositorySettingsAction,
    ) -> Option<RepositorySettingsOperation> {
        let settings = self.settings?;
        (action == RepositorySettingsAction::ToggleStructuralMerge).then(|| {
            RepositorySettingsOperation::SetStructuralMergeEnabled(!settings.structural_merge())
        })
    }

    fn grant(&self, identity: &str) -> Option<&RepositoryGrantRow> {
        self.grants.as_ref()?.iter().find(|entry| entry.identity == identity)
    }

    pub fn request_revoke(
        &mut self,
        identity: &str,
        open: &[OpenFolder],
    ) -> std::result::Result<(), RevokeRefusal> {
        let entry = self.grant(identity).ok_or(RevokeRefusal::Stale)?;
        if open.iter().any(|folder| entry.holds(folder)) {
            return Err(RevokeRefusal::OpenRepository);
        }
        self.pending_change = Some(PendingChange::Revoke(identity.to_owned()));
        Ok(())
    }

    pub fn request_disconnect(&mut self, remote: &str) {
        self.pending_change = Some(PendingChange::Disconnect(remote.to_owned()));
    }

    pub fn request_tracker_removal(&mut self, connection_id: &str) {
        self.pending_change = Some(PendingChange::RemoveTracker(connection_id.to_owned()));
    }

    fn kept_row(&self, run_id: AgentRunId) -> Option<&KeptRow> {
        self.kept.as_ref()?.1.iter().find(|row| row.run_id == run_id)
    }

    pub fn request_discard(&mut self, run_id: AgentRunId) {
        if self.kept_row(run_id).is_some() {
            self.pending_change = Some(PendingChange::DiscardKept(run_id));
        }
    }

    pub fn ask_before_switching_on(&mut self, action: &RepositorySettingsAction) -> bool {
        let change = match action {
            RepositorySettingsAction::SetAgentChoice(RepositoryAgentChoice::OnThisComputer)
                if self.agent_choice != Some(RepositoryAgentChoice::OnThisComputer) =>
            {
                PendingChange::AllowOnThisComputer
            }
            RepositorySettingsAction::Reviews(ReviewSettingsAction::CheckOwn(true)) => {
                PendingChange::CheckOwnReviews
            }
            _ => return false,
        };
        self.pending_change = Some(change);
        true
    }

    pub fn cancel_revoke(&mut self) {
        self.pending_change = None;
    }

    pub fn confirm_revoke(&mut self) -> Result<Option<PendingChange>> {
        let Some(change) = self.pending_change.take() else {
            return Ok(None);
        };
        let present = match &change {
            PendingChange::Revoke(identity) => self.grant(identity).is_some(),
            PendingChange::Disconnect(_) => true,
            PendingChange::DiscardKept(run_id) => self.kept_row(*run_id).is_some(),
            PendingChange::RemoveTracker(id) => self.tracker(id).is_some(),
            PendingChange::StopActiveAgentRuns => self.active_agent_runs > 0,
            PendingChange::AllowOnThisComputer => true,
            PendingChange::CheckOwnReviews => self.reviews.load().is_some(),
        };
        if present {
            Ok(Some(change))
        } else {
            Err(Error::Validation { reason: copy::REPO_SETTINGS_TARGET_VANISHED.to_owned() })
        }
    }

    pub fn confirmation(&self) -> Option<ManagementConfirmation> {
        match self.pending_change.as_ref()? {
            PendingChange::Revoke(identity) => Some(ManagementConfirmation {
                title: copy::REPO_SETTINGS_REVOKE_TITLE.as_str(),
                warning: copy::REPO_SETTINGS_REVOKE_WARNING.as_str(),
                confirm: copy::ACTION_REVOKE.as_str(),
                subject: self.grant(identity)?.path.clone(),
            }),
            PendingChange::Disconnect(remote) => Some(ManagementConfirmation {
                title: copy::REPO_SETTINGS_DISCONNECT_TITLE.as_str(),
                warning: copy::REPO_SETTINGS_DISCONNECT_WARNING.as_str(),
                confirm: copy::ACTION_DISCONNECT.as_str(),
                subject: remote.clone(),
            }),
            PendingChange::RemoveTracker(id) => {
                Some(ManagementConfirmation::remove_tracker(self.tracker(id)?.label.clone()))
            }
            PendingChange::DiscardKept(run_id) => Some(ManagementConfirmation {
                title: copy::KEPT_DISCARD_TITLE.as_str(),
                warning: copy::KEPT_DISCARD_WARNING.as_str(),
                confirm: copy::KEPT_DISCARD.as_str(),
                subject: self.kept_row(*run_id)?.path.display().to_string(),
            }),
            PendingChange::StopActiveAgentRuns => {
                Some(ManagementConfirmation::stop_active_agent_runs(self.active_agent_runs))
            }
            PendingChange::AllowOnThisComputer => {
                Some(ManagementConfirmation::agents_on_this_computer())
            }
            PendingChange::CheckOwnReviews => self.reviews.own_check_question(),
        }
    }

    pub fn integrations(&self, remotes: &[RemoteEntry]) -> Result<Vec<RemoteIntegration>> {
        remote_integrations(remotes, self.accounts.as_deref())
    }

    pub fn body(
        &self,
        context: RepositorySettingsContext<'_>,
    ) -> Result<Option<RepositorySettingsBody>> {
        let Some(tab) = self.tab else {
            return Ok(None);
        };
        Ok(match tab {
            RepositorySettingsTab::General => self.general(context),
            RepositorySettingsTab::Integrations => Some(self.integrations_body(context.remotes)?),
            RepositorySettingsTab::Rules => None,
            RepositorySettingsTab::Access if context.remote => {
                Some(RepositorySettingsBody::Notice(
                    copy::REPO_SETTINGS_REMOTE_STATE.as_str(),
                    &copy::ABOUT_GROUP_REMOTE_NOTICE,
                ))
            }
            RepositorySettingsTab::Access => {
                Some(RepositorySettingsBody::Access(self.access_of(context.path)))
            }
            RepositorySettingsTab::Agents => Some(self.agent_access_body()),
        })
    }

    fn agent_access_body(&self) -> RepositorySettingsBody {
        if self.agent_choice_remote {
            return RepositorySettingsBody::Notice(
                copy::REPO_SETTINGS_REMOTE_STATE.as_str(),
                &copy::ABOUT_GROUP_REMOTE_AGENTS,
            );
        }
        RepositorySettingsBody::AgentAccess(AgentAccessSettingsBody {
            current: self.agent_choice,
            loaded: self.agent_choice_loaded,
            active_runs: self.working_agent_runs,
            tools: self.tool_permissions.clone(),
            tools_saving: self.tool_permissions_saving,
        })
    }

    fn general(&self, context: RepositorySettingsContext<'_>) -> Option<RepositorySettingsBody> {
        let path = RepositorySettingsRow::plain(
            &copy::ABOUT_REPOSITORY_PATH,
            copy::REPO_SETTINGS_PATH.as_str(),
            context.path,
        );
        if context.kind.history_only() {
            return Some(RepositorySettingsBody::Rows(vec![path]));
        }
        let Some(settings) = self.settings else {
            return self.unavailable_notice();
        };
        let remotes = if context.remotes.is_empty() {
            copy::REPO_SETTINGS_NO_REMOTES.to_owned()
        } else {
            context
                .remotes
                .iter()
                .map(|remote| remote.name.as_str())
                .collect::<Vec<_>>()
                .join(symbols::LIST_SEPARATOR)
        };
        let enabled = settings.structural_merge();
        Some(RepositorySettingsBody::Rows(vec![
            path,
            RepositorySettingsRow::plain(
                &copy::ABOUT_REPOSITORY_BRANCH,
                copy::REPO_SETTINGS_BRANCH.as_str(),
                context.head.label(),
            ),
            RepositorySettingsRow::plain(
                &copy::ABOUT_REPOSITORY_REMOTES,
                copy::REPO_SETTINGS_REMOTES.as_str(),
                remotes,
            ),
            RepositorySettingsRow::toggle(
                &copy::ABOUT_REPOSITORY_STRUCTURAL_MERGE,
                copy::REPO_SETTINGS_STRUCTURAL_MERGE.as_str(),
                state_text(enabled).as_str(),
                enabled,
                RepositorySettingsAction::ToggleStructuralMerge,
            ),
        ]))
    }

    pub fn tracker_rows(&self) -> Vec<RepositorySettingsRow> {
        self.trackers
            .iter()
            .map(|tracker| RepositorySettingsRow {
                about: &copy::ABOUT_REPOSITORY_TRACKER,
                label: tracker.label.clone(),
                detail: tracker_detail(tracker, self.binding(&tracker.connection_id)),
                actions: vec![
                    (
                        RepositorySettingsAction::ChooseProjects(tracker.connection_id.clone()),
                        copy::PROJECTS_CHOOSE.as_str(),
                    ),
                    (
                        RepositorySettingsAction::EditTracker(tracker.connection_id.clone()),
                        copy::REPO_SETTINGS_EDIT.as_str(),
                    ),
                    (
                        RepositorySettingsAction::EditTracker(tracker.connection_id.clone()),
                        copy::ACCOUNT_REPLACE_TOKEN_ACTION.as_str(),
                    ),
                    (
                        RepositorySettingsAction::RemoveTracker(tracker.connection_id.clone()),
                        copy::ACTION_DISCONNECT.as_str(),
                    ),
                ],
                toggled: None,
            })
            .collect()
    }

    fn integrations_body(&self, remotes: &[RemoteEntry]) -> Result<RepositorySettingsBody> {
        let remote_rows = self.integrations(remotes)?.into_iter().map(|integration| {
            let action = match &integration.status {
                RemoteIntegrationStatus::NotConnected(_) => Some((
                    RepositorySettingsAction::ConnectRemote(integration.name.clone()),
                    copy::REPO_SETTINGS_CONNECT.as_str(),
                )),
                RemoteIntegrationStatus::Connected { .. } => Some((
                    RepositorySettingsAction::DisconnectRemote(integration.name.clone()),
                    copy::ACTION_DISCONNECT.as_str(),
                )),
                RemoteIntegrationStatus::Unknown | RemoteIntegrationStatus::Unchecked(_) => None,
            };
            RepositorySettingsRow {
                about: &copy::ABOUT_REPOSITORY_REMOTE,
                label: integration.name.clone(),
                detail: integration_line(&integration.status),
                actions: action.into_iter().collect(),
                toggled: None,
            }
        });
        let rows: Vec<RepositorySettingsRow> = remote_rows.collect();
        if rows.is_empty() {
            return Ok(RepositorySettingsBody::Notice(
                copy::REPO_SETTINGS_NO_REMOTES.as_str(),
                &copy::ABOUT_GROUP_REMOTES,
            ));
        }
        Ok(RepositorySettingsBody::Rows(rows))
    }

    fn unavailable_notice(&self) -> Option<RepositorySettingsBody> {
        self.unavailable.then_some(RepositorySettingsBody::Notice(
            copy::REPO_SETTINGS_ENDPOINT_STATE.as_str(),
            &copy::ABOUT_GROUP_ENDPOINT,
        ))
    }

    pub fn access(&self) -> RepositoryAccessBody {
        RepositoryAccessBody {
            authorizing: self.authorizing,
            grants: self.grants.clone(),
            open: self.open.clone(),
        }
    }

    fn access_of(&self, path: &str) -> RepositoryAccessBody {
        let found = self.open.iter().find(|folder| folder.path == path);
        let common = found.and_then(|folder| folder.common.clone());
        let folder = OpenFolder { path: path.to_owned(), common };
        let grants = self.grants.as_ref().map(|grants| covering(grants, &folder));
        RepositoryAccessBody { grants, ..self.access() }
    }
}

fn provider_link(url: &str, provider: &LinkedRepository) -> Option<CardTarget> {
    if !is_browsable(url) || !is_browsable(&provider.web_url) {
        return None;
    }
    let path = url.split(['?', '#']).next()?;
    let tail = path.strip_prefix(provider.web_url.trim_end_matches('/'))?.strip_prefix('/')?;
    let tail = match provider.kind {
        ProviderKind::GitHub | ProviderKind::Forgejo => tail,
        ProviderKind::GitLab => tail.strip_prefix(GITLAB_SEPARATOR)?,
    };
    let (entity, value) = tail.split_once('/')?;
    match entity {
        COMMIT_PATH
            if (MIN_COMMIT_PREFIX..=MAX_COMMIT_OID).contains(&value.len())
                && value.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            Some(CardTarget::Commit { oid: value.to_owned(), url: url.to_owned() })
        }
        _ if entity == ISSUE_PATH || entity == provider.kind.pull_request_segment() => {
            let number: u64 = value.parse().ok()?;
            if number == 0 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            if entity == ISSUE_PATH {
                Some(CardTarget::Reference(format!("{}#{number}", provider.full_path)))
            } else {
                Some(CardTarget::PullRequest(number))
            }
        }
        _ => None,
    }
}

fn tracker_link(url: &str, connection: &TrackerConnection) -> Option<CardTarget> {
    if !is_browsable(url) {
        return None;
    }
    let path = url.split(['?', '#']).next()?;
    let tail = path.strip_prefix(connection.base_url.trim_end_matches('/'))?;
    let key = match connection.source {
        TrackerSource::YouTrack => {
            let tail = tail.strip_prefix(YOUTRACK_ISSUE_PATH)?;
            match tail.split_once('/') {
                Some((key, slug))
                    if !slug.is_empty() && !slug.contains('/') && slug != "." && slug != ".." =>
                {
                    key
                }
                Some(_) => return None,
                None => tail,
            }
        }
        TrackerSource::Jira => tail.strip_prefix(JIRA_ISSUE_PATH)?,
    };
    let reference = parse_issue_references(key).into_iter().next()?;
    (reference.kind == IssueReferenceKind::Tracker && reference.issue_id.eq_ignore_ascii_case(key))
        .then_some(CardTarget::Reference(reference.issue_id))
}
