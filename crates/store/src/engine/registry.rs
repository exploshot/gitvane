use shared_types::{
    RepositoryCommandOptions, RepositorySettings, repository_insights::HistorySizeReport,
};

use super::keyspace::{DurabilityClass, Keyspace, KeyspaceDescriptor, KeyspacePrefix};
use crate::{
    lease_ledger::LeaseLedger,
    pr_inbox_filters::{StoredPrInboxLastUsedFilter, StoredSavedPrInboxFilter},
    preview::{
        StoredPreviewMappingEntry, StoredPreviewSession, StoredPreviewSettings, StoredPreviewVm,
    },
    provider_profiles::StoredProviderProfile,
    review_marks::{StoredReviewMark, StoredReviewMarkHead},
};

pub const COMMIT_COUNTER: Keyspace<()> =
    Keyspace::new("engine.commit_counter", &[0x00, 0x01], 1, DurabilityClass::Synced);

pub const FORMAT_VERSION: Keyspace<u32> =
    Keyspace::new("engine.format_version", &[0x00, 0x02], 1, DurabilityClass::Synced);

pub const AGENT_LOG: Keyspace<String> =
    Keyspace::new("durable.agent_log", &[0x3D, 0x01], 1, DurabilityClass::Synced);

pub const LEASE_LEDGER: Keyspace<LeaseLedger> =
    Keyspace::new("durable.lease_ledger", &[0x10, 0x01], 1, DurabilityClass::Synced);

pub const HISTORY_SIZE_REPORT: Keyspace<HistorySizeReport> =
    Keyspace::new("cache.history_size_report", &[0x20, 0x01], 1, DurabilityClass::Relaxed);

pub const REPOSITORY_SETTINGS: Keyspace<RepositorySettings> =
    Keyspace::new("durable.repository_settings", &[0x30, 0x01], 1, DurabilityClass::Synced);

pub const REPOSITORY_COMMAND_OPTIONS: Keyspace<RepositoryCommandOptions> =
    Keyspace::new("durable.repository_command_options", &[0x30, 0x02], 1, DurabilityClass::Synced);

pub const PROVIDER_PROFILES: Keyspace<StoredProviderProfile> =
    Keyspace::new("durable.provider_profiles", &[0x30, 0x03], 1, DurabilityClass::Synced);

pub const PROVIDER_PROFILE_GENERATION: Keyspace<()> =
    Keyspace::new("durable.provider_profile_generation", &[0x30, 0x04], 1, DurabilityClass::Synced);

pub const SAVED_PR_INBOX_FILTERS: Keyspace<StoredSavedPrInboxFilter> =
    Keyspace::new("durable.saved_pr_inbox_filters", &[0x31, 0x01], 1, DurabilityClass::Synced);

pub const PR_INBOX_LAST_USED_FILTER: Keyspace<StoredPrInboxLastUsedFilter> =
    Keyspace::new("durable.pr_inbox_last_used_filter", &[0x31, 0x02], 1, DurabilityClass::Synced);

pub const SAVED_PR_INBOX_FILTER_GENERATION: Keyspace<()> = Keyspace::new(
    "durable.saved_pr_inbox_filter_generation",
    &[0x31, 0x03],
    1,
    DurabilityClass::Synced,
);

pub const REVIEW_MARK_HEADS: Keyspace<StoredReviewMarkHead> =
    Keyspace::new("durable.review_mark_heads", &[0x33, 0x01], 1, DurabilityClass::Synced);

pub const REVIEW_MARKS: Keyspace<StoredReviewMark> =
    Keyspace::new("durable.review_marks", &[0x33, 0x02], 1, DurabilityClass::Synced);

pub const STACK_RECORDED_RESOLUTIONS: Keyspace<String> =
    Keyspace::new("durable.stack_recorded_resolutions", &[0x35, 0x01], 1, DurabilityClass::Synced);

pub const PREVIEW_SETTINGS: Keyspace<StoredPreviewSettings> =
    Keyspace::new("durable.preview_settings", &[0x36, 0x01], 1, DurabilityClass::Synced);

pub const PREVIEW_SESSIONS: Keyspace<StoredPreviewSession> =
    Keyspace::new("durable.preview_sessions", &[0x36, 0x02], 1, DurabilityClass::Synced);

pub const PREVIEW_MAPPINGS: Keyspace<StoredPreviewMappingEntry> =
    Keyspace::new("durable.preview_mappings", &[0x36, 0x03], 1, DurabilityClass::Synced);

pub const PREVIEW_VM_OWNERSHIP: Keyspace<StoredPreviewVm> =
    Keyspace::new("durable.preview_vm_ownership", &[0x36, 0x04], 1, DurabilityClass::Synced);

pub const PREVIEW_CAPACITY_GUARD: Keyspace<()> =
    Keyspace::new("durable.preview_capacity_guard", &[0x36, 0x05], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_SYNCED: Keyspace<String> =
    Keyspace::new("engine.probe_synced", &[0x7F, 0x01], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_RELAXED: Keyspace<String> =
    Keyspace::new("engine.probe_relaxed", &[0x7F, 0x02], 1, DurabilityClass::Relaxed);

#[cfg(feature = "test-support")]
pub const PROBE_INDEXED_SOURCE: Keyspace<String> =
    Keyspace::new("engine.probe_indexed_source", &[0x7F, 0x03], 1, DurabilityClass::Synced);

#[cfg(feature = "test-support")]
pub const PROBE_INDEX: Keyspace<()> =
    Keyspace::new("engine.probe_index", &[0x7F, 0x04], 1, DurabilityClass::Synced);

pub struct IndexSpec {
    pub source: KeyspacePrefix,
    pub index: KeyspacePrefix,
}

pub const REGISTERED_INDEXES: &[IndexSpec] = &[
    #[cfg(feature = "test-support")]
    IndexSpec { source: PROBE_INDEXED_SOURCE.prefix(), index: PROBE_INDEX.prefix() },
];

pub fn registered_keyspaces() -> Vec<KeyspaceDescriptor> {
    let mut keyspaces = vec![
        COMMIT_COUNTER.descriptor(),
        FORMAT_VERSION.descriptor(),
        LEASE_LEDGER.descriptor(),
        HISTORY_SIZE_REPORT.descriptor(),
        AGENT_LOG.descriptor(),
        REPOSITORY_SETTINGS.descriptor(),
        REPOSITORY_COMMAND_OPTIONS.descriptor(),
        PROVIDER_PROFILES.descriptor(),
        PROVIDER_PROFILE_GENERATION.descriptor(),
        SAVED_PR_INBOX_FILTERS.descriptor(),
        PR_INBOX_LAST_USED_FILTER.descriptor(),
        SAVED_PR_INBOX_FILTER_GENERATION.descriptor(),
        REVIEW_MARK_HEADS.descriptor(),
        REVIEW_MARKS.descriptor(),
        STACK_RECORDED_RESOLUTIONS.descriptor(),
        PREVIEW_SETTINGS.descriptor(),
        PREVIEW_SESSIONS.descriptor(),
        PREVIEW_MAPPINGS.descriptor(),
        PREVIEW_VM_OWNERSHIP.descriptor(),
        PREVIEW_CAPACITY_GUARD.descriptor(),
    ];
    #[cfg(feature = "test-support")]
    keyspaces.extend([
        PROBE_SYNCED.descriptor(),
        PROBE_RELAXED.descriptor(),
        PROBE_INDEXED_SOURCE.descriptor(),
        PROBE_INDEX.descriptor(),
    ]);
    keyspaces
}

pub(super) const ENGINE_RESERVED: &[KeyspacePrefix] =
    &[COMMIT_COUNTER.prefix(), FORMAT_VERSION.prefix()];

pub const REGISTERED_PREFIXES: &[KeyspacePrefix] = &[
    COMMIT_COUNTER.prefix(),
    FORMAT_VERSION.prefix(),
    LEASE_LEDGER.prefix(),
    HISTORY_SIZE_REPORT.prefix(),
    AGENT_LOG.prefix(),
    REPOSITORY_SETTINGS.prefix(),
    REPOSITORY_COMMAND_OPTIONS.prefix(),
    PROVIDER_PROFILES.prefix(),
    PROVIDER_PROFILE_GENERATION.prefix(),
    SAVED_PR_INBOX_FILTERS.prefix(),
    PR_INBOX_LAST_USED_FILTER.prefix(),
    SAVED_PR_INBOX_FILTER_GENERATION.prefix(),
    REVIEW_MARK_HEADS.prefix(),
    REVIEW_MARKS.prefix(),
    STACK_RECORDED_RESOLUTIONS.prefix(),
    PREVIEW_SETTINGS.prefix(),
    PREVIEW_SESSIONS.prefix(),
    PREVIEW_MAPPINGS.prefix(),
    PREVIEW_VM_OWNERSHIP.prefix(),
    PREVIEW_CAPACITY_GUARD.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_SYNCED.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_RELAXED.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_INDEXED_SOURCE.prefix(),
    #[cfg(feature = "test-support")]
    PROBE_INDEX.prefix(),
];
