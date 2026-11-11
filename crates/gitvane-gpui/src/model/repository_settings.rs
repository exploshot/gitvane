use chrono::{DateTime, Local};
use gitvane_core::remote_integrations::{
    RemoteIntegration, RemoteIntegrationStatus, remote_integrations,
};
use shared_types::RemoteEntry;
use shared_types::provider::{ProviderAccount, ProviderKind};
use shared_types::repository_settings::{RepositorySettings, RepositorySettingsOperation};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};

use crate::copy;
use crate::element_ids;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositorySettingsTab {
    General,
    Integrations,
    Agents,
    Rules,
    Access,
    Submodules,
}

impl RepositorySettingsTab {
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::Integrations,
        Self::Agents,
        Self::Rules,
        Self::Access,
        Self::Submodules,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => copy::REPO_SETTINGS_TAB_GENERAL,
            Self::Integrations => copy::REPO_SETTINGS_TAB_INTEGRATIONS,
            Self::Agents => copy::REPO_SETTINGS_TAB_AGENTS,
            Self::Rules => copy::REPO_SETTINGS_TAB_RULES,
            Self::Access => copy::REPO_SETTINGS_TAB_ACCESS,
            Self::Submodules => copy::REPO_SETTINGS_TAB_SUBMODULES,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::General => element_ids::REPO_SETTINGS_SLUG_GENERAL,
            Self::Integrations => element_ids::REPO_SETTINGS_SLUG_INTEGRATIONS,
            Self::Agents => element_ids::REPO_SETTINGS_SLUG_AGENTS,
            Self::Rules => element_ids::REPO_SETTINGS_SLUG_RULES,
            Self::Access => element_ids::REPO_SETTINGS_SLUG_ACCESS,
            Self::Submodules => element_ids::REPO_SETTINGS_SLUG_SUBMODULES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositorySettingsAction {
    Select(RepositorySettingsTab),
    Close,
    ToggleStructuralMerge,
    ToggleOsSandbox,
    RevokeGrant(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositorySettingsRow {
    pub label: String,
    pub detail: String,
    pub actions: Vec<(RepositorySettingsAction, &'static str)>,
}

impl RepositorySettingsRow {
    fn plain(label: &str, detail: impl Into<String>) -> Self {
        Self { label: label.to_owned(), detail: detail.into(), actions: Vec::new() }
    }

    fn toggle(label: &str, detail: &str, enabled: bool, action: RepositorySettingsAction) -> Self {
        let verb = if enabled { copy::REPO_SETTINGS_DISABLE } else { copy::REPO_SETTINGS_ENABLE };
        Self { label: label.to_owned(), detail: detail.to_owned(), actions: vec![(action, verb)] }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositorySettingsBody {
    Loading,
    Notice(&'static str),
    Rows(Vec<RepositorySettingsRow>),
}

#[derive(Debug, Clone, Copy)]
pub struct RepositorySettingsContext<'a> {
    pub path: &'a str,
    pub branch: Option<&'a str>,
    pub remotes: &'a [RemoteEntry],
}

#[derive(Default)]
pub struct RepositorySettingsModel {
    tab: Option<RepositorySettingsTab>,
    settings: Option<RepositorySettings>,
    accounts: Option<Vec<ProviderAccount>>,
    grants: Option<RepositoryGrantList>,
}

fn provider_label(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => copy::REPO_SETTINGS_PROVIDER_GITHUB,
        ProviderKind::GitLab => copy::REPO_SETTINGS_PROVIDER_GITLAB,
    }
}

fn integration_line(status: &RemoteIntegrationStatus) -> String {
    match status {
        RemoteIntegrationStatus::Unknown => copy::REPO_SETTINGS_PROVIDER_UNKNOWN.to_owned(),
        RemoteIntegrationStatus::Unchecked(kind) => provider_label(*kind).to_owned(),
        RemoteIntegrationStatus::NotConnected(kind) => {
            [provider_label(*kind), copy::REPO_SETTINGS_NOT_CONNECTED]
                .join(copy::REPO_SETTINGS_STATUS_SEPARATOR)
        }
        RemoteIntegrationStatus::Connected { kind, logins } => {
            let connected = format!(
                "{} {}",
                copy::REPO_SETTINGS_CONNECTED_AS,
                logins.join(copy::REPO_SETTINGS_LOGIN_SEPARATOR)
            );
            [provider_label(*kind), connected.as_str()].join(copy::REPO_SETTINGS_STATUS_SEPARATOR)
        }
    }
}

fn state_text(enabled: bool) -> &'static str {
    if enabled { copy::REPO_SETTINGS_ENABLED } else { copy::REPO_SETTINGS_DISABLED }
}

fn grant_detail(grant: &RepositoryGrantView) -> String {
    let status = if grant.active {
        copy::REPO_SETTINGS_GRANT_ACTIVE
    } else {
        copy::REPO_SETTINGS_GRANT_RESTORED
    };
    let granted = DateTime::from_timestamp(grant.granted_at_unix_seconds, 0).map(|at| {
        format!(
            "{}: {}",
            copy::REPO_SETTINGS_GRANT_GRANTED,
            at.with_timezone(&Local).format(copy::REPO_SETTINGS_GRANT_TIME_FORMAT)
        )
    });
    granted
        .into_iter()
        .chain([status.to_owned()])
        .collect::<Vec<_>>()
        .join(copy::REPO_SETTINGS_STATUS_SEPARATOR)
}

impl RepositorySettingsModel {
    pub fn tab(&self) -> Option<RepositorySettingsTab> {
        self.tab
    }

    pub fn open(&mut self, tab: RepositorySettingsTab) {
        self.tab = Some(tab);
    }

    pub fn close(&mut self) {
        self.tab = None;
    }

    pub fn set_settings(&mut self, settings: RepositorySettings) {
        self.settings = Some(settings);
    }

    pub fn set_accounts(&mut self, accounts: Vec<ProviderAccount>) {
        self.accounts = Some(accounts);
    }

    pub fn set_grants(&mut self, grants: RepositoryGrantList) {
        self.grants = Some(grants);
    }

    pub fn toggle_operation(
        &self,
        action: RepositorySettingsAction,
    ) -> Option<RepositorySettingsOperation> {
        let settings = self.settings?;
        match action {
            RepositorySettingsAction::ToggleStructuralMerge => {
                Some(RepositorySettingsOperation::SetStructuralMergeEnabled(
                    !settings.structural_merge(),
                ))
            }
            RepositorySettingsAction::ToggleOsSandbox => {
                Some(RepositorySettingsOperation::SetOsSandboxAgentsEnabled(
                    !settings.os_sandbox_agents(),
                ))
            }
            _ => None,
        }
    }

    pub fn grant_identity(&self, index: usize) -> Option<String> {
        self.grants.as_ref()?.grants.get(index).map(|grant| grant.identity.clone())
    }

    pub fn integrations(&self, remotes: &[RemoteEntry]) -> Vec<RemoteIntegration> {
        remote_integrations(remotes, self.accounts.as_deref())
    }

    pub fn body(&self, context: RepositorySettingsContext<'_>) -> Option<RepositorySettingsBody> {
        match self.tab? {
            RepositorySettingsTab::General => Some(self.general(context)),
            RepositorySettingsTab::Integrations => Some(self.integrations_body(context.remotes)),
            RepositorySettingsTab::Agents => Some(self.agents()),
            RepositorySettingsTab::Rules => {
                Some(RepositorySettingsBody::Notice(copy::REPO_SETTINGS_RULES_UNAVAILABLE))
            }
            RepositorySettingsTab::Access => Some(self.access()),
            RepositorySettingsTab::Submodules => None,
        }
    }

    fn general(&self, context: RepositorySettingsContext<'_>) -> RepositorySettingsBody {
        let Some(settings) = self.settings else {
            return RepositorySettingsBody::Loading;
        };
        let branch = context.branch.unwrap_or(copy::REPO_SETTINGS_DETACHED);
        let remotes = if context.remotes.is_empty() {
            copy::REPO_SETTINGS_NO_REMOTES.to_owned()
        } else {
            context
                .remotes
                .iter()
                .map(|remote| remote.name.as_str())
                .collect::<Vec<_>>()
                .join(copy::REPO_SETTINGS_REMOTE_SEPARATOR)
        };
        let enabled = settings.structural_merge();
        RepositorySettingsBody::Rows(vec![
            RepositorySettingsRow::plain(copy::REPO_SETTINGS_PATH, context.path),
            RepositorySettingsRow::plain(copy::REPO_SETTINGS_BRANCH, branch),
            RepositorySettingsRow::plain(copy::REPO_SETTINGS_REMOTES, remotes),
            RepositorySettingsRow::toggle(
                copy::REPO_SETTINGS_STRUCTURAL_MERGE,
                state_text(enabled),
                enabled,
                RepositorySettingsAction::ToggleStructuralMerge,
            ),
        ])
    }

    fn integrations_body(&self, remotes: &[RemoteEntry]) -> RepositorySettingsBody {
        if remotes.is_empty() {
            return RepositorySettingsBody::Notice(copy::REPO_SETTINGS_NO_REMOTES);
        }
        RepositorySettingsBody::Rows(
            self.integrations(remotes)
                .iter()
                .map(|integration| {
                    RepositorySettingsRow::plain(
                        &integration.name,
                        integration_line(&integration.status),
                    )
                })
                .collect(),
        )
    }

    fn agents(&self) -> RepositorySettingsBody {
        let Some(settings) = self.settings else {
            return RepositorySettingsBody::Loading;
        };
        let enabled = settings.os_sandbox_agents();
        let state = if enabled {
            copy::REPO_SETTINGS_AGENTS_ENABLED
        } else {
            copy::REPO_SETTINGS_AGENTS_DISABLED
        };
        RepositorySettingsBody::Rows(vec![
            RepositorySettingsRow::plain(
                copy::REPO_SETTINGS_AGENTS_SANDBOX,
                copy::REPO_SETTINGS_AGENTS_DESCRIPTION,
            ),
            RepositorySettingsRow::toggle(
                copy::REPO_SETTINGS_AGENTS_SANDBOX,
                state,
                enabled,
                RepositorySettingsAction::ToggleOsSandbox,
            ),
        ])
    }

    fn access(&self) -> RepositorySettingsBody {
        let Some(list) = &self.grants else {
            return RepositorySettingsBody::Loading;
        };
        if list.grants.is_empty() {
            return RepositorySettingsBody::Notice(copy::REPO_SETTINGS_GRANTS_EMPTY);
        }
        RepositorySettingsBody::Rows(
            list.grants
                .iter()
                .enumerate()
                .map(|(index, grant)| RepositorySettingsRow {
                    label: grant.canonical_path.clone(),
                    detail: grant_detail(grant),
                    actions: vec![(
                        RepositorySettingsAction::RevokeGrant(index),
                        copy::REPO_SETTINGS_GRANT_REVOKE,
                    )],
                })
                .collect(),
        )
    }
}
