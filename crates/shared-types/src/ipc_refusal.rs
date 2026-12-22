use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum IpcRefusal {
    ConflictAgent {
        reason: IpcConflictAgentRefusal,
    },
    AgentBus {
        reason: IpcAgentBusRefusal,
    },
    AgentRun {
        reason: IpcAgentRunRefusal,
        #[serde(rename = "microVmRefusal", default, skip_serializing_if = "Option::is_none")]
        micro_vm_refusal: Option<shared_errors::MicroVmRefusal>,
    },
    AgentTooling {
        reason: IpcAgentToolingRefusal,
    },
    FlowAgentRunFailed,
    Stash {
        reason: IpcStashRefusal,
    },
    SubmoduleUrl {
        reason: IpcSubmoduleUrlRefusal,
    },
    SubmoduleRemoval {
        reason: IpcSubmoduleRemovalRefusal,
    },
    SubtreeMutation {
        reason: IpcSubtreeMutationRefusal,
    },
    SubtreeTrailer {
        reason: IpcSubtreeTrailerRefusal,
    },
    Worktree {
        reason: IpcWorktreeRefusal,
    },
    SavedPrView {
        reason: IpcSavedPrViewRefusal,
    },
    Stack {
        reason: IpcStackRefusal,
    },
    StackCheckoutRefreshFailed {
        #[serde(rename = "completedPaths")]
        completed_paths: Box<Vec<String>>,
        #[serde(rename = "failedPath")]
        failed_path: Box<String>,
        #[serde(rename = "untouchedPaths")]
        untouched_paths: Box<Vec<String>>,
    },
    BranchHygiene {
        reason: IpcBranchHygieneRefusal,
    },
    BranchUpstream {
        reason: IpcBranchUpstreamRefusal,
    },
    BranchIntegration {
        reason: IpcBranchIntegrationRefusal,
    },
    ReviewCapture {
        reason: IpcReviewCaptureRefusal,
    },
    ReviewRepository {
        reason: IpcReviewRepositoryRefusal,
    },
    PullRequestStart {
        reason: IpcPullRequestStartRefusal,
    },
    ReviewOrderRules {
        #[serde(rename = "tableSource")]
        table_source: IpcReviewOrderRuleSource,
        reason: IpcReviewOrderRulesRefusal,
    },
    DependencyInsights {
        reason: IpcDependencyInsightsRefusal,
    },
    Busy {
        reason: IpcBusyRefusal,
    },
}

impl IpcRefusal {
    pub fn matches_code(&self, code: &str) -> bool {
        match self {
            Self::ConflictAgent { .. } => code == "conflict_agent_refused",
            Self::AgentBus { reason } => code == reason.code(),
            Self::AgentRun { reason, micro_vm_refusal } => {
                code == reason.code()
                    && (micro_vm_refusal.is_none()
                        || *reason == IpcAgentRunRefusal::IsolationUnavailable)
            }
            Self::AgentTooling { reason } => code == reason.code(),
            Self::FlowAgentRunFailed => code == "flow_agent_run_failed",
            Self::Stash { .. } => code == "stash_mutation_refused",
            Self::SubmoduleUrl { .. } => code == "submodule_url_unusable",
            Self::SubmoduleRemoval { .. } => code == "submodule_removal_refused",
            Self::SubtreeMutation { .. } => code == "subtree_mutation_refused",
            Self::SubtreeTrailer { .. } => code == "subtree_trailer_malformed",
            Self::Worktree { reason: IpcWorktreeRefusal::LockRefused } => {
                code == "worktree_lock_refused"
            }
            Self::Worktree { reason: IpcWorktreeRefusal::LockedByAgent } => {
                code == "worktree_locked_by_agent"
            }
            Self::Worktree { reason: IpcWorktreeRefusal::OccupiedByAgent } => {
                code == "worktree_occupied_by_agent"
            }
            Self::SavedPrView { .. } => code == "saved_pr_view",
            Self::Stack { .. } => code == "stack",
            Self::StackCheckoutRefreshFailed { .. } => code == "stack_checkout_refresh_failed",
            Self::BranchHygiene { .. } => code == "branch_hygiene",
            Self::BranchUpstream { .. } => code == "branch_upstream_refused",
            Self::BranchIntegration { .. } => code == "branch_integration",
            Self::ReviewCapture { .. } => code == "review_capture",
            Self::ReviewRepository { .. } => code == "review_repository",
            Self::PullRequestStart { .. } => code == "pull_request_start",
            Self::ReviewOrderRules { .. } => code == "review_order_rules",
            Self::DependencyInsights { .. } => code == "dependency_insights",
            Self::Busy { reason } => code == reason.code(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcConflictAgentRefusal {
    InvalidBundle,
    BlobTooLarge {
        #[serde(rename = "inputBytes")]
        input_bytes: usize,
        #[serde(rename = "limitBytes")]
        limit_bytes: usize,
    },
    MetadataTooLarge {
        #[serde(rename = "inputBytes")]
        input_bytes: usize,
        #[serde(rename = "limitBytes")]
        limit_bytes: usize,
    },
    OutsideConflictSet,
    EmptyResolutions,
    AcceptanceRequired,
    NodeMismatch,
    Unavailable,
    StagedBundleMismatch,
}

impl From<&shared_errors::ConflictAgentRefusal> for IpcConflictAgentRefusal {
    fn from(reason: &shared_errors::ConflictAgentRefusal) -> Self {
        match reason {
            shared_errors::ConflictAgentRefusal::InvalidBundle => Self::InvalidBundle,
            shared_errors::ConflictAgentRefusal::BlobTooLarge { input_bytes, limit_bytes } => {
                Self::BlobTooLarge { input_bytes: *input_bytes, limit_bytes: *limit_bytes }
            }
            shared_errors::ConflictAgentRefusal::MetadataTooLarge { input_bytes, limit_bytes } => {
                Self::MetadataTooLarge { input_bytes: *input_bytes, limit_bytes: *limit_bytes }
            }
            shared_errors::ConflictAgentRefusal::OutsideConflictSet => Self::OutsideConflictSet,
            shared_errors::ConflictAgentRefusal::EmptyResolutions => Self::EmptyResolutions,
            shared_errors::ConflictAgentRefusal::AcceptanceRequired => Self::AcceptanceRequired,
            shared_errors::ConflictAgentRefusal::NodeMismatch => Self::NodeMismatch,
            shared_errors::ConflictAgentRefusal::Unavailable => Self::Unavailable,
            shared_errors::ConflictAgentRefusal::StagedBundleMismatch { .. } => {
                Self::StagedBundleMismatch
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcAgentBusRefusal {
    UnknownPrincipal,
    UnknownThread,
    GrantDenied,
    MailboxRefused,
    MailboxHeld,
    QueueFull,
    SubscriptionCapacity,
    DuplicateKeyConflict,
    BodyTooLarge,
    InvalidBody,
    InvalidReference,
    RateLimited,
    HopLimit,
    LeaseLost,
    ClaimExpired,
    ClockRegression,
    CursorExpired,
    StorageUnavailable,
    NetworkMountRefused,
    GuiOwnerBusy,
}

impl IpcAgentBusRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnknownPrincipal => "agent_bus_unknown_principal",
            Self::UnknownThread => "agent_bus_unknown_thread",
            Self::GrantDenied => "agent_bus_grant_denied",
            Self::MailboxRefused => "agent_bus_mailbox_refused",
            Self::MailboxHeld => "agent_bus_mailbox_held",
            Self::QueueFull => "agent_bus_queue_full",
            Self::SubscriptionCapacity => "agent_bus_subscription_capacity",
            Self::DuplicateKeyConflict => "agent_bus_duplicate_key_conflict",
            Self::BodyTooLarge => "agent_bus_body_too_large",
            Self::InvalidBody => "agent_bus_invalid_body",
            Self::InvalidReference => "agent_bus_invalid_reference",
            Self::RateLimited => "agent_bus_rate_limited",
            Self::HopLimit => "agent_bus_hop_limit",
            Self::LeaseLost => "agent_bus_lease_lost",
            Self::ClaimExpired => "agent_bus_claim_expired",
            Self::ClockRegression => "agent_bus_clock_regression",
            Self::CursorExpired => "agent_bus_cursor_expired",
            Self::StorageUnavailable => "agent_bus_storage_unavailable",
            Self::NetworkMountRefused => "agent_bus_network_mount_refused",
            Self::GuiOwnerBusy => "agent_bus_gui_owner_busy",
        }
    }
}

impl From<&shared_errors::AgentBusRejection> for IpcAgentBusRefusal {
    fn from(reason: &shared_errors::AgentBusRejection) -> Self {
        match reason {
            shared_errors::AgentBusRejection::UnknownPrincipal => Self::UnknownPrincipal,
            shared_errors::AgentBusRejection::UnknownThread => Self::UnknownThread,
            shared_errors::AgentBusRejection::GrantDenied => Self::GrantDenied,
            shared_errors::AgentBusRejection::MailboxRefused => Self::MailboxRefused,
            shared_errors::AgentBusRejection::MailboxHeld => Self::MailboxHeld,
            shared_errors::AgentBusRejection::QueueFull => Self::QueueFull,
            shared_errors::AgentBusRejection::SubscriptionCapacity => Self::SubscriptionCapacity,
            shared_errors::AgentBusRejection::DuplicateKeyConflict => Self::DuplicateKeyConflict,
            shared_errors::AgentBusRejection::BodyTooLarge => Self::BodyTooLarge,
            shared_errors::AgentBusRejection::InvalidBody => Self::InvalidBody,
            shared_errors::AgentBusRejection::InvalidReference => Self::InvalidReference,
            shared_errors::AgentBusRejection::RateLimited => Self::RateLimited,
            shared_errors::AgentBusRejection::HopLimit => Self::HopLimit,
            shared_errors::AgentBusRejection::LeaseLost => Self::LeaseLost,
            shared_errors::AgentBusRejection::ClaimExpired => Self::ClaimExpired,
            shared_errors::AgentBusRejection::ClockRegression => Self::ClockRegression,
            shared_errors::AgentBusRejection::CursorExpired => Self::CursorExpired,
            shared_errors::AgentBusRejection::StorageUnavailable => Self::StorageUnavailable,
            shared_errors::AgentBusRejection::NetworkMountRefused => Self::NetworkMountRefused,
            shared_errors::AgentBusRejection::GuiOwnerBusy => Self::GuiOwnerBusy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcAgentRunRefusal {
    EnvironmentConfigurationInvalid,
    EnvironmentConfigurationVersion,
    EnvironmentRepositoryUnavailable,
    EnvironmentSetupUnsupported,
    EnvironmentSetupFailed,
    EnvironmentSetupTimedOut,
    EnvironmentNetworkUnavailable,
    EnvironmentNetworkApprovalMismatch,
    EnvironmentLayerUnavailable,
    EnvironmentRestoreUnavailable,
    EnvironmentOverlayUnavailable,
    InvalidRequest,
    InvalidRequestField,
    ModelRequired,
    NotFound,
    InvalidTransition,
    RevisionConflict,
    AlreadyAdmitted,
    StepConflict,
    Capacity,
    PoolCooling,
    PoolNoAccounts,
    AccountCredentialUnavailable,
    SubscriptionRefreshFailed,
    SpendingLimitReached,
    LimitAttemptsExhausted,
    PoolBindingCapExceeded,
    IsolationUnavailable,
    FilteredWorktreeUnavailable,
    SessionUnavailable,
    LeaseOccupied,
    LeaseFenced,
    WorktreeChanged,
    RunnerLost,
    RunFailed,
    InputUnavailable,
    ArtifactReferenceRequired,
    OutputTerminalMissing,
    NoOutput,
    OutputInvalid,
    OutputUnread,
    OutputRetentionCapacity,
    StopUnconfirmed,
    Persistence,
    RandomUnavailable,
}

impl IpcAgentRunRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::EnvironmentConfigurationInvalid => "agent_environment_configuration_invalid",
            Self::EnvironmentConfigurationVersion => "agent_environment_configuration_version",
            Self::EnvironmentRepositoryUnavailable => "agent_environment_repository_unavailable",
            Self::EnvironmentSetupUnsupported => "agent_environment_setup_unsupported",
            Self::EnvironmentSetupFailed => "agent_environment_setup_failed",
            Self::EnvironmentSetupTimedOut => "agent_environment_setup_timed_out",
            Self::EnvironmentNetworkUnavailable => "agent_environment_network_unavailable",
            Self::EnvironmentNetworkApprovalMismatch => {
                "agent_environment_network_approval_mismatch"
            }
            Self::EnvironmentLayerUnavailable => "agent_environment_layer_unavailable",
            Self::EnvironmentRestoreUnavailable => "agent_environment_restore_unavailable",
            Self::EnvironmentOverlayUnavailable => "agent_environment_overlay_unavailable",
            Self::InvalidRequest => "agent_run_invalid_request",
            Self::InvalidRequestField => "agent_run_invalid_request_field",
            Self::ModelRequired => "agent_run_model_required",
            Self::NotFound => "agent_run_not_found",
            Self::InvalidTransition => "agent_run_invalid_transition",
            Self::RevisionConflict => "agent_run_revision_conflict",
            Self::AlreadyAdmitted => "agent_run_already_admitted",
            Self::StepConflict => "agent_run_step_conflict",
            Self::Capacity => "agent_run_capacity",
            Self::PoolCooling => "agent_run_pool_cooling",
            Self::PoolNoAccounts => "agent_run_pool_no_accounts",
            Self::AccountCredentialUnavailable => "agent_run_account_credential_unavailable",
            Self::SubscriptionRefreshFailed => "agent_run_subscription_refresh_failed",
            Self::SpendingLimitReached => "agent_run_spending_limit_reached",
            Self::LimitAttemptsExhausted => "agent_run_limit_attempts_exhausted",
            Self::PoolBindingCapExceeded => "agent_run_pool_binding_cap_exceeded",
            Self::IsolationUnavailable => "agent_run_isolation_unavailable",
            Self::FilteredWorktreeUnavailable => "agent_run_filtered_worktree_unavailable",
            Self::SessionUnavailable => "agent_run_session_unavailable",
            Self::LeaseOccupied => "agent_run_lease_occupied",
            Self::LeaseFenced => "agent_run_lease_fenced",
            Self::WorktreeChanged => "agent_run_worktree_changed",
            Self::RunnerLost => "agent_run_runner_lost",
            Self::RunFailed => "agent_run_failed",
            Self::InputUnavailable => "agent_run_input_unavailable",
            Self::ArtifactReferenceRequired => "agent_run_artifact_reference_required",
            Self::OutputTerminalMissing => "agent_run_output_terminal_missing",
            Self::NoOutput => "agent_run_no_output",
            Self::OutputInvalid => "agent_run_output_invalid",
            Self::OutputUnread => "agent_run_output_unread",
            Self::OutputRetentionCapacity => "agent_run_output_retention_capacity",
            Self::StopUnconfirmed => "agent_run_stop_unconfirmed",
            Self::Persistence => "agent_run_persistence",
            Self::RandomUnavailable => "agent_run_random_unavailable",
        }
    }
}

impl From<&shared_errors::AgentRunError> for IpcAgentRunRefusal {
    fn from(reason: &shared_errors::AgentRunError) -> Self {
        match reason {
            shared_errors::AgentRunError::EnvironmentConfigurationInvalid => {
                Self::EnvironmentConfigurationInvalid
            }
            shared_errors::AgentRunError::EnvironmentConfigurationVersion => {
                Self::EnvironmentConfigurationVersion
            }
            shared_errors::AgentRunError::EnvironmentRepositoryUnavailable => {
                Self::EnvironmentRepositoryUnavailable
            }
            shared_errors::AgentRunError::EnvironmentSetupUnsupported => {
                Self::EnvironmentSetupUnsupported
            }
            shared_errors::AgentRunError::EnvironmentSetupFailed => Self::EnvironmentSetupFailed,
            shared_errors::AgentRunError::EnvironmentSetupTimedOut => {
                Self::EnvironmentSetupTimedOut
            }
            shared_errors::AgentRunError::EnvironmentNetworkUnavailable => {
                Self::EnvironmentNetworkUnavailable
            }
            shared_errors::AgentRunError::EnvironmentNetworkApprovalMismatch => {
                Self::EnvironmentNetworkApprovalMismatch
            }
            shared_errors::AgentRunError::EnvironmentLayerUnavailable => {
                Self::EnvironmentLayerUnavailable
            }
            shared_errors::AgentRunError::EnvironmentRestoreUnavailable => {
                Self::EnvironmentRestoreUnavailable
            }
            shared_errors::AgentRunError::EnvironmentOverlayUnavailable => {
                Self::EnvironmentOverlayUnavailable
            }
            shared_errors::AgentRunError::InvalidRequest { .. } => Self::InvalidRequest,
            shared_errors::AgentRunError::InvalidRequestField { .. } => Self::InvalidRequestField,
            shared_errors::AgentRunError::ModelRequired => Self::ModelRequired,
            shared_errors::AgentRunError::NotFound { .. } => Self::NotFound,
            shared_errors::AgentRunError::InvalidTransition { .. } => Self::InvalidTransition,
            shared_errors::AgentRunError::RevisionConflict { .. } => Self::RevisionConflict,
            shared_errors::AgentRunError::AlreadyAdmitted { .. } => Self::AlreadyAdmitted,
            shared_errors::AgentRunError::StepConflict { .. } => Self::StepConflict,
            shared_errors::AgentRunError::Capacity => Self::Capacity,
            shared_errors::AgentRunError::PoolCooling => Self::PoolCooling,
            shared_errors::AgentRunError::PoolNoAccounts => Self::PoolNoAccounts,
            shared_errors::AgentRunError::AccountCredentialUnavailable => {
                Self::AccountCredentialUnavailable
            }
            shared_errors::AgentRunError::SubscriptionRefreshFailed => {
                Self::SubscriptionRefreshFailed
            }
            shared_errors::AgentRunError::SpendingLimitReached => Self::SpendingLimitReached,
            shared_errors::AgentRunError::LimitAttemptsExhausted { .. } => {
                Self::LimitAttemptsExhausted
            }
            shared_errors::AgentRunError::PoolBindingCapExceeded { .. } => {
                Self::PoolBindingCapExceeded
            }
            shared_errors::AgentRunError::IsolationUnavailable { .. } => Self::IsolationUnavailable,
            shared_errors::AgentRunError::FilteredWorktreeUnavailable { .. } => {
                Self::FilteredWorktreeUnavailable
            }
            shared_errors::AgentRunError::SessionUnavailable { .. } => Self::SessionUnavailable,
            shared_errors::AgentRunError::LeaseOccupied { .. } => Self::LeaseOccupied,
            shared_errors::AgentRunError::LeaseFenced { .. } => Self::LeaseFenced,
            shared_errors::AgentRunError::WorktreeChanged { .. } => Self::WorktreeChanged,
            shared_errors::AgentRunError::RunnerLost { .. } => Self::RunnerLost,
            shared_errors::AgentRunError::RunFailed { .. } => Self::RunFailed,
            shared_errors::AgentRunError::InputUnavailable { .. } => Self::InputUnavailable,
            shared_errors::AgentRunError::ArtifactReferenceRequired { .. } => {
                Self::ArtifactReferenceRequired
            }
            shared_errors::AgentRunError::OutputTerminalMissing { .. } => {
                Self::OutputTerminalMissing
            }
            shared_errors::AgentRunError::NoOutput { .. } => Self::NoOutput,
            shared_errors::AgentRunError::OutputInvalid { .. } => Self::OutputInvalid,
            shared_errors::AgentRunError::OutputUnread { .. } => Self::OutputUnread,
            shared_errors::AgentRunError::OutputRetentionCapacity => Self::OutputRetentionCapacity,
            shared_errors::AgentRunError::StopUnconfirmed { .. } => Self::StopUnconfirmed,
            shared_errors::AgentRunError::Persistence => Self::Persistence,
            shared_errors::AgentRunError::RandomUnavailable => Self::RandomUnavailable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcAgentToolingRefusal {
    Denied,
    RetrievalWithDocumentEdge,
    StaleGrant,
    TimedOut,
    Cancelled,
    RejectedResult,
    PathRejected,
    OidRejected,
    RangeRejected,
    ModelRejected,
    ModelUnavailable,
    LimitExceeded,
    ProtocolRejected,
    StreamRejected,
    ServerActivationRejected,
    ServerLaunchRejected,
}

impl IpcAgentToolingRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Denied => "agent_tooling_denied",
            Self::RetrievalWithDocumentEdge => "agent_tooling_retrieval_with_document_edge",
            Self::StaleGrant => "agent_tooling_stale_grant",
            Self::TimedOut => "agent_tooling_timed_out",
            Self::Cancelled => "agent_tooling_cancelled",
            Self::RejectedResult => "agent_tooling_rejected_result",
            Self::PathRejected => "agent_tooling_path_rejected",
            Self::OidRejected => "agent_tooling_oid_rejected",
            Self::RangeRejected => "agent_tooling_range_rejected",
            Self::ModelRejected => "agent_tooling_model_rejected",
            Self::ModelUnavailable => "agent_tooling_model_unavailable",
            Self::LimitExceeded => "agent_tooling_limit_exceeded",
            Self::ProtocolRejected => "agent_tooling_protocol_rejected",
            Self::StreamRejected => "agent_tooling_stream_rejected",
            Self::ServerActivationRejected => "agent_tooling_server_activation_rejected",
            Self::ServerLaunchRejected => "agent_tooling_server_launch_rejected",
        }
    }
}

impl From<&shared_errors::AgentToolingRejection> for IpcAgentToolingRefusal {
    fn from(reason: &shared_errors::AgentToolingRejection) -> Self {
        match reason {
            shared_errors::AgentToolingRejection::Denied => Self::Denied,
            shared_errors::AgentToolingRejection::RetrievalWithDocumentEdge => {
                Self::RetrievalWithDocumentEdge
            }
            shared_errors::AgentToolingRejection::StaleGrant => Self::StaleGrant,
            shared_errors::AgentToolingRejection::TimedOut => Self::TimedOut,
            shared_errors::AgentToolingRejection::Cancelled => Self::Cancelled,
            shared_errors::AgentToolingRejection::RejectedResult => Self::RejectedResult,
            shared_errors::AgentToolingRejection::PathRejected => Self::PathRejected,
            shared_errors::AgentToolingRejection::OidRejected => Self::OidRejected,
            shared_errors::AgentToolingRejection::RangeRejected => Self::RangeRejected,
            shared_errors::AgentToolingRejection::ModelRejected => Self::ModelRejected,
            shared_errors::AgentToolingRejection::ModelUnavailable => Self::ModelUnavailable,
            shared_errors::AgentToolingRejection::LimitExceeded => Self::LimitExceeded,
            shared_errors::AgentToolingRejection::ProtocolRejected => Self::ProtocolRejected,
            shared_errors::AgentToolingRejection::StreamRejected { .. } => Self::StreamRejected,
            shared_errors::AgentToolingRejection::ServerActivationRejected => {
                Self::ServerActivationRejected
            }
            shared_errors::AgentToolingRejection::ServerLaunchRejected => {
                Self::ServerLaunchRejected
            }
        }
    }
}

// see NGG-178: mirrors DependencyInsightsRejection variant-for-variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcDependencyInsightsRefusal {
    InventoryIdentityMissing,
    InventoryStatusInvalid,
    BundleOverBudget,
    BundleOriginRejected,
    BundleDigestMismatch,
    ArchiveEntryPathRejected,
    ArchiveEntryOverCap,
    AdvisoryRecordInvalid,
    ManifestParseFailed,
    LockfileParseFailed,
    WorkspaceRootNotResolvable,
    OnlineScanDisabled,
    CorpusAbsent,
    CorpusStaleBeyondHorizon,
    CorpusSyncFailed,
    TokenRequiredButAbsent,
    RequestSuperseded,
    AdvisorySourceUnconfigured,
    EcosystemDisabled,
    EnabledEcosystemsNotCanonical,
    CorpusBudgetOutOfRange,
    SyncCadenceOutOfRange,
    UnsupportedSchemaVersion,
    PrivateSourceNotTransmittable,
    DependencyNameTooLong,
    ReleasePackageNameInvalid,
    ReleaseOriginRejected,
    ReleaseResponseOverCap,
    ReleasePayloadInvalid,
    ReleaseRequestFailed,
    ReleaseHttpStatusRejected,
    ReleaseRateLimited,
    BumpTargetNotNewer,
    LockfileNeedsResolver,
    LockfileFormatUnsupported,
    BumpPathNotAllowed,
    UsageScanOverCap,
    CooldownOutOfRange,
    LicenseExpressionInvalid,
    UsageQueryInvalid,
    BumpPlanInvalid,
    ManifestNotInInventory,
    ReleaseDataUnavailable,
}

impl From<&shared_errors::DependencyInsightsRejection> for IpcDependencyInsightsRefusal {
    fn from(reason: &shared_errors::DependencyInsightsRejection) -> Self {
        match reason {
            shared_errors::DependencyInsightsRejection::InventoryIdentityMissing { .. } => {
                Self::InventoryIdentityMissing
            }
            shared_errors::DependencyInsightsRejection::InventoryStatusInvalid { .. } => {
                Self::InventoryStatusInvalid
            }
            shared_errors::DependencyInsightsRejection::BundleOverBudget { .. } => {
                Self::BundleOverBudget
            }
            shared_errors::DependencyInsightsRejection::BundleOriginRejected { .. } => {
                Self::BundleOriginRejected
            }
            shared_errors::DependencyInsightsRejection::BundleDigestMismatch { .. } => {
                Self::BundleDigestMismatch
            }
            shared_errors::DependencyInsightsRejection::ArchiveEntryPathRejected { .. } => {
                Self::ArchiveEntryPathRejected
            }
            shared_errors::DependencyInsightsRejection::ArchiveEntryOverCap { .. } => {
                Self::ArchiveEntryOverCap
            }
            shared_errors::DependencyInsightsRejection::AdvisoryRecordInvalid { .. } => {
                Self::AdvisoryRecordInvalid
            }
            shared_errors::DependencyInsightsRejection::ManifestParseFailed { .. } => {
                Self::ManifestParseFailed
            }
            shared_errors::DependencyInsightsRejection::LockfileParseFailed { .. } => {
                Self::LockfileParseFailed
            }
            shared_errors::DependencyInsightsRejection::WorkspaceRootNotResolvable { .. } => {
                Self::WorkspaceRootNotResolvable
            }
            shared_errors::DependencyInsightsRejection::OnlineScanDisabled => {
                Self::OnlineScanDisabled
            }
            shared_errors::DependencyInsightsRejection::CorpusAbsent => Self::CorpusAbsent,
            shared_errors::DependencyInsightsRejection::CorpusStaleBeyondHorizon { .. } => {
                Self::CorpusStaleBeyondHorizon
            }
            shared_errors::DependencyInsightsRejection::CorpusSyncFailed { .. } => {
                Self::CorpusSyncFailed
            }
            shared_errors::DependencyInsightsRejection::TokenRequiredButAbsent { .. } => {
                Self::TokenRequiredButAbsent
            }
            shared_errors::DependencyInsightsRejection::RequestSuperseded { .. } => {
                Self::RequestSuperseded
            }
            shared_errors::DependencyInsightsRejection::AdvisorySourceUnconfigured { .. } => {
                Self::AdvisorySourceUnconfigured
            }
            shared_errors::DependencyInsightsRejection::EcosystemDisabled { .. } => {
                Self::EcosystemDisabled
            }
            shared_errors::DependencyInsightsRejection::EnabledEcosystemsNotCanonical => {
                Self::EnabledEcosystemsNotCanonical
            }
            shared_errors::DependencyInsightsRejection::CorpusBudgetOutOfRange { .. } => {
                Self::CorpusBudgetOutOfRange
            }
            shared_errors::DependencyInsightsRejection::SyncCadenceOutOfRange { .. } => {
                Self::SyncCadenceOutOfRange
            }
            shared_errors::DependencyInsightsRejection::UnsupportedSchemaVersion { .. } => {
                Self::UnsupportedSchemaVersion
            }
            shared_errors::DependencyInsightsRejection::PrivateSourceNotTransmittable {
                ..
            } => Self::PrivateSourceNotTransmittable,
            shared_errors::DependencyInsightsRejection::ReleasePackageNameInvalid { .. } => {
                Self::ReleasePackageNameInvalid
            }
            shared_errors::DependencyInsightsRejection::ReleaseOriginRejected { .. } => {
                Self::ReleaseOriginRejected
            }
            shared_errors::DependencyInsightsRejection::ReleaseResponseOverCap { .. } => {
                Self::ReleaseResponseOverCap
            }
            shared_errors::DependencyInsightsRejection::ReleasePayloadInvalid { .. } => {
                Self::ReleasePayloadInvalid
            }
            shared_errors::DependencyInsightsRejection::ReleaseRequestFailed { .. } => {
                Self::ReleaseRequestFailed
            }
            shared_errors::DependencyInsightsRejection::ReleaseHttpStatusRejected { .. } => {
                Self::ReleaseHttpStatusRejected
            }
            shared_errors::DependencyInsightsRejection::ReleaseRateLimited { .. } => {
                Self::ReleaseRateLimited
            }
            shared_errors::DependencyInsightsRejection::DependencyNameTooLong { .. } => {
                Self::DependencyNameTooLong
            }
            shared_errors::DependencyInsightsRejection::BumpTargetNotNewer { .. } => {
                Self::BumpTargetNotNewer
            }
            shared_errors::DependencyInsightsRejection::LockfileNeedsResolver { .. } => {
                Self::LockfileNeedsResolver
            }
            shared_errors::DependencyInsightsRejection::LockfileFormatUnsupported { .. } => {
                Self::LockfileFormatUnsupported
            }
            shared_errors::DependencyInsightsRejection::BumpPathNotAllowed { .. } => {
                Self::BumpPathNotAllowed
            }
            shared_errors::DependencyInsightsRejection::UsageScanOverCap => Self::UsageScanOverCap,
            shared_errors::DependencyInsightsRejection::CooldownOutOfRange { .. } => {
                Self::CooldownOutOfRange
            }
            shared_errors::DependencyInsightsRejection::LicenseExpressionInvalid { .. } => {
                Self::LicenseExpressionInvalid
            }
            shared_errors::DependencyInsightsRejection::UsageQueryInvalid { .. } => {
                Self::UsageQueryInvalid
            }
            shared_errors::DependencyInsightsRejection::BumpPlanInvalid { .. } => {
                Self::BumpPlanInvalid
            }
            shared_errors::DependencyInsightsRejection::ManifestNotInInventory { .. } => {
                Self::ManifestNotInInventory
            }
            shared_errors::DependencyInsightsRejection::ReleaseDataUnavailable { .. } => {
                Self::ReleaseDataUnavailable
            }
        }
    }
}

// see NGG-323: names which table a rule rejection came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcReviewOrderRuleSource {
    Global,
    RepositoryOverride,
}

impl From<&shared_errors::ReviewOrderRuleSource> for IpcReviewOrderRuleSource {
    fn from(table_source: &shared_errors::ReviewOrderRuleSource) -> Self {
        match table_source {
            shared_errors::ReviewOrderRuleSource::Global => Self::Global,
            shared_errors::ReviewOrderRuleSource::RepositoryOverride { .. } => {
                Self::RepositoryOverride
            }
        }
    }
}

// see NGG-323: mirrors ReviewOrderRulesRejection variant-for-variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcReviewOrderRulesRefusal {
    UnsupportedVersion,
    RelationWeightsNotCanonical,
    SignalWeightsNotCanonical,
    RelationWeightOutOfRange,
    SignalWeightOutOfRange,
    SignalWeightSignReversed,
    ScoreFloorsNotOrdered,
    StackSizeBoundsInvalid,
    SymbolFanoutOutOfRange,
    DerivationRuleCountExceeded,
    DerivationGlobRejected,
    OverrideCountExceeded,
    OverrideRepositoryRepeated,
    OverrideRepositoryInvalid,
}

impl From<&shared_errors::ReviewOrderRulesRejection> for IpcReviewOrderRulesRefusal {
    fn from(reason: &shared_errors::ReviewOrderRulesRejection) -> Self {
        match reason {
            shared_errors::ReviewOrderRulesRejection::UnsupportedVersion { .. } => {
                Self::UnsupportedVersion
            }
            shared_errors::ReviewOrderRulesRejection::RelationWeightsNotCanonical => {
                Self::RelationWeightsNotCanonical
            }
            shared_errors::ReviewOrderRulesRejection::SignalWeightsNotCanonical => {
                Self::SignalWeightsNotCanonical
            }
            shared_errors::ReviewOrderRulesRejection::RelationWeightOutOfRange { .. } => {
                Self::RelationWeightOutOfRange
            }
            shared_errors::ReviewOrderRulesRejection::SignalWeightOutOfRange { .. } => {
                Self::SignalWeightOutOfRange
            }
            shared_errors::ReviewOrderRulesRejection::SignalWeightSignReversed { .. } => {
                Self::SignalWeightSignReversed
            }
            shared_errors::ReviewOrderRulesRejection::ScoreFloorsNotOrdered { .. } => {
                Self::ScoreFloorsNotOrdered
            }
            shared_errors::ReviewOrderRulesRejection::StackSizeBoundsInvalid { .. } => {
                Self::StackSizeBoundsInvalid
            }
            shared_errors::ReviewOrderRulesRejection::SymbolFanoutOutOfRange { .. } => {
                Self::SymbolFanoutOutOfRange
            }
            shared_errors::ReviewOrderRulesRejection::DerivationRuleCountExceeded { .. } => {
                Self::DerivationRuleCountExceeded
            }
            shared_errors::ReviewOrderRulesRejection::DerivationGlobRejected { .. } => {
                Self::DerivationGlobRejected
            }
            shared_errors::ReviewOrderRulesRejection::OverrideCountExceeded { .. } => {
                Self::OverrideCountExceeded
            }
            shared_errors::ReviewOrderRulesRejection::OverrideRepositoryRepeated { .. } => {
                Self::OverrideRepositoryRepeated
            }
            shared_errors::ReviewOrderRulesRejection::OverrideRepositoryInvalid { .. } => {
                Self::OverrideRepositoryInvalid
            }
        }
    }
}

// see NGG-323: mirrors ReviewCaptureRejection variant-for-variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcReviewCaptureRefusal {
    ConnectionAccountChanged,
    ProviderKindMismatch,
    AccountScopeMismatch,
    RepositoryMismatch,
    ChangeRequestMismatch,
    NumberMismatch,
    NumberOutOfRange,
    BeforeFenceRepositoryMismatch,
    AfterFenceRepositoryMismatch,
    FenceChangedDuringCapture,
    HeadMoved,
    CandidateBaseUnavailable,
    GitlabDiffBaseUnavailable,
    DuplicatePath,
    LocalRepositoryRequired,
    LocalComparisonUnavailable,
    InventoryProtocolBytesExceeded,
    InventoryProviderTruncated,
    InventoryCursorRepeated,
    InventoryCountMismatch,
}

impl From<&shared_errors::ReviewCaptureRejection> for IpcReviewCaptureRefusal {
    fn from(reason: &shared_errors::ReviewCaptureRejection) -> Self {
        match reason {
            shared_errors::ReviewCaptureRejection::ConnectionAccountChanged => {
                Self::ConnectionAccountChanged
            }
            shared_errors::ReviewCaptureRejection::ProviderKindMismatch => {
                Self::ProviderKindMismatch
            }
            shared_errors::ReviewCaptureRejection::AccountScopeMismatch => {
                Self::AccountScopeMismatch
            }
            shared_errors::ReviewCaptureRejection::RepositoryMismatch => Self::RepositoryMismatch,
            shared_errors::ReviewCaptureRejection::ChangeRequestMismatch => {
                Self::ChangeRequestMismatch
            }
            shared_errors::ReviewCaptureRejection::NumberMismatch => Self::NumberMismatch,
            shared_errors::ReviewCaptureRejection::NumberOutOfRange => Self::NumberOutOfRange,
            shared_errors::ReviewCaptureRejection::BeforeFenceRepositoryMismatch => {
                Self::BeforeFenceRepositoryMismatch
            }
            shared_errors::ReviewCaptureRejection::AfterFenceRepositoryMismatch => {
                Self::AfterFenceRepositoryMismatch
            }
            shared_errors::ReviewCaptureRejection::FenceChangedDuringCapture => {
                Self::FenceChangedDuringCapture
            }
            shared_errors::ReviewCaptureRejection::HeadMoved => Self::HeadMoved,
            shared_errors::ReviewCaptureRejection::CandidateBaseUnavailable => {
                Self::CandidateBaseUnavailable
            }
            shared_errors::ReviewCaptureRejection::GitlabDiffBaseUnavailable => {
                Self::GitlabDiffBaseUnavailable
            }
            shared_errors::ReviewCaptureRejection::DuplicatePath => Self::DuplicatePath,
            shared_errors::ReviewCaptureRejection::LocalRepositoryRequired => {
                Self::LocalRepositoryRequired
            }
            shared_errors::ReviewCaptureRejection::LocalComparisonUnavailable => {
                Self::LocalComparisonUnavailable
            }
            shared_errors::ReviewCaptureRejection::InventoryProtocolBytesExceeded => {
                Self::InventoryProtocolBytesExceeded
            }
            shared_errors::ReviewCaptureRejection::InventoryProviderTruncated => {
                Self::InventoryProviderTruncated
            }
            shared_errors::ReviewCaptureRejection::InventoryCursorRepeated => {
                Self::InventoryCursorRepeated
            }
            shared_errors::ReviewCaptureRejection::InventoryCountMismatch => {
                Self::InventoryCountMismatch
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcBranchUpstreamRefusal {
    InvalidLocalBranch,
    InvalidTarget,
    LocalBranchMissing,
    TargetMissing,
    TargetNotCommit,
    RemoteMappingInvalid,
    OperationInProgress,
}

impl From<&shared_errors::BranchUpstreamRejection> for IpcBranchUpstreamRefusal {
    fn from(reason: &shared_errors::BranchUpstreamRejection) -> Self {
        match reason {
            shared_errors::BranchUpstreamRejection::InvalidLocalBranch => Self::InvalidLocalBranch,
            shared_errors::BranchUpstreamRejection::InvalidTarget => Self::InvalidTarget,
            shared_errors::BranchUpstreamRejection::LocalBranchMissing => Self::LocalBranchMissing,
            shared_errors::BranchUpstreamRejection::TargetMissing => Self::TargetMissing,
            shared_errors::BranchUpstreamRejection::TargetNotCommit => Self::TargetNotCommit,
            shared_errors::BranchUpstreamRejection::RemoteMappingInvalid => {
                Self::RemoteMappingInvalid
            }
            shared_errors::BranchUpstreamRejection::OperationInProgress => {
                Self::OperationInProgress
            }
        }
    }
}

// see NGG-2266: the IPC code stays busy; this names which busy refusal it was
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcBusyRefusal {
    RepositoryLease,
    OwnedRemoteData,
    RepositoryScope,
}

impl IpcBusyRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::RepositoryLease => "repository_lease_busy",
            Self::OwnedRemoteData => "owned_remote_data_busy",
            Self::RepositoryScope => "repository_scope_busy",
        }
    }
}

// see NGG-398: one variant per shared_errors::BranchHygieneRejection variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcBranchHygieneRefusal {
    BaseRefMalformed,
    BaseRefUnresolved,
    TooManyLocalBranches,
    TooManyWorktrees,
    ScanBoundOutOfRange,
    BranchDetectionRefused,
    RefNameNotUtf8,
}

impl From<&shared_errors::BranchHygieneRejection> for IpcBranchHygieneRefusal {
    fn from(reason: &shared_errors::BranchHygieneRejection) -> Self {
        match reason {
            shared_errors::BranchHygieneRejection::BaseRefMalformed => Self::BaseRefMalformed,
            shared_errors::BranchHygieneRejection::BaseRefUnresolved { .. } => {
                Self::BaseRefUnresolved
            }
            shared_errors::BranchHygieneRejection::TooManyLocalBranches { .. } => {
                Self::TooManyLocalBranches
            }
            shared_errors::BranchHygieneRejection::TooManyWorktrees { .. } => {
                Self::TooManyWorktrees
            }
            shared_errors::BranchHygieneRejection::ScanBoundOutOfRange { .. } => {
                Self::ScanBoundOutOfRange
            }
            shared_errors::BranchHygieneRejection::BranchDetectionRefused { .. } => {
                Self::BranchDetectionRefused
            }
            shared_errors::BranchHygieneRejection::RefNameNotUtf8 { .. } => Self::RefNameNotUtf8,
        }
    }
}

// see NGG-374: mirrors StackRejection variant-for-variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcStackRefusal {
    SchemaVersionUnsupported,
    StackIdEmpty,
    LandEmpty,
    LandTrunkUnavailable,
    LandHeadsOutsideTrunk,
    LandBindingMissing,
    ProviderBindingAmbiguous,
    ProviderBindingBaseMismatch,
    LandProviderUnsupported,
    LandPreviewStale,
    LandSourceRepositoryMismatch,
    TooManyNodes,
    TooManyEdges,
    DuplicateBranchName,
    TrunkListedAsNode,
    EdgeChildUnknown,
    DanglingParent,
    DuplicateEdge,
    ParentlessNode,
    PrimaryParentMissing,
    MultiplePrimaryParents,
    OverrideForkUnknown,
    OverrideChildNotForked,
    DuplicateOverride,
    ProviderBindingIncomplete,
    DuplicateChangeRequest,
    CycleDetected,
    EdgeForkNotAncestor,
    BranchInTwoStacks,
    PlanBranchInStack,
    ObservedTipMissing,
    BranchTipMissing,
    ExpectedTipMismatch,
    ForeignSchemaUnsupported,
    ForeignToolBusy,
    ForeignStateChanged,
    ForeignMembershipChoiceUnoffered,
    ForeignMembershipChoiceDuplicated,
    ForeignMembershipChoiceUnanswered,
    JoinMergeGateClosed,
    AncestryWalkBoundExceeded,
    TooManyLocalBranches,
    JoinRestackUnsupported,
    RestackMergeCommitUnsupported,
    RestackExternalSecondaryUnresolved,
    RestackPreviewStale,
    CheckedOutBranchDirty,
    CheckedOutBranchMissing,
    RestackNodeNotPaused,
    RestackResolutionUnfinished,
    RestackOperationFinished,
    RestackPauseHeadMoved,
    RestackBackupMissing,
    RestackBackupDiverged,
    RestackCarriedBranchAdvanced,
    ForkNotAncestorOfParentTip,
    ReparentSelfLoop,
    ReparentTargetBranchEmpty,
    ReparentRequiresMergedDetection,
    ObservedProviderItemsExceeded,
    ObservedChangeRequestMissing,
    ObservedProviderDuplicate,
    ObservedNativeStackRepositoryDuplicate,
    NativeStackCapabilityUnobserved,
    NativeChainCrossesRepositories,
    NativeChainOverrideIneligible,
    StackNavigationMarkersCorrupted,
    StackNavigationBodyTooLarge,
    StackNavigationBranchNameUnrenderable,
    StackNavigationPositionOutOfRange,
    StackNavigationJoinWithoutSecondaryParents,
    RepositoryIdentityMismatch,
    StackAlreadyExists,
    IncompleteOperationsBlockWrite,
    IncompleteOperationsBlockDelete,
    ReparentTargetBranchInvalid,
    ReparentTargetBranchNotFound,
    RestackCancelled,
    JoinGateBranchUnknown,
    RestackRestoreOperationUnfinished,
    RestackRestorePointMissing,
    RestackRestoreTipDiverged,
    RestackRestoreStackChanged,
    RestackRestoreOperationInFlight,
    RestackRestoreOperationMismatch,
    RestackRestoreBranchMissing,
    RestackSyntheticAnchorBoundExceeded,
    ReparentEdgeMismatch,
    ReparentDetectionMismatch,
    ReparentRecordedParentTipUnverifiable,
    ReparentParentBranchGoneUnmerged,
    CheckedOutBranchStale,
    StackCheckoutRefreshMainWorktree,
    StackCheckoutRefreshUntrackedCollision,
    StackCheckoutRefreshNothingStale,
    StackSubmissionNothingToSubmit,
    StackSubmissionPreviewStale,
    StackRecoveryPreviewStale,
    StackProviderBindingPreviewStale,
    StackSyncStale,
    StackSubmissionInterrupted,
    StackSubmissionProviderAccountUnavailable,
    StackSubmissionUnboundChangeRequest,
    StackSubmissionBaseUnavailable,
}

impl From<&shared_errors::StackRejection> for IpcStackRefusal {
    fn from(reason: &shared_errors::StackRejection) -> Self {
        match reason {
            shared_errors::StackRejection::SchemaVersionUnsupported { .. } => {
                Self::SchemaVersionUnsupported
            }
            shared_errors::StackRejection::StackIdEmpty => Self::StackIdEmpty,
            shared_errors::StackRejection::LandEmpty { .. } => Self::LandEmpty,
            shared_errors::StackRejection::LandTrunkUnavailable { .. } => {
                Self::LandTrunkUnavailable
            }
            shared_errors::StackRejection::LandHeadsOutsideTrunk { .. } => {
                Self::LandHeadsOutsideTrunk
            }
            shared_errors::StackRejection::LandBindingMissing { .. } => Self::LandBindingMissing,
            shared_errors::StackRejection::ProviderBindingAmbiguous { .. } => {
                Self::ProviderBindingAmbiguous
            }
            shared_errors::StackRejection::ProviderBindingBaseMismatch { .. } => {
                Self::ProviderBindingBaseMismatch
            }
            shared_errors::StackRejection::LandProviderUnsupported { .. } => {
                Self::LandProviderUnsupported
            }
            shared_errors::StackRejection::LandPreviewStale { .. } => Self::LandPreviewStale,
            shared_errors::StackRejection::LandSourceRepositoryMismatch { .. } => {
                Self::LandSourceRepositoryMismatch
            }
            shared_errors::StackRejection::TooManyNodes { .. } => Self::TooManyNodes,
            shared_errors::StackRejection::TooManyEdges { .. } => Self::TooManyEdges,
            shared_errors::StackRejection::DuplicateBranchName { .. } => Self::DuplicateBranchName,
            shared_errors::StackRejection::TrunkListedAsNode { .. } => Self::TrunkListedAsNode,
            shared_errors::StackRejection::EdgeChildUnknown { .. } => Self::EdgeChildUnknown,
            shared_errors::StackRejection::DanglingParent { .. } => Self::DanglingParent,
            shared_errors::StackRejection::DuplicateEdge { .. } => Self::DuplicateEdge,
            shared_errors::StackRejection::ParentlessNode { .. } => Self::ParentlessNode,
            shared_errors::StackRejection::PrimaryParentMissing { .. } => {
                Self::PrimaryParentMissing
            }
            shared_errors::StackRejection::MultiplePrimaryParents { .. } => {
                Self::MultiplePrimaryParents
            }
            shared_errors::StackRejection::OverrideForkUnknown { .. } => Self::OverrideForkUnknown,
            shared_errors::StackRejection::OverrideChildNotForked { .. } => {
                Self::OverrideChildNotForked
            }
            shared_errors::StackRejection::DuplicateOverride { .. } => Self::DuplicateOverride,
            shared_errors::StackRejection::ProviderBindingIncomplete { .. } => {
                Self::ProviderBindingIncomplete
            }
            shared_errors::StackRejection::DuplicateChangeRequest { .. } => {
                Self::DuplicateChangeRequest
            }
            shared_errors::StackRejection::CycleDetected { .. } => Self::CycleDetected,
            shared_errors::StackRejection::EdgeForkNotAncestor { .. } => Self::EdgeForkNotAncestor,
            shared_errors::StackRejection::BranchInTwoStacks { .. } => Self::BranchInTwoStacks,
            shared_errors::StackRejection::PlanBranchInStack { .. } => Self::PlanBranchInStack,
            shared_errors::StackRejection::ObservedTipMissing { .. } => Self::ObservedTipMissing,
            shared_errors::StackRejection::BranchTipMissing { .. } => Self::BranchTipMissing,
            shared_errors::StackRejection::ExpectedTipMismatch { .. } => Self::ExpectedTipMismatch,
            shared_errors::StackRejection::ForeignSchemaUnsupported { .. } => {
                Self::ForeignSchemaUnsupported
            }
            shared_errors::StackRejection::ForeignToolBusy { .. } => Self::ForeignToolBusy,
            shared_errors::StackRejection::ForeignStateChanged { .. } => Self::ForeignStateChanged,
            shared_errors::StackRejection::ForeignMembershipChoiceUnoffered { .. } => {
                Self::ForeignMembershipChoiceUnoffered
            }
            shared_errors::StackRejection::ForeignMembershipChoiceDuplicated { .. } => {
                Self::ForeignMembershipChoiceDuplicated
            }
            shared_errors::StackRejection::ForeignMembershipChoiceUnanswered { .. } => {
                Self::ForeignMembershipChoiceUnanswered
            }
            shared_errors::StackRejection::JoinMergeGateClosed { .. } => Self::JoinMergeGateClosed,
            shared_errors::StackRejection::AncestryWalkBoundExceeded { .. } => {
                Self::AncestryWalkBoundExceeded
            }
            shared_errors::StackRejection::TooManyLocalBranches { .. } => {
                Self::TooManyLocalBranches
            }
            shared_errors::StackRejection::JoinRestackUnsupported { .. } => {
                Self::JoinRestackUnsupported
            }
            shared_errors::StackRejection::RestackMergeCommitUnsupported { .. } => {
                Self::RestackMergeCommitUnsupported
            }
            shared_errors::StackRejection::RestackExternalSecondaryUnresolved { .. } => {
                Self::RestackExternalSecondaryUnresolved
            }
            shared_errors::StackRejection::RestackPreviewStale { .. } => Self::RestackPreviewStale,
            shared_errors::StackRejection::CheckedOutBranchDirty { .. } => {
                Self::CheckedOutBranchDirty
            }
            shared_errors::StackRejection::CheckedOutBranchMissing { .. } => {
                Self::CheckedOutBranchMissing
            }
            shared_errors::StackRejection::RestackNodeNotPaused { .. } => {
                Self::RestackNodeNotPaused
            }
            shared_errors::StackRejection::RestackResolutionUnfinished { .. } => {
                Self::RestackResolutionUnfinished
            }
            shared_errors::StackRejection::RestackOperationFinished { .. } => {
                Self::RestackOperationFinished
            }
            shared_errors::StackRejection::RestackPauseHeadMoved { .. } => {
                Self::RestackPauseHeadMoved
            }
            shared_errors::StackRejection::RestackBackupMissing { .. } => {
                Self::RestackBackupMissing
            }
            shared_errors::StackRejection::RestackBackupDiverged { .. } => {
                Self::RestackBackupDiverged
            }
            shared_errors::StackRejection::RestackCarriedBranchAdvanced { .. } => {
                Self::RestackCarriedBranchAdvanced
            }
            shared_errors::StackRejection::ForkNotAncestorOfParentTip { .. } => {
                Self::ForkNotAncestorOfParentTip
            }
            shared_errors::StackRejection::ReparentSelfLoop { .. } => Self::ReparentSelfLoop,
            shared_errors::StackRejection::ReparentTargetBranchEmpty { .. } => {
                Self::ReparentTargetBranchEmpty
            }
            shared_errors::StackRejection::ReparentRequiresMergedDetection { .. } => {
                Self::ReparentRequiresMergedDetection
            }
            shared_errors::StackRejection::ObservedProviderItemsExceeded { .. } => {
                Self::ObservedProviderItemsExceeded
            }
            shared_errors::StackRejection::ObservedChangeRequestMissing { .. } => {
                Self::ObservedChangeRequestMissing
            }
            shared_errors::StackRejection::ObservedProviderDuplicate { .. } => {
                Self::ObservedProviderDuplicate
            }
            shared_errors::StackRejection::ObservedNativeStackRepositoryDuplicate { .. } => {
                Self::ObservedNativeStackRepositoryDuplicate
            }
            shared_errors::StackRejection::NativeStackCapabilityUnobserved { .. } => {
                Self::NativeStackCapabilityUnobserved
            }
            shared_errors::StackRejection::NativeChainCrossesRepositories { .. } => {
                Self::NativeChainCrossesRepositories
            }
            shared_errors::StackRejection::NativeChainOverrideIneligible { .. } => {
                Self::NativeChainOverrideIneligible
            }
            shared_errors::StackRejection::StackNavigationMarkersCorrupted { .. } => {
                Self::StackNavigationMarkersCorrupted
            }
            shared_errors::StackRejection::StackNavigationBodyTooLarge { .. } => {
                Self::StackNavigationBodyTooLarge
            }
            shared_errors::StackRejection::StackNavigationBranchNameUnrenderable { .. } => {
                Self::StackNavigationBranchNameUnrenderable
            }
            shared_errors::StackRejection::StackNavigationPositionOutOfRange { .. } => {
                Self::StackNavigationPositionOutOfRange
            }
            shared_errors::StackRejection::StackNavigationJoinWithoutSecondaryParents {
                ..
            } => Self::StackNavigationJoinWithoutSecondaryParents,
            shared_errors::StackRejection::RepositoryIdentityMismatch { .. } => {
                Self::RepositoryIdentityMismatch
            }
            shared_errors::StackRejection::StackAlreadyExists { .. } => Self::StackAlreadyExists,
            shared_errors::StackRejection::IncompleteOperationsBlockWrite { .. } => {
                Self::IncompleteOperationsBlockWrite
            }
            shared_errors::StackRejection::IncompleteOperationsBlockDelete { .. } => {
                Self::IncompleteOperationsBlockDelete
            }
            shared_errors::StackRejection::ReparentTargetBranchInvalid { .. } => {
                Self::ReparentTargetBranchInvalid
            }
            shared_errors::StackRejection::ReparentTargetBranchNotFound { .. } => {
                Self::ReparentTargetBranchNotFound
            }
            shared_errors::StackRejection::RestackCancelled { .. } => Self::RestackCancelled,
            shared_errors::StackRejection::JoinGateBranchUnknown { .. } => {
                Self::JoinGateBranchUnknown
            }
            shared_errors::StackRejection::RestackRestoreOperationUnfinished { .. } => {
                Self::RestackRestoreOperationUnfinished
            }
            shared_errors::StackRejection::RestackRestorePointMissing { .. } => {
                Self::RestackRestorePointMissing
            }
            shared_errors::StackRejection::RestackRestoreTipDiverged { .. } => {
                Self::RestackRestoreTipDiverged
            }
            shared_errors::StackRejection::RestackRestoreStackChanged { .. } => {
                Self::RestackRestoreStackChanged
            }
            shared_errors::StackRejection::RestackRestoreOperationInFlight { .. } => {
                Self::RestackRestoreOperationInFlight
            }
            shared_errors::StackRejection::RestackRestoreOperationMismatch { .. } => {
                Self::RestackRestoreOperationMismatch
            }
            shared_errors::StackRejection::RestackRestoreBranchMissing { .. } => {
                Self::RestackRestoreBranchMissing
            }
            shared_errors::StackRejection::RestackSyntheticAnchorBoundExceeded { .. } => {
                Self::RestackSyntheticAnchorBoundExceeded
            }
            shared_errors::StackRejection::ReparentEdgeMismatch { .. } => {
                Self::ReparentEdgeMismatch
            }
            shared_errors::StackRejection::ReparentDetectionMismatch { .. } => {
                Self::ReparentDetectionMismatch
            }
            shared_errors::StackRejection::ReparentRecordedParentTipUnverifiable { .. } => {
                Self::ReparentRecordedParentTipUnverifiable
            }
            shared_errors::StackRejection::ReparentParentBranchGoneUnmerged { .. } => {
                Self::ReparentParentBranchGoneUnmerged
            }
            shared_errors::StackRejection::CheckedOutBranchStale { .. } => {
                Self::CheckedOutBranchStale
            }
            shared_errors::StackRejection::StackCheckoutRefreshMainWorktree { .. } => {
                Self::StackCheckoutRefreshMainWorktree
            }
            shared_errors::StackRejection::StackCheckoutRefreshUntrackedCollision { .. } => {
                Self::StackCheckoutRefreshUntrackedCollision
            }
            shared_errors::StackRejection::StackCheckoutRefreshNothingStale { .. } => {
                Self::StackCheckoutRefreshNothingStale
            }
            shared_errors::StackRejection::StackSubmissionNothingToSubmit { .. } => {
                Self::StackSubmissionNothingToSubmit
            }
            shared_errors::StackRejection::StackSubmissionPreviewStale { .. } => {
                Self::StackSubmissionPreviewStale
            }
            shared_errors::StackRejection::StackRecoveryPreviewStale { .. } => {
                Self::StackRecoveryPreviewStale
            }
            shared_errors::StackRejection::StackProviderBindingPreviewStale { .. } => {
                Self::StackProviderBindingPreviewStale
            }
            shared_errors::StackRejection::StackSyncStale { .. } => Self::StackSyncStale,
            shared_errors::StackRejection::StackSubmissionInterrupted { .. } => {
                Self::StackSubmissionInterrupted
            }
            shared_errors::StackRejection::StackSubmissionProviderAccountUnavailable { .. } => {
                Self::StackSubmissionProviderAccountUnavailable
            }
            shared_errors::StackRejection::StackSubmissionBaseUnavailable { .. } => {
                Self::StackSubmissionBaseUnavailable
            }
            shared_errors::StackRejection::StackSubmissionUnboundChangeRequest { .. } => {
                Self::StackSubmissionUnboundChangeRequest
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcSavedPrViewRefusal {
    NotOwnedByAccount,
    DuplicateInOrder,
    OrderIncomplete,
    OrderTooLarge,
    AccountLimitReached,
}

impl From<&shared_errors::SavedPrViewRejection> for IpcSavedPrViewRefusal {
    fn from(reason: &shared_errors::SavedPrViewRejection) -> Self {
        match reason {
            shared_errors::SavedPrViewRejection::NotOwnedByAccount { .. } => {
                Self::NotOwnedByAccount
            }
            shared_errors::SavedPrViewRejection::DuplicateInOrder { .. } => Self::DuplicateInOrder,
            shared_errors::SavedPrViewRejection::OrderIncomplete { .. } => Self::OrderIncomplete,
            shared_errors::SavedPrViewRejection::OrderTooLarge { .. } => Self::OrderTooLarge,
            shared_errors::SavedPrViewRejection::AccountLimitReached { .. } => {
                Self::AccountLimitReached
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcStashRefusal {
    NoLocalChanges,
    IndexOutOfRange,
    ConflictsOnApply,
    LocalChangesWouldBeOverwritten,
    IntentToAddEntry,
    MissingIdentity,
    EntryMoved,
}

impl From<&shared_errors::StashMutationRefusal> for IpcStashRefusal {
    fn from(reason: &shared_errors::StashMutationRefusal) -> Self {
        match reason {
            shared_errors::StashMutationRefusal::NoLocalChanges => Self::NoLocalChanges,
            shared_errors::StashMutationRefusal::IndexOutOfRange { .. } => Self::IndexOutOfRange,
            shared_errors::StashMutationRefusal::ConflictsOnApply { .. } => Self::ConflictsOnApply,
            shared_errors::StashMutationRefusal::LocalChangesWouldBeOverwritten { .. } => {
                Self::LocalChangesWouldBeOverwritten
            }
            shared_errors::StashMutationRefusal::IntentToAddEntry { .. } => Self::IntentToAddEntry,
            shared_errors::StashMutationRefusal::MissingIdentity => Self::MissingIdentity,
            shared_errors::StashMutationRefusal::EntryMoved { .. } => Self::EntryMoved,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcSubmoduleUrlRefusal {
    Missing,
    Rejected,
    UnsupportedForm,
}

impl From<&shared_errors::SubmoduleUrlRefusal> for IpcSubmoduleUrlRefusal {
    fn from(reason: &shared_errors::SubmoduleUrlRefusal) -> Self {
        match reason {
            shared_errors::SubmoduleUrlRefusal::Missing => Self::Missing,
            shared_errors::SubmoduleUrlRefusal::Rejected => Self::Rejected,
            shared_errors::SubmoduleUrlRefusal::UnsupportedForm => Self::UnsupportedForm,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcSubmoduleRemovalRefusal {
    GitmodulesSectionMissing,
}

impl From<&shared_errors::SubmoduleRemovalRefusal> for IpcSubmoduleRemovalRefusal {
    fn from(reason: &shared_errors::SubmoduleRemovalRefusal) -> Self {
        match reason {
            shared_errors::SubmoduleRemovalRefusal::GitmodulesSectionMissing => {
                Self::GitmodulesSectionMissing
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcSubtreeMutationRefusal {
    PrefixAbsolute,
    PrefixEscapesRoot,
    PrefixAlreadyExists,
    PrefixIsSubmodule,
    PrefixTrailingSlash,
    PrefixContainsBackslash,
    PrefixNegatesPathspec,
    PrefixComponentIsSymlink,
    WorkingTreeUnavailable,
    UrlRejected,
    UrlUnsupportedForm,
    RefInvalid,
    UnbornHead,
    OperationInProgress,
    DirtyWorktree,
    NoPriorSubtree,
    HistoryIncomplete,
    MissingIdentity,
    SplitCommitMissing,
    GitmodulesUnreadable,
}

impl From<&shared_errors::SubtreeMutationRefusal> for IpcSubtreeMutationRefusal {
    fn from(reason: &shared_errors::SubtreeMutationRefusal) -> Self {
        match reason {
            shared_errors::SubtreeMutationRefusal::PrefixAbsolute => Self::PrefixAbsolute,
            shared_errors::SubtreeMutationRefusal::PrefixEscapesRoot => Self::PrefixEscapesRoot,
            shared_errors::SubtreeMutationRefusal::PrefixAlreadyExists => Self::PrefixAlreadyExists,
            shared_errors::SubtreeMutationRefusal::PrefixIsSubmodule => Self::PrefixIsSubmodule,
            shared_errors::SubtreeMutationRefusal::PrefixTrailingSlash => Self::PrefixTrailingSlash,
            shared_errors::SubtreeMutationRefusal::PrefixContainsBackslash => {
                Self::PrefixContainsBackslash
            }
            shared_errors::SubtreeMutationRefusal::PrefixNegatesPathspec => {
                Self::PrefixNegatesPathspec
            }
            shared_errors::SubtreeMutationRefusal::PrefixComponentIsSymlink => {
                Self::PrefixComponentIsSymlink
            }
            shared_errors::SubtreeMutationRefusal::WorkingTreeUnavailable => {
                Self::WorkingTreeUnavailable
            }
            shared_errors::SubtreeMutationRefusal::UrlRejected => Self::UrlRejected,
            shared_errors::SubtreeMutationRefusal::UrlUnsupportedForm => Self::UrlUnsupportedForm,
            shared_errors::SubtreeMutationRefusal::RefInvalid => Self::RefInvalid,
            shared_errors::SubtreeMutationRefusal::UnbornHead => Self::UnbornHead,
            shared_errors::SubtreeMutationRefusal::OperationInProgress => Self::OperationInProgress,
            shared_errors::SubtreeMutationRefusal::DirtyWorktree => Self::DirtyWorktree,
            shared_errors::SubtreeMutationRefusal::NoPriorSubtree => Self::NoPriorSubtree,
            shared_errors::SubtreeMutationRefusal::HistoryIncomplete => Self::HistoryIncomplete,
            shared_errors::SubtreeMutationRefusal::MissingIdentity => Self::MissingIdentity,
            shared_errors::SubtreeMutationRefusal::SplitCommitMissing => Self::SplitCommitMissing,
            shared_errors::SubtreeMutationRefusal::GitmodulesUnreadable => {
                Self::GitmodulesUnreadable
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcSubtreeTrailerRefusal {
    PrefixEmpty,
    PrefixAbsolute,
    PrefixEscapesRoot,
    SplitCommitInvalid,
    MainlineCommitInvalid,
    DirNotUtf8,
    RemoteInvalid,
}

impl From<&shared_errors::SubtreeTrailerRejection> for IpcSubtreeTrailerRefusal {
    fn from(reason: &shared_errors::SubtreeTrailerRejection) -> Self {
        match reason {
            shared_errors::SubtreeTrailerRejection::PrefixEmpty => Self::PrefixEmpty,
            shared_errors::SubtreeTrailerRejection::PrefixAbsolute => Self::PrefixAbsolute,
            shared_errors::SubtreeTrailerRejection::PrefixEscapesRoot => Self::PrefixEscapesRoot,
            shared_errors::SubtreeTrailerRejection::SplitCommitInvalid => Self::SplitCommitInvalid,
            shared_errors::SubtreeTrailerRejection::MainlineCommitInvalid => {
                Self::MainlineCommitInvalid
            }
            shared_errors::SubtreeTrailerRejection::DirNotUtf8 => Self::DirNotUtf8,
            shared_errors::SubtreeTrailerRejection::RemoteInvalid => Self::RemoteInvalid,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcWorktreeRefusal {
    LockRefused,
    LockedByAgent,
    OccupiedByAgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcPullRequestStartRefusal {
    DisconnectedAccount,
    RemoteNotLinked,
    UnsupportedHost,
    MissingDefaultBranch,
    DefaultBranch,
    StaleRemoteBranch,
}

impl From<&shared_errors::PullRequestStartRejection> for IpcPullRequestStartRefusal {
    fn from(reason: &shared_errors::PullRequestStartRejection) -> Self {
        match reason {
            shared_errors::PullRequestStartRejection::DisconnectedAccount => {
                Self::DisconnectedAccount
            }
            shared_errors::PullRequestStartRejection::RemoteNotLinked => Self::RemoteNotLinked,
            shared_errors::PullRequestStartRejection::UnsupportedHost => Self::UnsupportedHost,
            shared_errors::PullRequestStartRejection::MissingDefaultBranch => {
                Self::MissingDefaultBranch
            }
            shared_errors::PullRequestStartRejection::DefaultBranch => Self::DefaultBranch,
            shared_errors::PullRequestStartRejection::StaleRemoteBranch => Self::StaleRemoteBranch,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcBranchIntegrationRefusal {
    InvalidPair,
    Stale,
    NonFastForward,
    CheckedOutElsewhere,
    DirtyTarget,
    DirtySource,
    Locked,
    MergeCommitReplay,
    Empty,
}

impl From<&shared_errors::BranchIntegrationRejection> for IpcBranchIntegrationRefusal {
    fn from(reason: &shared_errors::BranchIntegrationRejection) -> Self {
        match reason {
            shared_errors::BranchIntegrationRejection::InvalidPair => Self::InvalidPair,
            shared_errors::BranchIntegrationRejection::Stale { .. } => Self::Stale,
            shared_errors::BranchIntegrationRejection::NonFastForward { .. } => {
                Self::NonFastForward
            }
            shared_errors::BranchIntegrationRejection::CheckedOutElsewhere { .. } => {
                Self::CheckedOutElsewhere
            }
            shared_errors::BranchIntegrationRejection::DirtyTarget { .. } => Self::DirtyTarget,
            shared_errors::BranchIntegrationRejection::DirtySource { .. } => Self::DirtySource,
            shared_errors::BranchIntegrationRejection::Locked { .. } => Self::Locked,
            shared_errors::BranchIntegrationRejection::MergeCommitReplay => Self::MergeCommitReplay,
            shared_errors::BranchIntegrationRejection::Empty => Self::Empty,
        }
    }
}

fn agent_run_micro_vm_refusal(
    reason: &shared_errors::AgentRunError,
) -> Option<shared_errors::MicroVmRefusal> {
    match reason {
        shared_errors::AgentRunError::IsolationUnavailable { micro_vm_refusal, .. } => {
            *micro_vm_refusal
        }
        _ => None,
    }
}

pub fn refusal(error: &shared_errors::Error) -> Option<IpcRefusal> {
    match error {
        shared_errors::Error::ConflictAgentRefused { reason } => {
            Some(IpcRefusal::ConflictAgent { reason: reason.into() })
        }
        shared_errors::Error::AgentBus { reason } => {
            Some(IpcRefusal::AgentBus { reason: reason.into() })
        }
        shared_errors::Error::AgentRun { reason } => Some(IpcRefusal::AgentRun {
            reason: reason.into(),
            micro_vm_refusal: agent_run_micro_vm_refusal(reason),
        }),
        shared_errors::Error::AgentTooling { reason } => {
            Some(IpcRefusal::AgentTooling { reason: reason.into() })
        }
        shared_errors::Error::Flow {
            reason: shared_errors::FlowRejection::AgentRunFailed { .. },
        } => Some(IpcRefusal::FlowAgentRunFailed),
        shared_errors::Error::Dispatch { source, .. } => refusal(source),
        shared_errors::Error::ReviewPrecomputeFailed { source, .. } => refusal(source),
        shared_errors::Error::SavedPrView { reason } => {
            Some(IpcRefusal::SavedPrView { reason: reason.into() })
        }
        shared_errors::Error::StashMutationRefused { reason, .. } => {
            Some(IpcRefusal::Stash { reason: reason.into() })
        }
        shared_errors::Error::SubmoduleUrlUnusable { reason, .. } => {
            Some(IpcRefusal::SubmoduleUrl { reason: reason.into() })
        }
        shared_errors::Error::SubmoduleRemovalRefused { reason, .. } => {
            Some(IpcRefusal::SubmoduleRemoval { reason: reason.into() })
        }
        shared_errors::Error::SubtreeMutationRefused { reason, .. } => {
            Some(IpcRefusal::SubtreeMutation { reason: reason.into() })
        }
        shared_errors::Error::SubtreeTrailerMalformed { reason, .. } => {
            Some(IpcRefusal::SubtreeTrailer { reason: reason.into() })
        }
        shared_errors::Error::WorktreeLockRefused { .. } => {
            Some(IpcRefusal::Worktree { reason: IpcWorktreeRefusal::LockRefused })
        }
        shared_errors::Error::WorktreeLockedByAgent { .. } => {
            Some(IpcRefusal::Worktree { reason: IpcWorktreeRefusal::LockedByAgent })
        }
        shared_errors::Error::WorktreeOccupiedByAgent { .. } => {
            Some(IpcRefusal::Worktree { reason: IpcWorktreeRefusal::OccupiedByAgent })
        }
        shared_errors::Error::ReviewRepository { reason } => {
            Some(IpcRefusal::ReviewRepository { reason: reason.into() })
        }
        shared_errors::Error::PullRequestStart { reason } => {
            Some(IpcRefusal::PullRequestStart { reason: reason.into() })
        }
        shared_errors::Error::ReviewCapture { reason } => {
            Some(IpcRefusal::ReviewCapture { reason: reason.into() })
        }
        shared_errors::Error::ReviewOrderRules { table_source, reason } => {
            Some(IpcRefusal::ReviewOrderRules {
                table_source: table_source.into(),
                reason: reason.into(),
            })
        }
        shared_errors::Error::DependencyInsights { reason } => {
            Some(IpcRefusal::DependencyInsights { reason: reason.into() })
        }
        shared_errors::Error::Stack { reason } => Some(IpcRefusal::Stack { reason: reason.into() }),
        shared_errors::Error::StackCheckoutRefreshFailed {
            path,
            completed_paths,
            untouched_paths,
            ..
        } => Some(IpcRefusal::StackCheckoutRefreshFailed {
            completed_paths: Box::new(completed_paths.clone()),
            failed_path: Box::new(path.clone()),
            untouched_paths: Box::new(untouched_paths.clone()),
        }),
        shared_errors::Error::BranchHygiene { reason } => {
            Some(IpcRefusal::BranchHygiene { reason: reason.into() })
        }
        shared_errors::Error::BranchUpstreamRefused { reason, .. } => {
            Some(IpcRefusal::BranchUpstream { reason: reason.into() })
        }
        shared_errors::Error::BranchIntegration { reason } => {
            Some(IpcRefusal::BranchIntegration { reason: reason.into() })
        }
        shared_errors::Error::RepositoryLeaseBusy { .. } => {
            Some(IpcRefusal::Busy { reason: IpcBusyRefusal::RepositoryLease })
        }
        shared_errors::Error::OwnedRemoteDataBusy => {
            Some(IpcRefusal::Busy { reason: IpcBusyRefusal::OwnedRemoteData })
        }
        shared_errors::Error::RepositoryScopeBusy => {
            Some(IpcRefusal::Busy { reason: IpcBusyRefusal::RepositoryScope })
        }
        shared_errors::Error::LeaseSettlement { .. } => None,
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcReviewRepositoryBudget {
    TransferBytes,
    DiskBytes,
    ObjectCount,
    ObjectBytes,
    TreeEntries,
    TreeDepth,
    RepositoryCount,
    ConcurrentPreparations,
    ProtocolBytes,
}

impl From<&shared_errors::ReviewRepositoryBudget> for IpcReviewRepositoryBudget {
    fn from(resource: &shared_errors::ReviewRepositoryBudget) -> Self {
        match resource {
            shared_errors::ReviewRepositoryBudget::TransferBytes => Self::TransferBytes,
            shared_errors::ReviewRepositoryBudget::DiskBytes => Self::DiskBytes,
            shared_errors::ReviewRepositoryBudget::ObjectCount => Self::ObjectCount,
            shared_errors::ReviewRepositoryBudget::ObjectBytes => Self::ObjectBytes,
            shared_errors::ReviewRepositoryBudget::TreeEntries => Self::TreeEntries,
            shared_errors::ReviewRepositoryBudget::TreeDepth => Self::TreeDepth,
            shared_errors::ReviewRepositoryBudget::RepositoryCount => Self::RepositoryCount,
            shared_errors::ReviewRepositoryBudget::ConcurrentPreparations => {
                Self::ConcurrentPreparations
            }
            shared_errors::ReviewRepositoryBudget::ProtocolBytes => Self::ProtocolBytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum IpcReviewRepositoryRefusal {
    InvalidHost,
    InvalidRemoteId,
    InvalidLocator,
    OriginMismatch,
    UnsafeTransport,
    UnsafeDirectory,
    IdentityMismatch,
    CredentialUnavailable,
    Offline,
    FetchRefused,
    MissingCommit,
    DeadlineExceeded,
    Interrupted,
    CorruptRepository,
    PreparationPanicked,
    StorageUnavailable,
    PinnedQuotaExceeded,
    OverBudget { resource: IpcReviewRepositoryBudget },
}

impl From<&shared_errors::ReviewRepositoryRejection> for IpcReviewRepositoryRefusal {
    fn from(reason: &shared_errors::ReviewRepositoryRejection) -> Self {
        match reason {
            shared_errors::ReviewRepositoryRejection::InvalidHost => Self::InvalidHost,
            shared_errors::ReviewRepositoryRejection::InvalidRemoteId => Self::InvalidRemoteId,
            shared_errors::ReviewRepositoryRejection::InvalidLocator => Self::InvalidLocator,
            shared_errors::ReviewRepositoryRejection::OriginMismatch => Self::OriginMismatch,
            shared_errors::ReviewRepositoryRejection::UnsafeTransport => Self::UnsafeTransport,
            shared_errors::ReviewRepositoryRejection::UnsafeDirectory => Self::UnsafeDirectory,
            shared_errors::ReviewRepositoryRejection::IdentityMismatch => Self::IdentityMismatch,
            shared_errors::ReviewRepositoryRejection::CredentialUnavailable => {
                Self::CredentialUnavailable
            }
            shared_errors::ReviewRepositoryRejection::Offline => Self::Offline,
            shared_errors::ReviewRepositoryRejection::FetchRefused => Self::FetchRefused,
            shared_errors::ReviewRepositoryRejection::MissingCommit => Self::MissingCommit,
            shared_errors::ReviewRepositoryRejection::DeadlineExceeded => Self::DeadlineExceeded,
            shared_errors::ReviewRepositoryRejection::Interrupted => Self::Interrupted,
            shared_errors::ReviewRepositoryRejection::CorruptRepository => Self::CorruptRepository,
            shared_errors::ReviewRepositoryRejection::PreparationPanicked => {
                Self::PreparationPanicked
            }
            shared_errors::ReviewRepositoryRejection::StorageUnavailable => {
                Self::StorageUnavailable
            }
            shared_errors::ReviewRepositoryRejection::PinnedQuotaExceeded => {
                Self::PinnedQuotaExceeded
            }
            shared_errors::ReviewRepositoryRejection::OverBudget { resource } => {
                Self::OverBudget { resource: resource.into() }
            }
        }
    }
}
