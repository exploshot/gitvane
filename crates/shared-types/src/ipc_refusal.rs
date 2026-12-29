use serde::{Deserialize, Serialize};

macro_rules! ipc_refusal {
    ($name:ident, $source:ident { $($variant:ident $({ $($fields:tt)* })?),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name {
            $($variant,)+
        }

        impl From<&shared_errors::$source> for $name {
            fn from(reason: &shared_errors::$source) -> Self {
                match reason {
                    $(shared_errors::$source::$variant $({ $($fields)* })? => Self::$variant,)+
                }
            }
        }
    };
    ($name:ident, $source:ident, codes { $($variant:ident $({ $($fields:tt)* })? => $code:literal),+ $(,)? }) => {
        ipc_refusal!($name, $source { $($variant $({ $($fields)* })?,)+ });

        impl $name {
            pub fn code(self) -> &'static str {
                match self {
                    $(Self::$variant => $code,)+
                }
            }
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum IpcRefusal {
    RevertFile {
        reason: IpcRevertFileRefusal,
    },
    Undo {
        reason: IpcUndoRefusal,
        #[serde(rename = "publishedRemotes", default, skip_serializing_if = "Vec::is_empty")]
        remotes: Vec<String>,
    },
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
    Release {
        reason: shared_errors::ReleaseRejection,
    },
    Switch {
        reason: shared_errors::SwitchMutationRefusal,
    },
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
    LfsDownload {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        reason: IpcLfsDownloadRefusal,
    },
    Bisect {
        reason: IpcBisectRefusal,
    },
}

impl IpcRefusal {
    pub fn matches_code(&self, code: &str) -> bool {
        match self {
            Self::RevertFile { .. } => code == "revert_file_refused",
            Self::Undo { .. } => code == "undo_refused",
            Self::ConflictAgent { .. } => code == "conflict_agent_refused",
            Self::AgentBus { reason } => code == reason.code(),
            Self::AgentRun { reason, micro_vm_refusal } => {
                code == reason.code()
                    && (micro_vm_refusal.is_none()
                        || *reason == IpcAgentRunRefusal::IsolationUnavailable)
            }
            Self::AgentTooling { reason } => code == reason.code(),
            Self::Release { .. } => code == "release_refused",
            Self::FlowAgentRunFailed => code == "flow_agent_run_failed",
            Self::Switch { .. } => code == "switch_mutation_refused",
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
            Self::Bisect { .. } => code == "bisect_refused",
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
            Self::LfsDownload { reason, .. } => code == reason.code(),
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

ipc_refusal!(IpcAgentBusRefusal, AgentBusRejection, codes {
    UnknownPrincipal => "agent_bus_unknown_principal",
    UnknownThread => "agent_bus_unknown_thread",
    GrantDenied => "agent_bus_grant_denied",
    MailboxRefused => "agent_bus_mailbox_refused",
    MailboxHeld => "agent_bus_mailbox_held",
    QueueFull => "agent_bus_queue_full",
    SubscriptionCapacity => "agent_bus_subscription_capacity",
    DuplicateKeyConflict => "agent_bus_duplicate_key_conflict",
    BodyTooLarge => "agent_bus_body_too_large",
    InvalidBody => "agent_bus_invalid_body",
    InvalidReference => "agent_bus_invalid_reference",
    RateLimited => "agent_bus_rate_limited",
    HopLimit => "agent_bus_hop_limit",
    LeaseLost => "agent_bus_lease_lost",
    ClaimExpired => "agent_bus_claim_expired",
    ClockRegression => "agent_bus_clock_regression",
    CursorExpired => "agent_bus_cursor_expired",
    StorageUnavailable => "agent_bus_storage_unavailable",
    NetworkMountRefused => "agent_bus_network_mount_refused",
    GuiOwnerBusy => "agent_bus_gui_owner_busy",
});

ipc_refusal!(IpcAgentRunRefusal, AgentRunError, codes {
    EnvironmentConfigurationInvalid => "agent_environment_configuration_invalid",
    EnvironmentConfigurationVersion => "agent_environment_configuration_version",
    EnvironmentRepositoryUnavailable => "agent_environment_repository_unavailable",
    EnvironmentSetupUnsupported => "agent_environment_setup_unsupported",
    EnvironmentSetupFailed => "agent_environment_setup_failed",
    EnvironmentSetupTimedOut => "agent_environment_setup_timed_out",
    EnvironmentNetworkUnavailable => "agent_environment_network_unavailable",
    EnvironmentNetworkApprovalMismatch => "agent_environment_network_approval_mismatch",
    EnvironmentLayerUnavailable => "agent_environment_layer_unavailable",
    EnvironmentRestoreUnavailable => "agent_environment_restore_unavailable",
    EnvironmentOverlayUnavailable => "agent_environment_overlay_unavailable",
    GuestRuntimeSetupFailed { .. } => "agent_guest_runtime_setup_failed",
    InvalidRequest { .. } => "agent_run_invalid_request",
    InvalidRequestField { .. } => "agent_run_invalid_request_field",
    ModelRequired => "agent_run_model_required",
    NotFound { .. } => "agent_run_not_found",
    InvalidTransition { .. } => "agent_run_invalid_transition",
    RevisionConflict { .. } => "agent_run_revision_conflict",
    AlreadyAdmitted { .. } => "agent_run_already_admitted",
    StepConflict { .. } => "agent_run_step_conflict",
    Capacity => "agent_run_capacity",
    PoolCooling => "agent_run_pool_cooling",
    PoolNoAccounts => "agent_run_pool_no_accounts",
    AccountCredentialUnavailable => "agent_run_account_credential_unavailable",
    SubscriptionRefreshFailed => "agent_run_subscription_refresh_failed",
    LimitAttemptsExhausted { .. } => "agent_run_limit_attempts_exhausted",
    PoolBindingCapExceeded { .. } => "agent_run_pool_binding_cap_exceeded",
    IsolationUnavailable { .. } => "agent_run_isolation_unavailable",
    FilteredWorktreeUnavailable { .. } => "agent_run_filtered_worktree_unavailable",
    SessionUnavailable { .. } => "agent_run_session_unavailable",
    LeaseOccupied { .. } => "agent_run_lease_occupied",
    LeaseFenced { .. } => "agent_run_lease_fenced",
    CredentialInChanges => "agent_run_changes_hold_token",
    NestedRepositoryInChanges => "agent_run_changes_hold_repository",
    AntigravityGuestOutdated => "agent_run_antigravity_guest_outdated",
    AntigravityTermsUnconfirmed => "agent_run_antigravity_terms_unconfirmed",
    VmSignInRequired { .. } => "agent_run_vm_sign_in_required",
    VmSignInsInUse { .. } => "agent_run_vm_sign_ins_in_use",
    WorktreeChanged { .. } => "agent_run_worktree_changed",
    RunnerLost { .. } => "agent_run_runner_lost",
    RunFailed { .. } => "agent_run_failed",
    InputUnavailable { .. } => "agent_run_input_unavailable",
    ArtifactReferenceRequired { .. } => "agent_run_artifact_reference_required",
    OutputTerminalMissing { .. } => "agent_run_output_terminal_missing",
    NoOutput { .. } => "agent_run_no_output",
    OutputInvalid { .. } => "agent_run_output_invalid",
    OutputUnread { .. } => "agent_run_output_unread",
    OutputRetentionCapacity => "agent_run_output_retention_capacity",
    StopUnconfirmed { .. } => "agent_run_stop_unconfirmed",
    Persistence => "agent_run_persistence",
    RandomUnavailable => "agent_run_random_unavailable",
    RunsNotAllowed { .. } => "agent_run_runs_not_allowed",
    ChoiceRequired { .. } => "agent_run_choice_required",
    ForkConfirmationRequired { .. } => "agent_run_fork_confirmation_required",
});

ipc_refusal!(IpcAgentToolingRefusal, AgentToolingRejection, codes {
    Denied => "agent_tooling_denied",
    RetrievalWithDocumentEdge => "agent_tooling_retrieval_with_document_edge",
    StaleGrant => "agent_tooling_stale_grant",
    TimedOut => "agent_tooling_timed_out",
    Cancelled => "agent_tooling_cancelled",
    RejectedResult => "agent_tooling_rejected_result",
    PathRejected => "agent_tooling_path_rejected",
    OidRejected => "agent_tooling_oid_rejected",
    RangeRejected => "agent_tooling_range_rejected",
    ModelRejected => "agent_tooling_model_rejected",
    ModelUnavailable => "agent_tooling_model_unavailable",
    LimitExceeded => "agent_tooling_limit_exceeded",
    ProtocolRejected => "agent_tooling_protocol_rejected",
    HostProfileRequired => "agent_tooling_host_profile_required",
    HostKeyCredentialInvalid => "agent_tooling_host_key_credential_invalid",
    HostKeyProgramUnsupported => "agent_tooling_host_key_program_unsupported",
    HostKeyConfigurationRejected => "agent_tooling_host_key_configuration_rejected",
    StreamRejected { .. } => "agent_tooling_stream_rejected",
    ServerActivationRejected => "agent_tooling_server_activation_rejected",
    ServerLaunchRejected => "agent_tooling_server_launch_rejected",
    CallNotWaiting => "agent_tooling_call_not_waiting",
    KeyAccountAnswerRequired => "agent_tooling_key_account_answer_required",
});

ipc_refusal!(IpcDependencyInsightsRefusal, DependencyInsightsRejection {
    InventoryIdentityMissing { .. },
    InventoryStatusInvalid { .. },
    BundleOverBudget { .. },
    BundleOriginRejected { .. },
    BundleDigestMismatch { .. },
    ArchiveEntryPathRejected { .. },
    ArchiveEntryOverCap { .. },
    AdvisoryRecordInvalid { .. },
    ManifestParseFailed { .. },
    LockfileParseFailed { .. },
    WorkspaceRootNotResolvable { .. },
    OnlineScanDisabled,
    CorpusAbsent,
    CorpusStaleBeyondHorizon { .. },
    CorpusSyncFailed { .. },
    RequestSuperseded { .. },
    EcosystemDisabled { .. },
    EnabledEcosystemsNotCanonical,
    CorpusBudgetOutOfRange { .. },
    SyncCadenceOutOfRange { .. },
    UnsupportedSchemaVersion { .. },
    PrivateSourceNotTransmittable { .. },
    DependencyNameTooLong { .. },
    ReleasePackageNameInvalid { .. },
    ReleaseOriginRejected { .. },
    ReleaseResponseOverCap { .. },
    ReleasePayloadInvalid { .. },
    ReleaseRequestFailed { .. },
    ReleaseHttpStatusRejected { .. },
    ReleaseRateLimited { .. },
    BumpTargetNotNewer { .. },
    LockfileNeedsResolver { .. },
    BumpPathNotAllowed { .. },
    UsageScanOverCap,
    CooldownOutOfRange { .. },
    LicenseExpressionInvalid { .. },
    UsageQueryInvalid { .. },
    BumpPlanInvalid { .. },
    ManifestNotInInventory { .. },
    ReleaseDataUnavailable { .. },
});

ipc_refusal!(IpcReviewOrderRuleSource, ReviewOrderRuleSource {
    Global,
    RepositoryOverride { .. },
});

ipc_refusal!(IpcReviewOrderRulesRefusal, ReviewOrderRulesRejection {
    UnsupportedVersion { .. },
    RelationWeightsNotCanonical,
    SignalWeightsNotCanonical,
    RelationWeightOutOfRange { .. },
    SignalWeightOutOfRange { .. },
    SignalWeightSignReversed { .. },
    ScoreFloorsNotOrdered { .. },
    StackSizeBoundsInvalid { .. },
    SymbolFanoutOutOfRange { .. },
    DerivationRuleCountExceeded { .. },
    DerivationGlobRejected { .. },
    OverrideCountExceeded { .. },
    OverrideRepositoryRepeated { .. },
    OverrideRepositoryInvalid { .. },
});

ipc_refusal!(
    IpcReviewCaptureRefusal,
    ReviewCaptureRejection {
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
);

ipc_refusal!(
    IpcBranchUpstreamRefusal,
    BranchUpstreamRejection {
        InvalidLocalBranch,
        InvalidTarget,
        LocalBranchMissing,
        TargetMissing,
        TargetNotCommit,
        RemoteMappingInvalid,
        OperationInProgress,
    }
);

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

ipc_refusal!(IpcLfsDownloadRefusal, LfsDownloadRefusal, codes {
    EndpointNotHttps => "lfs_download_endpoint_not_https",
    EndpointInvalid => "lfs_download_endpoint_invalid",
    RepositoryNamesOtherServer => "lfs_download_repository_names_other_server",
    SshNeedsAccount => "lfs_download_ssh_needs_account",
    NoRemote => "lfs_download_no_remote",
    NotAPointer => "lfs_download_not_a_pointer",
    TooLarge => "lfs_download_too_large",
    NotOnServer => "lfs_download_not_on_server",
    SignInRefused => "lfs_download_sign_in_refused",
    AccessRefused => "lfs_download_access_refused",
    RateLimited => "lfs_download_rate_limited",
    AnswerInvalid => "lfs_download_answer_invalid",
    StorageNeedsConsent => "lfs_download_storage_needs_consent",
    RepositoryServerInside => "lfs_download_repository_server_inside",
    StorageAddressRefused => "lfs_download_storage_address_refused",
    StorageHeadersRefused => "lfs_download_storage_headers_refused",
    StorageRefused => "lfs_download_storage_refused",
    ContentMismatch => "lfs_download_content_mismatch",
    TimedOut => "lfs_download_timed_out",
    Unreachable => "lfs_download_unreachable",
    AlreadyRunning => "lfs_download_already_running",
    TooManyWaiting => "lfs_download_too_many_waiting",
    StoreUnsafe => "lfs_download_store_unsafe",
    StoreFull => "lfs_download_store_full",
    LeftListNotKept => "lfs_download_left_list_not_kept",
    RemoteNeedsConsent => "lfs_download_remote_needs_consent",
    RemoteInsideNeedsConsent => "lfs_download_remote_inside_needs_consent",
    RemoteWorkspace => "lfs_download_remote_workspace",
    SettingsUnreadable => "lfs_download_settings_unreadable",
    TransferUnsupported => "lfs_download_transfer_unsupported",
    AddressNotAllowed => "lfs_download_address_not_allowed",
    SignInUnsupported => "lfs_download_sign_in_unsupported",
});

ipc_refusal!(IpcBranchHygieneRefusal, BranchHygieneRejection {
    BaseRefMalformed,
    BaseRefUnresolved { .. },
    TooManyLocalBranches { .. },
    TooManyWorktrees { .. },
    ScanBoundOutOfRange { .. },
    BranchDetectionRefused { .. },
    RefNameNotUtf8 { .. },
});

ipc_refusal!(IpcStackRefusal, StackRejection {
    SchemaVersionUnsupported { .. },
    StackIdEmpty,
    LandEmpty { .. },
    LandTrunkUnavailable { .. },
    LandHeadsOutsideTrunk { .. },
    LandBindingMissing { .. },
    ProviderBindingAmbiguous { .. },
    ProviderBindingBaseMismatch { .. },
    LandProviderUnsupported { .. },
    LandPreviewStale { .. },
    LandSourceRepositoryMismatch { .. },
    LandChecksPending { .. },
    LandLayerConflicts { .. },
    LandLayerNotOnTrunk { .. },
    LandLayerCarriesLower { .. },
    TooManyNodes { .. },
    TooManyEdges { .. },
    DuplicateBranchName { .. },
    TrunkListedAsNode { .. },
    EdgeChildUnknown { .. },
    DanglingParent { .. },
    DuplicateEdge { .. },
    ParentlessNode { .. },
    PrimaryParentMissing { .. },
    MultiplePrimaryParents { .. },
    OverrideForkUnknown { .. },
    OverrideChildNotForked { .. },
    DuplicateOverride { .. },
    ProviderBindingIncomplete { .. },
    DuplicateChangeRequest { .. },
    CycleDetected { .. },
    EdgeForkNotAncestor { .. },
    BranchInTwoStacks { .. },
    PlanBranchInStack { .. },
    ObservedTipMissing { .. },
    BranchTipMissing { .. },
    ExpectedTipMismatch { .. },
    ForeignSchemaUnsupported { .. },
    ForeignToolBusy { .. },
    ForeignStateChanged { .. },
    ForeignMembershipChoiceUnoffered { .. },
    ForeignMembershipChoiceDuplicated { .. },
    ForeignMembershipChoiceUnanswered { .. },
    AncestryWalkBoundExceeded { .. },
    TooManyLocalBranches { .. },
    JoinRestackUnsupported { .. },
    RestackMergeCommitUnsupported { .. },
    RestackExternalSecondaryUnresolved { .. },
    RestackTrunkBehind { .. },
    RestackMergedLayerChanged { .. },
    LandWriteNotListed { .. },
    LandStopped { .. },
    LandMergedPastQueue { .. },
    LandQueueRemoved { .. },
    LayerNotMergedAtBottom { .. },
    RestackPreviewStale { .. },
    CheckedOutBranchDirty { .. },
    CheckedOutBranchMarkedChanges { .. },
    CheckedOutBranchMissing { .. },
    RestackNodeNotPaused { .. },
    RestackResolutionUnfinished { .. },
    RestackOperationFinished { .. },
    RestackPauseHeadMoved { .. },
    RestackBackupMissing { .. },
    RestackBackupDiverged { .. },
    RestackCarriedBranchAdvanced { .. },
    ForkNotAncestorOfParentTip { .. },
    ReparentSelfLoop { .. },
    ReparentTargetBranchEmpty { .. },
    ReparentRequiresMergedDetection { .. },
    ObservedProviderItemsExceeded { .. },
    ObservedChangeRequestMissing { .. },
    ObservedProviderDuplicate { .. },
    ObservedNativeStackRepositoryDuplicate { .. },
    NativeStackCapabilityUnobserved { .. },
    NativeChainCrossesRepositories { .. },
    NativeChainOverrideIneligible { .. },
    StackNavigationMarkersCorrupted { .. },
    RepositoryIdentityMismatch { .. },
    StackAlreadyExists { .. },
    IncompleteOperationsBlockWrite { .. },
    IncompleteOperationsBlockDelete { .. },
    ReparentTargetBranchInvalid { .. },
    ReparentTargetBranchNotFound { .. },
    RestackCancelled { .. },
    JoinGateBranchUnknown { .. },
    RestackRestoreOperationUnfinished { .. },
    RestackRestorePointMissing { .. },
    RestackRestoreTipDiverged { .. },
    RestackRestoreStackChanged { .. },
    RestackRestoreOperationInFlight { .. },
    RestackRestoreOperationMismatch { .. },
    RestackRestoreBranchMissing { .. },
    RestackSyntheticAnchorBoundExceeded { .. },
    ReparentEdgeMismatch { .. },
    ReparentDetectionMismatch { .. },
    ReparentRecordedParentTipUnverifiable { .. },
    ReparentParentBranchGoneUnmerged { .. },
    CheckedOutBranchStale { .. },
    StackCheckoutRefreshMainWorktree { .. },
    StackCheckoutRefreshUntrackedCollision { .. },
    StackCheckoutRefreshNothingStale { .. },
    StackSubmissionNothingToSubmit { .. },
    StackSubmissionPreviewStale { .. },
    StackRecoveryPreviewStale { .. },
    StackProviderBindingPreviewStale { .. },
    StackSyncStale { .. },
    StackSubmissionInterrupted { .. },
    StackSubmissionProviderAccountUnavailable { .. },
    StackSubmissionUnboundChangeRequest { .. },
    StackSubmissionBaseUnavailable { .. },
    StackSubmissionRemoteAhead { .. },
    StackSubmissionAmbiguousChangeRequest { .. },
});

ipc_refusal!(IpcSavedPrViewRefusal, SavedPrViewRejection {
    NotOwnedByAccount { .. },
    DuplicateInOrder { .. },
    OrderIncomplete { .. },
    OrderTooLarge { .. },
    AccountLimitReached { .. },
});

ipc_refusal!(IpcStashRefusal, StashMutationRefusal {
    NoLocalChanges,
    IndexOutOfRange { .. },
    ConflictsOnApply { .. },
    LocalChangesWouldBeOverwritten { .. },
    IntentToAddEntry { .. },
    MarkedFilesChanged { .. },
    UnsavedFilesInUntrackedFolder { .. },
    UntrackedFilesReplaced { .. },
    UntrackedFilesAlreadyTracked { .. },
    RenamedFileChanged { .. },
    PathsConflicted { .. },
    PathsNotSeparable { .. },
    UntrackedNotIncluded { .. },
    FilesChangedWhileSaved { .. },
    EntryMoved { .. },
});

ipc_refusal!(IpcSubmoduleUrlRefusal, SubmoduleUrlRefusal { Missing, Rejected, UnsupportedForm });

ipc_refusal!(IpcSubmoduleRemovalRefusal, SubmoduleRemovalRefusal { GitmodulesSectionMissing });

ipc_refusal!(
    IpcSubtreeMutationRefusal,
    SubtreeMutationRefusal {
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
        UrlCredentials,
        UrlUnconfirmed,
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
);

ipc_refusal!(
    IpcSubtreeTrailerRefusal,
    SubtreeTrailerRejection {
        PrefixEmpty,
        PrefixAbsolute,
        PrefixEscapesRoot,
        SplitCommitInvalid,
        MainlineCommitInvalid,
        DirNotUtf8,
        RemoteInvalid,
    }
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcWorktreeRefusal {
    LockRefused,
    LockedByAgent,
    OccupiedByAgent,
}

ipc_refusal!(
    IpcPullRequestStartRefusal,
    PullRequestStartRejection {
        DisconnectedAccount,
        RemoteNotLinked,
        RemoteAmbiguous,
        UnsupportedHost,
        MissingDefaultBranch,
        DefaultBranch,
        StaleRemoteBranch,
    }
);

ipc_refusal!(IpcBranchIntegrationRefusal, BranchIntegrationRejection {
    InvalidPair,
    Stale { .. },
    NonFastForward { .. },
    CheckedOutElsewhere { .. },
    DirtyTarget { .. },
    DirtySource { .. },
    Locked { .. },
    MergeCommitReplay,
    Empty,
});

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
        shared_errors::Error::Release { reason } => {
            Some(IpcRefusal::Release { reason: reason.clone() })
        }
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
        shared_errors::Error::Dispatch { source, .. }
        | shared_errors::Error::DiscardInterrupted { primary: source, .. } => refusal(source),
        shared_errors::Error::ReviewPrecomputeFailed { source, .. } => refusal(source),
        shared_errors::Error::SavedPrView { reason } => {
            Some(IpcRefusal::SavedPrView { reason: reason.into() })
        }
        shared_errors::Error::SwitchMutationRefused { reason, .. } => {
            Some(IpcRefusal::Switch { reason: reason.clone() })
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
        shared_errors::Error::RevertFileRefused { reason, .. } => {
            Some(IpcRefusal::RevertFile { reason: reason.into() })
        }
        shared_errors::Error::LfsDownload { host, reason } => {
            Some(IpcRefusal::LfsDownload { host: host.clone(), reason: reason.into() })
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
        shared_errors::Error::Undo { reason } => Some(IpcRefusal::Undo {
            reason: reason.into(),
            remotes: match reason {
                shared_errors::UndoRejection::NeedsConfirmation { remotes } => remotes.clone(),
                _ => Vec::new(),
            },
        }),
        shared_errors::Error::BranchIntegration { reason } => {
            Some(IpcRefusal::BranchIntegration { reason: reason.into() })
        }
        shared_errors::Error::Bisect { reason } => {
            Some(IpcRefusal::Bisect { reason: reason.into() })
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
            shared_errors::ReviewRepositoryRejection::OriginMismatch { .. } => Self::OriginMismatch,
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

ipc_refusal!(IpcBisectRefusal, BisectRejection {
    SameCommit,
    Swapped,
    Unrelated,
    NothingToTest,
    AlreadyRunning,
    NotRunning,
    CommitMoved,
    NothingToTakeBack,
    LocalChanges { .. },
    WithoutCheckout,
    InvalidTerms,
    Git { .. },
    RunUnconfirmed,
    RunRequiresOwnWorktree,
    TooManyPossibleCommits,
});

ipc_refusal!(
    IpcRevertFileRefusal,
    RevertFileRefusal {
        LocalChanges,
        StagedChanges,
        Occupied,
        UnsupportedMode,
        Unchanged,
        UnsafePath,
        LfsDownloadRequired,
        LfsDamaged,
        UnsupportedFilter,
        InsideRepository,
        TooLarge,
    }
);

ipc_refusal!(IpcUndoRefusal, UndoRejection {
    NothingToUndo,
    NothingToRedo,
    RefMoved { .. },
    OperationInProgress,
    LocalChanges { .. },
    CheckedOutElsewhere { .. },
    Interrupted { .. },
    ObjectsMissing,
    UnsupportedFormat { .. },
    EntryChanged,
    NeedsConfirmation { .. },
    UnsupportedEffect { .. },
    DeletionNotRecordable { .. },
    DeletedWithoutUndo { .. },
});
