use std::{io::ErrorKind, path::Path};

use shared_errors::Result;

use crate::durable_blob::{self, plain_key};
use crate::durable_engine::DurableEngine;
use crate::engine::{APP_SETTINGS, RecordVersion, WriteSet};
use crate::error::store_err;

pub const LEGACY_STATE_FILE_NAME: &str = "state.sqlite3";
const ACKNOWLEDGEMENT_KEY: &str = "legacy_state_discarded_acknowledged";
const ACKNOWLEDGEMENT_PAYLOAD: [u8; 1] = [1];
const PROBE_OPERATION: &str = "probe_legacy_state";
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
        }
    }
}

pub const DISCARDED_RECORD_FAMILIES: [DiscardedRecordFamily; 15] = [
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

pub(crate) fn take_legacy_state_notice(
    durable: &DurableEngine,
    profile_directory: &Path,
) -> Result<Option<LegacyStateDiscarded>> {
    if !legacy_state_present(profile_directory)? {
        return Ok(None);
    }
    let record_key = plain_key(ACKNOWLEDGEMENT_KEY);
    durable.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if snapshot.get(&APP_SETTINGS, &record_key)?.is_some() {
            return Ok((writes, None));
        }
        durable_blob::put_versioned(
            &mut writes,
            &APP_SETTINGS,
            &record_key,
            ACKNOWLEDGEMENT_KEY,
            &ACKNOWLEDGEMENT_PAYLOAD,
            ACKNOWLEDGEMENT_PAYLOAD.len(),
            RecordVersion::ABSENT,
        )?;
        Ok((writes, Some(LegacyStateDiscarded { families: DISCARDED_RECORD_FAMILIES.to_vec() })))
    })
}
