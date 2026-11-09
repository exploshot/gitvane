use std::{fs::OpenOptions, io::ErrorKind, path::Path};

use shared_errors::Result;

use crate::error::store_err;

pub const LEGACY_STATE_FILE_NAME: &str = "state.sqlite3";
pub const LEGACY_STATE_MARKER_FILE_NAME: &str = "state.sqlite3.discarded";
const PROBE_OPERATION: &str = "probe_legacy_state";
const ACKNOWLEDGE_OPERATION: &str = "acknowledge_legacy_state";
const LEGACY_STATE_SUBJECT: &str = "legacy_state";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiscardedRecordFamily {
    Stacks,
    LocalReviews,
    SavedPrInboxFilters,
    ConflictAgentDrafts,
    LocalTaskLaunchProfiles,
    AppSettings,
    WorkspaceSessions,
    RepositoryConfiguration,
    TrackerConnections,
    AuthorizedRepositories,
    RemoteDeploymentConsent,
    AgentBus,
    LocalChecks,
    RecentRepositories,
    AdvisoryCorpus,
    ReviewMarks,
    PreviewSessions,
    Flows,
    Multiplans,
    McpApprovals,
    EgressApprovals,
}

impl DiscardedRecordFamily {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stacks => "stacks",
            Self::LocalReviews => "local reviews",
            Self::SavedPrInboxFilters => "saved pull request filters",
            Self::ConflictAgentDrafts => "conflict agent drafts",
            Self::LocalTaskLaunchProfiles => "local task launch profiles",
            Self::AppSettings => "app settings",
            Self::WorkspaceSessions => "workspace sessions",
            Self::RepositoryConfiguration => "repository configuration",
            Self::TrackerConnections => "issue tracker connections",
            Self::AuthorizedRepositories => "authorized repositories",
            Self::RemoteDeploymentConsent => "remote deployment consent",
            Self::AgentBus => "agent bus messages",
            Self::LocalChecks => "local checks",
            Self::RecentRepositories => "recent repositories",
            Self::AdvisoryCorpus => "advisory corpus pointers",
            Self::ReviewMarks => "review marks",
            Self::PreviewSessions => "preview sessions",
            Self::Flows => "flows",
            Self::Multiplans => "multiplans",
            Self::McpApprovals => "MCP approvals",
            Self::EgressApprovals => "agent egress host approvals",
        }
    }
}

pub const DISCARDED_RECORD_FAMILIES: [DiscardedRecordFamily; 21] = [
    DiscardedRecordFamily::Stacks,
    DiscardedRecordFamily::LocalReviews,
    DiscardedRecordFamily::SavedPrInboxFilters,
    DiscardedRecordFamily::ConflictAgentDrafts,
    DiscardedRecordFamily::LocalTaskLaunchProfiles,
    DiscardedRecordFamily::AppSettings,
    DiscardedRecordFamily::WorkspaceSessions,
    DiscardedRecordFamily::RepositoryConfiguration,
    DiscardedRecordFamily::TrackerConnections,
    DiscardedRecordFamily::AuthorizedRepositories,
    DiscardedRecordFamily::RemoteDeploymentConsent,
    DiscardedRecordFamily::AgentBus,
    DiscardedRecordFamily::LocalChecks,
    DiscardedRecordFamily::RecentRepositories,
    DiscardedRecordFamily::AdvisoryCorpus,
    DiscardedRecordFamily::ReviewMarks,
    DiscardedRecordFamily::PreviewSessions,
    DiscardedRecordFamily::Flows,
    DiscardedRecordFamily::Multiplans,
    DiscardedRecordFamily::McpApprovals,
    DiscardedRecordFamily::EgressApprovals,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyStateDiscarded {
    pub families: Vec<DiscardedRecordFamily>,
}

impl LegacyStateDiscarded {
    pub fn summary(&self) -> String {
        let labels: Vec<&str> = self.families.iter().map(|family| family.label()).collect();
        format!(
            "This profile still holds {LEGACY_STATE_FILE_NAME} from before the storage engine. \
             Its records were not imported and are discarded: {}.",
            labels.join(", ")
        )
    }
}

pub fn legacy_state_present(profile_directory: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(profile_directory.join(LEGACY_STATE_FILE_NAME)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(store_err(PROBE_OPERATION, LEGACY_STATE_SUBJECT)(error)),
    }
}

pub fn take_legacy_state_notice(profile_directory: &Path) -> Result<Option<LegacyStateDiscarded>> {
    if !legacy_state_present(profile_directory)? {
        return Ok(None);
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(profile_directory.join(LEGACY_STATE_MARKER_FILE_NAME))
    {
        Ok(_) => Ok(Some(LegacyStateDiscarded { families: DISCARDED_RECORD_FAMILIES.to_vec() })),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(store_err(ACKNOWLEDGE_OPERATION, LEGACY_STATE_SUBJECT)(error)),
    }
}
