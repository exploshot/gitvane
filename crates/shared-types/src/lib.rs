pub mod account_registry;
pub mod advisory_severity;
pub mod ai_help;
pub mod automatic_fetch;
pub mod commit_suggestion;
pub mod explain;
pub use ai_help::{
    AI_HELP_MAX_ANSWER_BYTES, AI_HELP_MAX_MATERIAL_BYTES, AI_HELP_MAX_PER_FILE_BYTES,
    AI_HELP_MAX_QUESTION_BYTES, AI_HELP_REQUEST_TIMEOUT_SECONDS, AI_HELP_TEST_QUESTION,
    AiHelpAccountIdentity, AiHelpConsentState, AiHelpFunction, AiHelpModelAssignment,
    AiHelpProblem, AiHelpService, AiHelpServiceIdentity, AiHelpSettings, CodeMeaningChoice,
    MaterialOmission, MaterialShortenReason, OmittedMaterial, ShortenedMaterial,
    StoredAiHelpConsent,
};
pub mod automatic_review;
mod merge_recovery;
pub mod split_changes;
pub use merge_recovery::{MergeRecoveryState, MergeRecoveryToken};

pub use account_registry::{
    ACCOUNT_REGISTRY_DIR_PREFIX, ACCOUNT_REGISTRY_SCHEMA_VERSION, AccountCredentialReference,
    AccountId, AccountProfile, AccountRegistry, AccountSelection, AccountToolKind,
    RemoteRepositoryKey, RepositoryAccountOverride, ToolAccountSelection, canonical_forge_host,
};

pub mod agent_bus;
pub mod agent_history;
pub mod agent_lease;
pub mod agent_run_changes;
pub mod agent_run_metrics;
pub mod agent_runtime;
pub mod companion;
pub mod conflict_agent;
mod cvss4;
mod cvss4_scores;
pub mod relay_space;
pub mod review_target;
pub use conflict_agent::{
    ConflictAgentBundle, ConflictAgentDraft, ConflictAgentLane, ConflictAgentNodeIdentity,
    ConflictAgentPath, ConflictAgentProposal, ConflictAgentStages,
};
pub use relay_space::{OperationSpan, QuotaClaim, SpaceDevice, SpaceRole, SpaceStatus};
pub mod agent_tooling;
pub mod app_update;
pub mod flow;
pub mod gitvane_account;
pub mod guest_artifact;
pub mod guest_manifest;
pub mod guest_package;
pub mod host_program;
pub mod microvm;
pub mod model_pool_history;
pub mod multiplan;
pub mod notifications;
pub mod package_versions;
pub mod preview;
pub mod preview_backend;
pub mod preview_images;
pub mod preview_recipe;
pub mod preview_services;
pub mod profile_writer;
pub mod release_flow;
pub mod user_guest_layer;
pub use agent_bus::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
pub use agent_runtime::{
    AgentContextRef, AgentRun, AgentRunEvent, AgentRunId, AgentRunInput, AgentRunOutput,
    AgentRunPage, AgentRunRequest, AgentRunStep, AgentWorktreeOwner, BoundedText, IsolationClass,
    RunAttempt, RunFailure, RunGroupId, RunKind, RunState, RunStepKind, RunStepState, RunTerminal,
    WorktreeDisposition, WorktreeId,
};
pub use agent_tooling::{
    AgentProposalDraftRef, AgentRole, AgentStreamEvent, CliSessionId, GitVaneTool, LimitKind,
    LimitSignal, McpServerActivation, McpServerStatus, ModelLane, PositiveTimestamp, ResetTime,
    RoleToolTemplate, RunToolGrant, RunToolGrantPreview, SavedToolApproval, ToolApproval,
    ToolApprovalScope, ToolCallInput, ToolCallOutput, ToolCallRecord, ToolDecision,
    ToolDecisionSource, ToolGrantPreviewDecision, ToolingConfigurationStatus,
};
pub use microvm::{
    EgressDenyReason, EgressHost, EventBytes, GuestArchitecture, GuestExit, MicroVmState,
    SessionDescription, SessionEvent, TeardownReport,
};
mod agent_worktree_lease;
pub use agent_worktree_lease::{AgentLeaseStatus, AgentWorktreeLease};
pub mod check_outcome;
pub mod child_environment;
pub mod cli_artifact;
pub mod daemon_artifact;
pub mod daemon_bootstrap;
pub mod daemon_probe;
mod dropped_entity_change;
pub mod sidecar_manifest;
pub use dropped_entity_change::{DroppedEntityChange, NewDroppedEntityChange};

mod commit_index;
pub use commit_index::{CommitIndexStatus, CommitRange, HistoryIndexStatus};
pub use repository_insights::{
    ChangelogEntry, ChangelogGroup, ChangelogReport, GraphDateBin, GraphDateMap,
    GraphDateMapOutcome, GraphDateSelection, GraphDateSelectionOutcome, GraphHeatMetric,
    GraphHeatPoint, GraphHeatRange, GraphHeatRangeOutcome, GraphInsightUnavailableReason,
};
pub mod overlap;
pub use overlap::{
    ChangedFileRanges, ChangedLineRange, OverlapRelation, OverlapTruncated, OverlapUnavailable,
    OverlapUnavailableReason, WorktreeChangedRanges, WorktreeOverlap, WorktreeOverlapReport,
};

pub mod ipc_refusal;
pub mod pull_request_change_size;
pub mod pull_request_fact_presence;
pub use repository_insights::{
    DurationSample, PrInsightsUnavailableReason, PrSizeBand, RepositoryPrInsights,
    RepositoryPrInsightsState, SizeReviewRounds,
};
pub mod forge_repository;
pub mod remote_catalog;
pub mod remote_clone;
pub mod remote_codec;
pub mod remote_connect;
pub mod remote_consent;
pub mod remote_events;
pub mod remote_host_specs;
pub mod remote_leases;
pub mod remote_path;
pub mod remote_protocol;
pub mod remote_workers;
#[cfg(unix)]
pub mod resource_trust;
mod validated_string;

pub mod bisect;
pub mod ci_runs;
pub mod endpoint;
pub mod history_purge;
pub mod history_reorder;
pub mod local_agent_review;
pub mod local_checks;
pub mod local_merge;
pub mod local_review;
pub mod local_review_threads;
pub mod recent_repositories;
pub mod repository_insights;
pub mod repository_unavailable;
pub use repository_insights::{
    MessageAvailability, MessageInsights, MessageUnavailableReason, MessageWarning, TicketPosition,
};
pub mod jira_outbox;
pub mod outbox;
pub mod pull_request_issue_links;
pub mod pull_request_snapshot;
pub mod review_marks;

pub use endpoint::{RepositoryEndpoint, parse_repository_endpoint, repository_endpoint_uri};
pub use local_checks::*;
pub use local_merge::{
    LocalMergeRefusal, LocalMergeStrategy, MergeLocalPullRequestOutcome,
    MergeLocalPullRequestRequest,
};
pub use local_review::{
    AdvanceLocalPullRequestHeadRequest, CreateLocalPullRequestRequest, LocalCommitOid,
    LocalPullRequestAdvanceOutcome, LocalPullRequestAdvanceRefusal, LocalPullRequestCreateOutcome,
    LocalPullRequestCreateRefusal, LocalPullRequestDiff, LocalPullRequestDiffRefusal,
    LocalPullRequestId, LocalPullRequestRecord, LocalPullRequestRevisionOid,
    LocalPullRequestSource, LocalPullRequestState, LocalRepositoryIdentity,
    LocalReviewUnreadableCause, ReadLocalPullRequestDiffOutcome, ReadLocalPullRequestDiffRequest,
};
pub use local_review_threads::{
    CreateLocalReviewThreadRequest, ListLocalReviewThreadsRequest, LocalReviewAnchorOutcome,
    LocalReviewAuthor, LocalReviewComment, LocalReviewProjectionFailure, LocalReviewThread,
    LocalReviewThreadListOutcome, LocalReviewThreadListing, LocalReviewThreadMutation,
    LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal, ReplyLocalReviewThreadRequest,
    ResolveLocalReviewThreadRequest, UNREADABLE_PLACE,
};

pub mod identity;

pub use identity::{RepositoryIdentity, RepositoryIdentityError};
pub use repository_insights::{
    CiCheckAttempt, CiCheckTrend, CiDurationPoint, CiHeadDuration, CiInsightDiagnostic, CiInsights,
    CiInsightsReport, CiInsightsUnavailableReason, CiSlowJob,
};
pub use repository_unavailable::RepositoryUnavailableReason;

pub mod pr_query;
pub mod provider;
mod pull;
pub mod pull_request_inbox;
pub mod pull_request_ipc;
pub mod review_draft_ipc;
pub mod saved_pr_view_ipc;
pub mod team_document;
pub mod team_membership;

pub use pr_query::{
    PR_QUERY_EMPTY_GROUP, PR_QUERY_MAX_CLAUSES, PR_QUERY_MAX_DEPTH, PR_QUERY_MAX_LABEL_BYTES,
    PR_QUERY_MAX_TEXT_BYTES, PrQuery, PrQueryRange, PrQueryReview, PrQueryState,
};
pub use pull::{PullOutcome, PullPolicy, PullRefusalReason, PullRequest, PullStatus, PullTarget};
pub use pull_request_inbox::{
    ConditionalValidatorRecord, DASHBOARD_RECENT_PR_MAX_PAGES, DASHBOARD_RECENT_PR_WINDOW_DAYS,
    MAX_CONDITIONAL_ACCOUNT_SCOPE_BYTES, MAX_CONDITIONAL_REQUEST_KEY_BYTES,
    MAX_CONDITIONAL_VALIDATOR_BYTES, MAX_CONDITIONAL_VALIDATORS, MAX_PR_INBOX_PAGES_PER_BUCKET,
    MIN_PR_INBOX_LIST_LIMIT, PR_INBOX_LIST_LIMIT, PR_INBOX_STATE_SCOPES, PrInboxAccountState,
    PrInboxAccountStatus, PrInboxBucket, PrInboxFilter, PrInboxListRequest, PrInboxPage,
    PrInboxPollOutcome, PrInboxRow, PrInboxStateCounts, PrInboxStateScope, PrInboxSyncSummary,
    SavedPrInboxFilterDto, SavedPrInboxFilterInput, SavedPrInboxFilterPage,
    SavedPrInboxFilterRejectionDto,
};
pub use pull_request_ipc::{
    MAX_AVATAR_URL_BYTES, MAX_PULL_REQUEST_PAGE_SIZE, MIN_PULL_REQUEST_PAGE_SIZE,
    NormalizedPullRequest, PULL_REQUEST_LIST_LIMIT, PrCacheFreshness, PrPageResponse,
    PrReviewDecision, PrStaleReason, PrSyncStatus, PrSyncSummary, PullRequestDisplay,
    PullRequestLabelDisplay, PullRequestMergeability, PullRequestReviewerDisplay,
    PullRequestReviewerDisplayKind, PullRequestReviewerDisplayState,
};
pub use review_draft_ipc::{
    AnchorContextHashRequest, AnchorStateDto, DraftCommentAnchorOutcome, DraftCommentDto,
    ReconcileReviewDraftAnchorsResponse, ReconcileReviewDraftSubmissionOutcome, ReviewDraftDto,
    ReviewDraftReconciliationStatus, ReviewDraftVerdictDto, SaveReviewDraftRequest,
    SubmitReviewDraftReceipt, SubmitReviewDraftRequest,
};
pub use saved_pr_view_ipc::{
    SAVED_PR_VIEW_LIST_LIMIT, SAVED_PR_VIEW_MATCH_LIMIT, SavedPrViewDto, SavedPrViewInput,
    SavedPrViewMatchPreview, SavedPrViewOrigin, SavedPrViewPage, SavedPrViewRejectionDto,
    SavedPrViewRejectionReason, SavedPrViewResultRow, SavedPrViewResults,
};
pub use team_document::MAX_TEAM_DOCUMENT_BYTES;
pub use team_membership::{
    MAX_TEAM_IDENTIFIER_BYTES, MAX_VIEWER_TEAMS, PrTeamMembershipStatus,
    PrTeamMembershipUnavailableReason, ViewerTeam, ViewerTeams, ViewerTeamsOutcome,
};
pub mod recovery;

pub mod repository_agent_choice;
pub mod repository_command_options;
pub mod repository_configuration;
pub mod repository_settings;
pub mod settings_id;
pub mod settings_schema;
pub mod text_safety;

pub use repository_agent_choice::{
    RepositoryAgentChoice, StoredForkRunConfirmation, StoredRepositoryAgentChoice,
};
pub use repository_command_options::RepositoryCommandOptions;
pub use repository_settings::RepositorySettings;

pub use repository_configuration::{
    ConfigurationRule, ConfigurationScope, EffectiveConfiguration, McpDecision, McpPolicy,
    McpPolicyEntry, McpSecretReference, McpServerDefinition, McpServerTransport,
    REPOSITORY_CONFIGURATION_SCHEMA_VERSION, RepositoryConfiguration, ResolutionContext,
    SkillReference, resolve_configuration,
};

pub use recovery::{
    RebaseRecoveryEntry, RebaseRecoveryListing, RebaseRecoveryUnavailable,
    RebaseRecoveryUnavailableReason,
};

pub mod dependency_actions;
pub mod dependency_insights;
pub mod dependency_policy;
pub use dependency_actions::{
    BumpTarget, DependencyBumpPlan, DependencyLocation, DependencyLocations, DependencyPath,
    DependencyTreeNode, DependencyTreeView, DependencyUsage, DependencyUsageQuery,
    DependencyUsageReport, LockRewriteBlocker, MAX_DEPENDENCY_LICENSE_BYTES, UsageKind,
    license_within_cap,
};
pub use dependency_policy::{
    COOLDOWN_DEFAULT_DAYS, COOLDOWN_MAX_DAYS, DependencyCooldown, DependencyPolicy,
    DependencyPolicyDraft, DependencyPolicyState, DependencyWaiverDraft, EXTEND_DAYS,
    MAX_POLICIES_PER_REPOSITORY, MAX_POLICY_FIELD_BYTES, MAX_POLICY_HORIZON_DAYS,
    MAX_POLICY_REASON_BYTES, PolicyGroup, PolicyKind, PolicyScope, WAIVER_MAX_DAYS, waiver_cap,
};
pub mod review_analysis;
pub mod review_anchor;
pub mod review_order;
pub mod review_repository;
pub use review_repository::{ReviewAnalysisStage, ReviewRepositoryPhase, ReviewRepositoryProgress};

pub use dependency_insights::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, ADVISORY_FRESHNESS_HORIZON_HOURS, AdvisoryBundleProvenance,
    AdvisoryCorpusStatus, AdvisoryCorpusSyncOutcome, AdvisoryFinding, AdvisoryFreshness,
    AdvisoryIdentifier, AdvisoryProvenance, AdvisoryRangeKind, AdvisoryRejectionCode,
    AdvisorySeverity, AdvisorySeverityScale, AdvisorySourceKind, AdvisoryVersionRange,
    ConstraintKind, CorpusSyncFailure, CorpusSyncFailureReason,
    DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, DEFAULT_ADVISORY_SYNC_CADENCE_HOURS,
    DEPENDENCY_CLEAR_STATUS_COPY, DEPENDENCY_ECOSYSTEM_COUNT, DEPENDENCY_ECOSYSTEMS,
    DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DEPENDENCY_RESOLVER_VERSION, DeclaredConstraint,
    DependencyAnalysisScope, DependencyComparison, DependencyDelta, DependencyIdentity,
    DependencyInsight, DependencyInsightFailureReason, DependencyInsightReport,
    DependencyInsightSelector, DependencyInsightSettings, DependencyInsightStatus,
    DependencyInventory, DependencyInventoryDiff, DependencyInventoryOutcome,
    DependencyInventoryRead, DependencyNetworkMode, DependencyNode, DependencyNotice,
    DependencyOrigin, DependencyOriginOutcome, DependencyReadLimit, DependencyRelation,
    DependencyRevision, DependencyUnavailable, DependencyUnsupportedReason, Ecosystem,
    EcosystemAdvisoryCount, EcosystemCorpusStatus, MAX_ADVISORY_AFFECTED_VERSIONS,
    MAX_ADVISORY_ALIASES, MAX_ADVISORY_ARCHIVE_ENTRY_BYTES, MAX_ADVISORY_BUNDLE_BYTES,
    MAX_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_FINDINGS, MAX_ADVISORY_LINKS,
    MAX_ADVISORY_REJECTED_PACKAGES, MAX_ADVISORY_SUMMARY_BYTES, MAX_ADVISORY_SYNC_CADENCE_HOURS,
    MAX_DEPENDENCY_INSIGHTS, MAX_DEPENDENCY_NAME_BYTES, MAX_DEPENDENCY_PATH_BYTES,
    MAX_DEPENDENCY_SELECTION_ID_BYTES, MAX_DEPENDENCY_VERSION_BYTES, MIN_ADVISORY_CORPUS_BYTES,
    MIN_ADVISORY_SYNC_CADENCE_HOURS, OSV_BULK_EXPORT_SOURCE_NAME, PackageSource,
    RejectedAdvisoryPackage, ReleaseAvailability, ReleaseState, ResolutionState, ResolvedVersion,
    SourceSpan, SyncAdvisoryCorpusRequest, TransmittablePackageName,
};

pub use review_analysis::{
    INBOX_RANKING_POLICY_VERSION, InboxRanking, InboxRankingSignal, InboxScoreComponent,
    InboxSignalValue, MAX_REVIEW_ANALYSIS_CHUNK_BYTES, MAX_REVIEW_ANALYSIS_JSON_BYTES,
    MAX_REVIEW_ANCHOR_SPAN_LINES, MAX_REVIEW_EXPLANATION_BYTES, MAX_REVIEW_ID_BYTES,
    MAX_REVIEW_NODE_EXPANSION_BATCH, MAX_REVIEW_PATH_BYTES, MAX_REVIEW_TITLE_BYTES,
    REVIEW_ANALYSIS_SCHEMA_VERSION, RankedInboxRow, ReviewAnalysis, ReviewAnalysisInventory,
    ReviewAnalysisManifest, ReviewAnalysisPage, ReviewAnalysisPageValidator, ReviewAnalysisScope,
    ReviewBranch, ReviewChangeKind, ReviewDensity, ReviewFile, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewInventoryTruncationReason,
    ReviewLineUnavailableReason, ReviewNoTextualChangeReason, ReviewNodeId, ReviewPriority,
    ReviewSection, ReviewSectionTree, ReviewStack, ReviewStackSummary, ReviewStackTree, ReviewTree,
    SetReviewDensityRequest, SetReviewNodeExpandedRequest, SetReviewNodesExpandedRequest,
    compare_ranked_inbox_rows, validate_id, validate_oid, validate_repository_path, validate_text,
};
pub use review_anchor::{
    ANCHOR_CONTEXT_LINES, AnchorConfidence, AnchorOrphanReason, AnchorPathMapping,
    AnchorResolution, AnchorSnippet, DiffSide, HeadTransition, ReviewAnchor,
};
pub use review_order::{
    DEFAULT_MAX_STACK_FILES, DEFAULT_MAX_SYMBOL_FANOUT, DEFAULT_MIN_STACK_FILES,
    DEFAULT_PRIMARY_SCORE_FLOOR, DEFAULT_SECONDARY_SCORE_FLOOR, FitPlace, FitSuggested,
    FitSuggestion, FitTarget, FitVerdict, LocalChange, MAX_REVIEW_DERIVATION_RULES,
    MAX_REVIEW_GLOB_BYTES, MAX_REVIEW_GLOB_WILDCARDS, MAX_REVIEW_ORDER_RULE_OVERRIDES,
    MAX_REVIEW_RELATION_WEIGHT, MAX_REVIEW_REPOSITORY_ID_BYTES, MAX_REVIEW_SIGNAL_WEIGHT_MAGNITUDE,
    MAX_REVIEW_SYMBOL_BYTES, REVIEW_ORDER_RULE_TABLE_VERSION, REVIEW_RELATION_KIND_COUNT,
    REVIEW_RELATION_KINDS, REVIEW_SIGNAL_COUNT, REVIEW_SIGNALS, ReviewDerivationRule,
    ReviewNodeRanking, ReviewOrderReason, ReviewOrderRuleOverride, ReviewOrderRuleTable,
    ReviewOrderRules, ReviewRelation, ReviewRelationEvidence, ReviewRelationKind,
    ReviewRelationWeight, ReviewRole, ReviewScoreComponent, ReviewSignal, ReviewSignalValue,
    ReviewSignalWeight, ReviewStackCohesion, StoredFitSuggestions, UNRELATED_STACK_ID,
    UNRELATED_STACK_TITLE,
};

pub mod branch_hygiene;

pub use branch_hygiene::{
    BranchClassification, BranchCommitSummary, BranchContentEquivalence, BranchContentVerdict,
    BranchDivergedEvidence, BranchGoneUniqueContentEvidence, BranchHealthReason,
    BranchHealthReport, BranchHealthRow, BranchHygieneEntry, BranchHygieneReport,
    BranchHygieneVerdict, BranchLandedEvidence, BranchRemovalOutcome, BranchRemovalRequest,
    BranchScanLimitEvidence, BranchSupersededEvidence, BranchTipUnresolvedCause,
    BranchUnclassifiedReason, BranchWorktreeBinding, BranchWorktreeCleanliness,
};

pub mod stack;

pub use stack::{
    ChangeRequestKey, ForeignStackTool, MAX_STACK_PREVIEW_CONFLICT_PATHS, ObservedBranchTip,
    ProviderRepositoryKey, STACK_SCHEMA_VERSION, Stack, StackAffectedRef, StackBackupRestore,
    StackBranchCommit, StackBranchPullRequest, StackBranchSummary, StackBranchUnavailable,
    StackCheckoutRefresh, StackDiscoveryCandidate, StackDiscoveryRejection, StackDiscoveryState,
    StackEdge, StackForeignSnapshot, StackId, StackImportBindingHint, StackImportOutcome,
    StackImportPreview, StackImportRecord, StackImportVerificationIssue,
    StackImportVerificationReason, StackListing, StackMembershipChoice, StackMembershipKeep,
    StackMergeBaseCollapse, StackMergeDetection, StackMergeKind, StackMergePatchPairing,
    StackMergeProviderHint, StackMergedParent, StackNativeChainOverride, StackNavigationJoin,
    StackNavigationLink, StackNavigationPosition, StackNavigationView, StackNode,
    StackNodeMergeBaseCollapse, StackNodeOutcome, StackNodePreview, StackNodePreviewVerdict,
    StackOperation, StackOperationId, StackOperationKind, StackOperationState, StackOperationStep,
    StackOverrideRejectionReason, StackPause, StackPauseReason, StackPreview, StackPreviewEdge,
    StackProjectedBase, StackProjectedChain, StackProvenance, StackProviderBinding,
    StackProviderProjection, StackProviderSyncStep, StackReconciliation, StackRefreshedCheckout,
    StackRejectedOverride, StackResolutionDetail, StackResolutionProvenance, StackResolutionTier,
    StackRestorePoint, StackRestorePointBranch, StackRestorePointRefusal, StackRestorePointStatus,
    StackRestoredRef, StackStepAction, StackStepState, StackSubmissionAction, StackSubmissionLayer,
    StackSubmissionObservedTip, StackSubmissionOutcome, StackSubmissionPreview,
    StackSubmissionPreviewRequest, StackSubmissionReceipt, StackSubmissionRejection,
    StackSubmissionRemoteTip, StackSubmissionUncertainDelivery, StackSyntheticAnchorVerdict,
    StackUnimportableItem, StackUnimportableReason, StackUnprojectedEdge, StackUnprojectedReason,
};

pub mod submodule;
pub mod submodule_address;

pub use submodule::{
    LeftBehind, SubmoduleAddRequest, SubmoduleCheckout, SubmoduleDirty, SubmoduleDirtyUnknown,
    SubmoduleEntry, SubmoduleHead, SubmoduleIndexPin, SubmoduleInspection, SubmoduleIssue,
    SubmoduleIssueReason, SubmoduleListing, SubmoduleMetadata, SubmoduleOpenFailure, SubmodulePin,
    SubmodulePresence, SubmoduleRefusal, SubmoduleTruncation, SubmoduleUrl, SubmoduleUrlScheme,
};

pub use submodule_address::{
    address_without_secrets, is_relative_address, resolve_address, resolve_recorded,
};

pub mod subtree;

pub use subtree::{
    ConfiguredSubtreeRemote, SubtreeAddRequest, SubtreeEntry, SubtreeListing,
    SubtreeProvenanceSkips, SubtreePullRequest, SubtreePushOutcome, SubtreePushRequest,
};

pub mod stash;

pub use stash::{
    StashApplyRequest, StashDropRequest, StashEntry, StashListing, StashPopRequest,
    StashSaveRequest,
};

pub mod switch;

pub use switch::{
    SwitchChangesChoice, SwitchReturnOutcome, SwitchReturnStatus, SwitchWithChangesOutcome,
    SwitchWithChangesRequest,
};

pub mod discard;

pub use discard::{
    DiscardCaptureOutcome, DiscardConflict, DiscardListing, DiscardNotSavedReason,
    DiscardOperation, DiscardRestoreOutcome, DiscardRestoreStatus, DiscardSummary,
};

pub mod undo;

pub use undo::{
    UndoKind, UndoOutcome, UndoRefEffect, UndoRequest, UndoStep, UndoStepStatus, UndoStepsListing,
};

pub mod branch_integration;
pub mod durable;
pub mod shortcut_ids;

pub mod signing;

pub use branch_integration::{
    BranchIntegrationBlockReason, BranchIntegrationCandidate, BranchIntegrationOperation,
    BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest,
    BranchIntegrationSession, IntegrationLeftover,
};

pub use durable::{
    AfterReviewSubmit, AgentCli, AgentNetworkPolicy, AgentSettingsStatus, AgentsSettings,
    AppSettings, AppearanceAccent, AppearanceSettings, AppearanceTheme, BranchIntegrationDefault,
    BranchIntegrationSettings, ContentWidth, DiffLayout, DiffScope, FeedbackSettings,
    GeneralSettings, GraphHoverLineage, KeyboardSettings, LanguageChoice, PerformanceSettings,
    PointerSharing, PresenceSettings, SandboxingSettings, StoreIdentity, SurfaceDensity,
    SyntaxScheme, TeamRelay, WorkspaceReview, WorkspaceSession, WorkspaceTab, WorktreeSettings,
    ascii_relay_url, team_relay_url_valid,
};

pub use signing::{
    EffectiveSigningValues, SigningFormat, SigningSettings, SigningValues, SourcedSigningValue,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitIdentity {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitMessageRule {
    pub source: String,
    pub content: String,
    pub omission: Option<MaterialOmission>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub timestamp: i64,
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdvertisedRef {
    pub name: String,
    pub oid: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitNode {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: Signature,
    pub committer: Signature,
    pub summary: String,
    pub body: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHistoryEntry {
    pub sha: String,
    pub path: String,
    pub previous_path: Option<String>,
    pub parent_sha: Option<String>,
    pub summary: String,
    pub author: String,
    pub timestamp: i64,
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileBlameLine {
    pub number: usize,
    pub content: String,
    pub sha: String,
    pub original_path: String,
    pub original_line: usize,
    pub author: String,
    pub author_email: String,
    pub timestamp: i64,
    pub offset_minutes: i32,
    pub summary: String,
    pub parent_sha: Option<String>,
    pub parent_path: Option<String>,
    pub before_history: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileBlame {
    pub revision: String,
    pub path: String,
    pub lines: Vec<FileBlameLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphLayoutEdge {
    pub parent_sha: String,
    pub parent_lane: usize,
    pub parent_row: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphLayoutRow {
    pub sha: String,
    pub row: usize,
    pub lane: usize,
    pub edges: Vec<GraphLayoutEdge>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitGraph {
    pub nodes: std::sync::Arc<Vec<CommitNode>>,
    pub layout: Vec<GraphLayoutRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefKind {
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PullRequestHeadSource {
    Tracked {
        remote: String,
        branch: String,
    },
    Fork {
        base_remote: Option<String>,
        base_path: String,
        path: String,
        url: String,
        branch: String,
    },
    Unknown {},
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestBranchRequest {
    pub number: u64,
    pub branch_name: String,
    pub head_oid: String,
    pub head: PullRequestHeadSource,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestBranch {
    pub branch_name: String,
    pub local_commits: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchRef {
    pub name: String,
    pub full_name: String,
    pub kind: RefKind,
    pub remote_name: Option<String>,
    pub target_sha: String,
    pub is_head: bool,
    pub upstream: Option<String>,
    pub upstream_gone: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchRemoteContainment {
    pub name: String,
    pub target_sha: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub contained_in_remotes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkingTreeStatus {
    Unmodified,
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    Ignored,
    Conflicted,
    TypeChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusEntry {
    pub path: String,
    pub orig_path: Option<String>,
    pub index_status: WorkingTreeStatus,
    pub worktree_status: WorkingTreeStatus,
}

impl StatusEntry {
    pub fn is_conflicted(&self) -> bool {
        use WorkingTreeStatus::{Added, Conflicted, Deleted};
        matches!(
            (self.index_status, self.worktree_status),
            (Conflicted, _) | (_, Conflicted) | (Added, Added) | (Deleted, Deleted)
        )
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryStatus {
    pub head: Option<String>,
    pub head_sha: Option<String>,
    pub detached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_state: Option<MergeState>,
    #[serde(default)]
    pub jujutsu: bool,
    #[serde(default)]
    pub lore: bool,
    pub entries: Vec<StatusEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeState {
    pub source_ref: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffLineOrigin {
    Context,
    Addition,
    Deletion,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub origin: DiffLineOrigin,
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
    pub content: String,
    pub raw_content: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum HunkLineSelection {
    WholeHunk,
    Lines {
        #[serde(rename = "lineIndices")]
        line_indices: Vec<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct HunkSelection {
    pub id: String,
    pub lines: HunkLineSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub selection: Option<HunkSelection>,
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileSummary {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub status: DiffFileStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DiffFileStats {
    #[serde(rename_all = "camelCase")]
    Ready {
        path: String,
        additions: u32,
        deletions: u32,
        binary: bool,
        old_bytes: u64,
        new_bytes: u64,
    },
    Unavailable {
        path: String,
        reason: String,
    },
    Lfs {
        path: String,
        status: LfsBlobStatus,
    },
    Truncated {
        shown: u32,
        total: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffFile {
    pub context: Option<DiffContext>,
    pub context_unavailable_reason: Option<String>,
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub status: DiffFileStatus,
    pub binary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_blob: Option<DiffBlob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_blob: Option<DiffBlob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<DiffEncoding>,
    pub hunks: Vec<DiffHunk>,
    #[serde(default)]
    pub content_unchanged: bool,
}

impl DiffFile {
    pub fn path_and_source(&self) -> Option<(&str, &str)> {
        let (new, old) = (self.new_path.as_deref(), self.old_path.as_deref());
        new.or(old).zip(old.or(new))
    }

    pub fn has_provider_line_numbers(&self) -> bool {
        let pointer_lines = self.binary && !self.hunks.is_empty();
        pointer_lines
            || [&self.old_blob, &self.new_blob].into_iter().flatten().all(|blob| blob.lfs.is_none())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkingBlob {
    pub path: String,
    pub modified: (i64, i64),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffBlob {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working: Option<WorkingBlob>,
    pub oid: Option<String>,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lfs: Option<LfsBlobStatus>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum ImageBlobRead {
    Ready {
        #[serde(rename = "mimeType")]
        mime_type: String,
        bytes: Vec<u8>,
        size: u64,
    },
    TooLarge {
        size: u64,
    },
    Unsupported {
        size: u64,
    },
    Unavailable,
    LfsNotDownloaded {
        size: u64,
    },
    LfsDamaged {
        size: u64,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum UassetSummaryRead {
    Ready { summary: UassetPackageSummary },
    TooLarge { size: u64 },
    NotAPackage,
    UnsupportedVersion { legacy_file_version: i32, object_version: i32, object_version_ue5: i32 },
    Unversioned,
    Cooked,
    Malformed,
    Unavailable { reason: UassetAbsence },
    LfsNotDownloaded { size: u64 },
    LfsDamaged { size: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UassetAbsence {
    Missing,
    NotRegularFile,
    ObjectMissing,
    Unreadable,
    ReadFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum BlobRefusal {
    TooLarge { size: u64 },
    Unavailable { reason: UassetAbsence },
    LfsNotDownloaded { size: u64 },
    LfsDamaged { size: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SoundBlobRead {
    Ready { bytes_base64: String },
    Refused { refusal: BlobRefusal },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum LfsBlobStatus {
    Found { size: u64 },
    NotDownloaded { size: u64 },
    Damaged { size: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LfsPreviewUse {
    Image,
    Text,
    Uasset,
    Sound,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LfsDownloadRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_storage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instead_of: Option<String>,
    pub blob_oid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<LfsPreviewUse>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LfsDownloadResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub size: u64,
    pub already_present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteLfsDownloadInfo {
    pub oid: String,
    pub size: u64,
    pub endpoint_url: String,
    pub named_by_repository: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeftLfsFile {
    pub path: String,
    pub blob_oid: String,
    pub oid: String,
    pub size: u64,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LfsPart {
    pub offset: u64,
    pub bytes_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UassetPackageSummary {
    pub asset_class: Option<String>,
    pub engine_version: String,
    pub imported_packages: Vec<String>,
    pub imports: Option<Vec<String>>,
    pub exports: Option<Vec<String>>,
    pub thumbnail: Option<UassetThumbnail>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UassetThumbnail {
    #[serde(rename = "mimeType")]
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffContext {
    pub id: String,
    pub target: DiffTarget,
    pub old_path_bytes: Option<Vec<u8>>,
    pub new_path_bytes: Option<Vec<u8>>,
    pub old_line_count: u32,
    pub new_line_count: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffContextRequest {
    pub context: DiffContext,
    pub old_start: u32,
    pub new_start: u32,
    pub count: u32,
}

pub const EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum MissingContents {
    Commit { revision: String },
    Diff { target: DiffTarget },
    History { revision: String, path: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum DiffTarget {
    WorkdirToIndex,
    IndexToHead,
    #[serde(rename_all = "camelCase")]
    TreeToTree {
        old_sha: String,
        new_sha: String,
    },
    #[serde(rename_all = "camelCase")]
    EmptyTreeToTree {
        new_sha: String,
    },
    #[serde(rename_all = "camelCase")]
    TreeToWorkdir {
        sha: String,
    },
    #[serde(rename_all = "camelCase")]
    TreeToIndex {
        old_sha: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkingFileUnavailable {
    Missing,
    NotRegularFile,
    Binary,
    NotUtf8,
    TooLarge,
    UnsupportedPlatform,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkingFileVersion {
    pub scope: String,
    pub identity: String,
    pub blob_oid: String,
    pub mode: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum WorkingFileRead {
    Editable { path: String, content: String, version: WorkingFileVersion },
    Unavailable { path: String, reason: WorkingFileUnavailable },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkingFileSaveRequest {
    pub path: String,
    pub content: String,
    pub version: WorkingFileVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SuggestionApplyRequest {
    pub path: String,
    pub line_start: u32,
    pub line_end: u32,
    pub expected_head: String,
    pub expected_lines: Vec<String>,
    pub replacement: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectFileWrite {
    pub path: String,
    pub content: String,
    pub preimage: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkingFileSave {
    pub path: String,
    pub version: WorkingFileVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RebaseAction {
    Pick,
    Reword,
    Edit,
    Squash,
    Fixup,
    Drop,
}

impl RebaseAction {
    pub const fn keyword(&self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Reword => "reword",
            Self::Edit => "edit",
            Self::Squash => "squash",
            Self::Fixup => "fixup",
            Self::Drop => "drop",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseStep {
    pub action: RebaseAction,
    pub commit_oid: String,
    pub message: Option<String>,
    pub author: Option<String>,
    pub timestamp: Option<i64>,
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseStepMessage {
    pub commit: String,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebasePlan {
    pub upstream_oid: String,
    pub head_oid: String,
    pub steps: Vec<RebaseStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RebaseAvailability {
    Available,
    BlockedByMergeCommit {
        #[serde(rename = "mergeOid")]
        merge_oid: String,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseExecution {
    pub sequencer_head_oid: String,
    pub applied_step_count: u32,
    pub pause: Option<RebasePause>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebasePause {
    pub sequencer_path: String,
    pub edit_commit_oid: String,
    pub next_step_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictBlob {
    pub oid: String,
    pub mode: u32,
    pub content: Vec<u8>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictHunk {
    pub ancestor: Option<Vec<u8>>,
    pub ours: Vec<u8>,
    pub theirs: Vec<u8>,
    pub ours_start: usize,
    pub ours_end: usize,
    pub theirs_start: usize,
    pub theirs_end: usize,
    pub marker_start_line: usize,
    pub marker_end_line: usize,
    pub ours_label: String,
    pub theirs_label: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictEditorHunk {
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictOutsideLine {
    Common,
    Ours,
    Theirs,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictEditor {
    pub content: Vec<u8>,
    pub hunks: Vec<ConflictEditorHunk>,
    pub ours_provenance: Vec<ConflictOutsideLine>,
    pub theirs_provenance: Vec<ConflictOutsideLine>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeConflict {
    pub path: String,
    #[serde(default)]
    pub side_labels: [Option<String>; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir_oid: Option<String>,
    pub ancestor: Option<ConflictBlob>,
    pub ours: Option<ConflictBlob>,
    pub theirs: Option<ConflictBlob>,
    pub hunks: Vec<ConflictHunk>,
    pub editor: Option<ConflictEditor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sides_only: Option<ConflictSidesOnly>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum ConflictSidesOnly {
    Large { bytes: u64 },
    Submodule,
    Unreadable { reason: String },
    StoredForm { driver: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ConflictResolutionChoice {
    Ours,
    Theirs,
    Merged { content: Vec<u8> },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictResolution {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir_oid: Option<String>,
    pub choice: ConflictResolutionChoice,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    pub path: String,
    pub branch_name: Option<String>,
    pub head_oid: Option<String>,
    pub locked: bool,
    pub lock_reason: Option<String>,
    pub prunable: bool,
    pub is_current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<WorktreeUnavailableReason>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreePruneResult {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleanup_recovery: Vec<MergeCleanupRecoveryOutcome>,
    pub pruned_registrations: Vec<Worktree>,
    pub recovered_staged_paths: Vec<String>,
    pub unrecovered_staged_paths: Vec<String>,
    pub staged_path_outcomes: Vec<StagedPathOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeCleanupRecoveryOutcome {
    pub path: String,
    pub status: StagedPathStatus,
    pub error_code: Option<String>,
    pub detail: Option<String>,
    pub recovery_command: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedPathOutcome {
    pub path: String,
    pub status: StagedPathStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StagedPathReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StagedPathReason {
    StagedTreeDepth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StagedPathStatus {
    Completed,
    RequiresAttention,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorktreeUnavailableReason {
    PermissionDenied,
    Missing,
    InvalidRepository,
}

impl std::fmt::Display for WorktreeUnavailableReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::PermissionDenied => "permission denied",
            Self::Missing => "missing",
            Self::InvalidRepository => "invalid repository",
        })
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeState {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleanup_recovery: Vec<MergeCleanupRecoveryOutcome>,
    pub worktree: Worktree,
    pub status: RepositoryStatus,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeStateRead {
    pub path: String,
    pub state: Option<WorktreeState>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<WorktreeUnavailableReason>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct CommitRequest {
    pub message: String,
    pub author: Signature,
    pub author_date: Option<String>,
    pub committer_date: Option<String>,
    pub no_verify: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CherryPickOutcome {
    pub commit: CommitOutcome,
    pub conflict: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitOutcome {
    pub commit_oid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetOutcome {
    #[serde(flatten)]
    pub commit: CommitOutcome,
    #[serde(flatten)]
    pub discard: DiscardCaptureOutcome,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct CheckoutRequest {
    pub target: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckoutRefusalReason {
    DirtyWorktree,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutOutcome {
    pub head_oid: Option<String>,
    pub branch_name: Option<String>,
    pub refusal_reason: Option<CheckoutRefusalReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct BranchCreateRequest {
    pub branch_name: String,
    pub start_point: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct BranchDeleteRequest {
    pub branch_name: String,
    #[serde(default)]
    pub force: bool,
    pub expected_tip_oid: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextTargetState {
    pub rewrite_reachable: bool,
    pub interactive_rebase_range: bool,
    pub replay_blocked: bool,
    pub has_parent: bool,
    pub has_older_neighbor: bool,
    pub branch_merged: Option<bool>,
    pub branch_merge_target: Option<String>,
    pub branch_checked_out: Option<bool>,
    #[serde(default)]
    pub on_remote: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct JobId {
    pub query_key: String,
    pub sequence: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobCancellationPoint {
    BeforeExecution,
    ReadCheckpoint,
    SafePoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobCancellationReason {
    RequestedByUser,
    SupersededByNewerRequest,
    SchedulerShutdown,
}

impl From<JobCancellationReason> for shared_errors::JobCancellationCause {
    fn from(reason: JobCancellationReason) -> Self {
        match reason {
            JobCancellationReason::RequestedByUser => Self::RequestedByUser,
            JobCancellationReason::SupersededByNewerRequest => Self::SupersededByNewerRequest,
            JobCancellationReason::SchedulerShutdown => Self::SchedulerShutdown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum JobPhase {
    Queued,
    Running,
    Succeeded,
    Cancelled { reason: JobCancellationReason, point: JobCancellationPoint },
    Failed { detail: String, code: Option<String> },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobProgress {
    pub job: JobId,
    pub phase: JobPhase,
    pub completed_units: u32,
    pub total_units: Option<u32>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct JobCancelRequest {
    pub job: JobId,
    pub reason: JobCancellationReason,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct GraphCursor {
    pub snapshot_id: String,
    pub position: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct GraphSeedFilter {
    pub hidden_refs: Vec<String>,
    pub solo_ref: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct GraphPageRequest {
    #[serde(default)]
    pub seed_filter: Option<GraphSeedFilter>,
    #[serde(default)]
    pub pinned_sha: Option<String>,
    pub cursor: Option<GraphCursor>,
    pub limit: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistorySearchMode {
    Occurrences,
    ChangedLines,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistorySearchRequest {
    pub mode: HistorySearchMode,
    pub pattern: String,
    pub path: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchHit {
    pub sha: String,
    pub summary: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchOutcome {
    pub hits: Vec<HistorySearchHit>,
    pub examined: u32,
    pub unread: u32,
    pub older_absent: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraphRefsPageRequest {
    pub snapshot_id: String,
    pub offset: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphRefsPage {
    pub snapshot_id: String,
    pub refs: Vec<GraphPageRef>,
    pub total_refs: u32,
    pub next_offset: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphTruncation {
    NodeBudgetExhausted,
    ResponseSizeBudgetExhausted,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphPage {
    pub snapshot_id: String,
    pub refs: Vec<GraphPageRef>,
    pub nodes: Vec<CommitNode>,
    pub layout: Vec<GraphLayoutRow>,
    pub opening_rails: Vec<Option<usize>>,
    pub open_lanes: std::collections::BTreeMap<String, std::collections::BTreeMap<String, usize>>,
    pub next_cursor: Option<GraphCursor>,
    pub has_more: bool,
    pub truncation: Option<GraphTruncation>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphPageRef {
    pub full_name: String,
    pub target_sha: String,
    pub is_head: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorktreeInspectionComparison {
    WorkdirToIndex,
    IndexToHead,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInspectionState {
    pub path: String,
    pub comparison: WorktreeInspectionComparison,
    pub selected_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum GraphRevealTarget {
    Commit { sha: String },
    Worktree { path: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepositorySurfaceTab {
    History,
    Changes,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryPaneLayout {
    pub explorer_width: u32,
    pub inspector_width: u32,
    pub diff_height: u32,
    pub explorer_collapsed: bool,
    pub inspector_collapsed: bool,
    pub diff_closed: bool,
}

const EXPLORER_SECTIONS_MAX_ENTRIES: usize = 4096;
const EXPLORER_SECTION_KEY_MAX_BYTES: usize = 1024;
const EXPLORER_SECTIONS_MAX_SERIALIZED_BYTES: usize = 32 * 1024;
const EXPLORER_SECTIONS_JSON_FRAMING_BYTES: usize = 2;
const EXPLORER_SECTIONS_JSON_SEPARATOR_BYTES: usize = 1;
const EXPLORER_SECTIONS_JSON_TRUE_BYTES: usize = 4;
const EXPLORER_SECTIONS_JSON_FALSE_BYTES: usize = 5;

fn deserialize_explorer_sections<'de, D>(
    deserializer: D,
) -> Result<std::collections::BTreeMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct ExplorerSectionsVisitor;

    impl<'de> serde::de::Visitor<'de> for ExplorerSectionsVisitor {
        type Value = std::collections::BTreeMap<String, bool>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a bounded explorer section map")
        }

        fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
        where
            M: serde::de::MapAccess<'de>,
        {
            let mut entries = std::collections::BTreeMap::new();
            let mut count = 0;
            let mut serialized_bytes = EXPLORER_SECTIONS_JSON_FRAMING_BYTES;
            while let Some((key, expanded)) = map.next_entry::<String, bool>()? {
                if key.is_empty() || key.len() > EXPLORER_SECTION_KEY_MAX_BYTES {
                    return Err(serde::de::Error::custom("invalid explorer section key length"));
                }
                let serialized_key_bytes =
                    serde_json::to_vec(&key).map_err(serde::de::Error::custom)?.len();
                let value_bytes = if expanded {
                    EXPLORER_SECTIONS_JSON_TRUE_BYTES
                } else {
                    EXPLORER_SECTIONS_JSON_FALSE_BYTES
                };
                let entry_bytes = serialized_key_bytes
                    + EXPLORER_SECTIONS_JSON_SEPARATOR_BYTES
                    + value_bytes
                    + if count > 0 { EXPLORER_SECTIONS_JSON_SEPARATOR_BYTES } else { 0 };
                serialized_bytes += entry_bytes;
                if serialized_bytes > EXPLORER_SECTIONS_MAX_SERIALIZED_BYTES {
                    return Err(serde::de::Error::custom(
                        "explorer section map exceeds size limit",
                    ));
                }
                count += 1;
                if count > EXPLORER_SECTIONS_MAX_ENTRIES {
                    return Err(serde::de::Error::custom("too many explorer sections"));
                }
                entries.insert(key, expanded);
            }
            Ok(entries)
        }
    }

    deserializer.deserialize_map(ExplorerSectionsVisitor)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryScrollAnchor {
    pub sha: String,
    pub offset: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeViewState {
    #[serde(default)]
    pub graph_seed_filter: Option<GraphSeedFilter>,
    pub working_comparison: WorktreeInspectionComparison,
    #[serde(default)]
    pub graph_scroll_anchor: Option<HistoryScrollAnchor>,
    #[serde(default)]
    pub diff_scroll_top: u32,
    #[serde(default)]
    pub diff_scroll_left: u32,
    pub worktree_path: String,
    pub surface: RepositorySurfaceTab,
    pub search: String,
    pub explorer_query: String,
    pub graph_reveal: Option<GraphRevealTarget>,
    pub selected_sha: Option<String>,
    pub working_path: Option<String>,
    pub working_row_key: Option<String>,
    pub inspection: Option<WorktreeInspectionState>,
    #[serde(default)]
    pub pinned_ref: Option<String>,
    #[serde(default, deserialize_with = "deserialize_explorer_sections")]
    pub explorer_sections: std::collections::BTreeMap<String, bool>,
    pub layout: RepositoryPaneLayout,
    #[serde(default)]
    pub open_summary: Option<RepositoryOpenSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryOpenSummary {
    pub branch: Option<String>,
    pub changed_files: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeViewPatch {
    pub worktree_path: String,
    pub changes: std::collections::BTreeMap<String, serde_json::Value>,
}

const LAYOUT_PATCH_FIELD: &str = "layout";
const PINNED_REF_PATCH_FIELD: &str = "pinnedRef";
const GRAPH_SEED_FILTER_PATCH_FIELD: &str = "graphSeedFilter";
const OPEN_SUMMARY_PATCH_FIELD: &str = "openSummary";

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PaneLayoutPatch {
    explorer_width: u32,
    inspector_width: u32,
    diff_height: u32,
    diff_closed: bool,
}

impl WorktreeViewPatch {
    pub fn pane_layout(
        worktree_path: String,
        layout: &RepositoryPaneLayout,
    ) -> Result<Self, shared_errors::Error> {
        let RepositoryPaneLayout {
            explorer_width, inspector_width, diff_height, diff_closed, ..
        } = *layout;
        let layout = serde_json::to_value(PaneLayoutPatch {
            explorer_width,
            inspector_width,
            diff_height,
            diff_closed,
        })
        .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
        Ok(Self {
            worktree_path,
            changes: std::collections::BTreeMap::from([(LAYOUT_PATCH_FIELD.to_owned(), layout)]),
        })
    }

    pub fn pinned_ref(worktree_path: String, pinned_ref: Option<String>) -> Self {
        Self {
            worktree_path,
            changes: std::collections::BTreeMap::from([(
                PINNED_REF_PATCH_FIELD.to_owned(),
                serde_json::Value::from(pinned_ref),
            )]),
        }
    }

    pub fn graph_seed_filter(
        worktree_path: String,
        filter: Option<&GraphSeedFilter>,
    ) -> Result<Self, shared_errors::Error> {
        let value = serde_json::to_value(filter)
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
        Ok(Self {
            worktree_path,
            changes: std::collections::BTreeMap::from([(
                GRAPH_SEED_FILTER_PATCH_FIELD.to_owned(),
                value,
            )]),
        })
    }

    pub fn open_summary(
        worktree_path: String,
        summary: &RepositoryOpenSummary,
    ) -> Result<Self, shared_errors::Error> {
        let value = serde_json::to_value(summary)
            .map_err(|error| shared_errors::Error::Validation { reason: error.to_string() })?;
        Ok(Self {
            worktree_path,
            changes: std::collections::BTreeMap::from([(
                OPEN_SUMMARY_PATCH_FIELD.to_owned(),
                value,
            )]),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    pub name: String,
    pub sanitized_url: String,
    #[serde(default)]
    pub for_pull_request: bool,
}

pub fn default_remote_name<'a>(
    remotes: &'a [RemoteEntry],
    remembered: Option<&str>,
) -> Option<&'a str> {
    let named = |name: &str| remotes.iter().find(|remote| remote.name == name);
    if let Some(remembered) = remembered.and_then(named) {
        return Some(&remembered.name);
    }
    if let Some(origin) = named(DEFAULT_REMOTE_NAME) {
        return Some(&origin.name);
    }
    let mut own = remotes.iter().filter(|remote| !remote.for_pull_request);
    match (own.next(), own.next()) {
        (Some(only), None) => Some(&only.name),
        _ => None,
    }
}

const DEFAULT_REMOTE_NAME: &str = "origin";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefUpdate {
    pub ref_name: String,
    pub old_oid: String,
    pub new_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct FetchRequest {
    pub remote_name: String,
    pub refspecs: Vec<String>,
    pub prune: bool,
    pub download_tags: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchOutcome {
    pub remote_name: String,
    pub updates: Vec<RefUpdate>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LfsAllowance {
    Server(String),
    ServerInside(String),
    Storage(String),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct PushRequest {
    pub remote_name: String,
    pub branch_name: String,
    #[serde(default)]
    pub lfs_allowed: Vec<LfsAllowance>,
}

pub const TAG_REF_PREFIX: &str = "refs/tags/";

pub fn branch_push_ref(branch_name: &str) -> String {
    if branch_name.starts_with("refs/") {
        format!("refs/heads/{branch_name}")
    } else {
        branch_name.to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushRefspecRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_address_digest: Option<String>,
    #[serde(default)]
    pub skip_lfs_push: bool,
    #[serde(default)]
    pub expected_local_oid: Option<String>,
    pub remote_name: String,
    pub source_branch: String,
    pub destination_branch: String,
    pub expected_remote_oid: Option<String>,
    #[serde(default)]
    pub no_verify: bool,
    #[serde(default)]
    pub lfs_allowed: Vec<LfsAllowance>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedPush {
    pub branch_name: String,
    pub local_oid: String,
    pub remote_url: String,
    pub remote_oid: Option<String>,
    pub is_default_branch: Option<bool>,
    pub comparison: RemoteCommitLoss,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RemoteCommitLoss {
    Unknown,
    Cut { at_least: usize },
    Known { commits: Vec<RemoteOnlyCommit>, total: usize, lost_total: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOnlyCommit {
    pub oid: String,
    pub subject: String,
    pub author: String,
    pub time: i64,
    pub would_be_lost: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeOutcome {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_changes: Option<crate::SwitchReturnOutcome>,
    pub status: MergeStatus,
    pub head_oid: String,
    pub structurally_resolved_paths: Vec<String>,
    pub cleanup: MergeCleanup,
    #[serde(flatten)]
    pub discard: DiscardCaptureOutcome,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeCleanup {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleanup_recovery: Vec<MergeCleanupRecoveryOutcome>,
    pub branch_deleted: bool,
    pub worktree_removed: Option<String>,
    pub skipped_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStatus {
    Merged,
    Conflicted,
    Paused,
    UpToDate,
    Aborted,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushOutcome {
    pub remote_name: String,
    pub branch_name: String,
    pub local_oid: String,
    pub advertised_remote_oid: Option<String>,
    pub remote_oid: String,
    pub warnings: Vec<PushWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PushWarning {
    IgnoredHook { path: String },
    TrackingRefStale,
    LocksUnchecked { host: Option<String>, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteRemoteBranchRequest {
    pub remote_name: String,
    pub branch_name: String,
    pub expected_remote_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRemoteBranchOutcome {
    pub remote_name: String,
    pub branch_name: String,
    pub deleted_remote_oid: String,
    pub warnings: Vec<PushWarning>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RebaseRecoveryPhase {
    Replay,
    Applying,
    Committing,
    Conflict,
    Edit,
    Publishing,
    Aborted,
}

impl std::fmt::Display for RebaseRecoveryPhase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Replay => "replay",
            Self::Applying => "applying",
            Self::Committing => "committing",
            Self::Conflict => "conflict",
            Self::Edit => "edit",
            Self::Publishing => "publishing",
            Self::Aborted => "aborted",
        })
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseRecovery {
    pub plan: RebasePlan,
    pub execution: RebaseExecution,
    pub phase: RebaseRecoveryPhase,
    pub can_continue: bool,
    pub can_abort: bool,
    pub detail: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct ResetRequest {
    pub branch_name: String,
    pub target_oid: String,
    pub target_expression: Option<String>,
    pub mode: ResetMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_oid: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm_without_backup: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confirmed_unsaved_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchUpstreamRequest {
    pub branch_name: String,
    pub upstream_ref: String,
    #[serde(default)]
    pub automatic: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchFastForwardRequest {
    pub branch_name: String,
    pub target: Option<String>,
    pub expected_tip_oid: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchFastForwardOutcome {
    pub branch_name: String,
    pub previous_oid: String,
    pub target_oid: String,
    pub up_to_date: bool,
    pub unreadable_worktrees: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct BranchRenameRequest {
    pub current_name: String,
    pub new_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitMoveDirection {
    Older,
    Newer,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum HistoryEdit {
    Reword {
        #[serde(rename = "commitOid")]
        commit_oid: String,
        message: String,
    },
    Drop {
        #[serde(rename = "commitOid")]
        commit_oid: String,
    },
    Move {
        #[serde(rename = "commitOid")]
        commit_oid: String,
        direction: CommitMoveDirection,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct RevertRequest {
    pub commit_oid: String,
    pub mainline_parent_index: Option<u32>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct PatchApplyRequest {
    pub patch_text: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchApplyOutcome {
    pub applied_paths: Vec<String>,
    pub conflicted_paths: Vec<String>,
    pub skipped_paths: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct TagAnnotation {
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct TagCreateRequest {
    pub tag_name: String,
    pub target_oid: String,
    pub annotation: Option<TagAnnotation>,
    #[serde(default)]
    pub sign: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagCreateOutcome {
    pub tag_name: String,
    pub tag_oid: String,
    pub target_oid: String,
    pub annotated: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct RefSetRequest {
    pub ref_name: String,
    pub new_oid: String,
    pub expected_old_oid: Option<String>,
    #[serde(default)]
    pub allow_protected: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct RefDeleteRequest {
    pub ref_name: String,
    pub expected_old_oid: Option<String>,
    #[serde(default)]
    pub allow_protected: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct BundleCreateRequest {
    pub file: String,
    pub revisions: Vec<String>,
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct BundleFetchRequest {
    pub file: String,
    pub refspecs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleHead {
    pub ref_name: String,
    pub oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleReport {
    pub file: String,
    pub heads: Vec<BundleHead>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RefTransactionWarning {
    CommittedHook { detail: String },
    ReflogCleanup { detail: String },
    IgnoredHook { warning: PushWarning },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefWriteOutcome {
    pub warnings: Vec<RefTransactionWarning>,
    pub ref_name: String,
    pub old_oid: Option<String>,
    pub new_oid: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct WorktreeLockRequest {
    pub worktree_path: String,
    pub locked: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct WorktreeRemoveWithBranchRequest {
    pub worktree_path: String,
    pub branch_name: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum DestructiveOperation {
    HistoryEdit {
        edit: HistoryEdit,
    },
    RewriteRange {
        #[serde(default)]
        upstream_oid: Option<String>,
        head_oid: String,
    },
    ResetHard {
        #[serde(rename = "branchName")]
        branch_name: String,
        #[serde(rename = "targetOid")]
        target_oid: String,
    },
    DropCommit {
        #[serde(rename = "commitOid")]
        commit_oid: String,
    },
    RevertCommit {
        #[serde(rename = "commitOid")]
        commit_oid: String,
        #[serde(rename = "mainlineParentIndex")]
        mainline_parent_index: u32,
    },
    RemoveWorktreeWithBranch {
        #[serde(rename = "worktreePath")]
        worktree_path: String,
        #[serde(rename = "branchName")]
        branch_name: String,
    },
    DeleteBranches {
        #[serde(rename = "branchNames")]
        branch_names: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote: Option<String>,
    },
    DeleteTag {
        name: String,
    },
    DropStash {
        oid: String,
    },
    DiscardFiles {
        paths: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum DeletionLoss {
    Branches { merged: Option<bool>, published: bool },
    Tag { commit_reachable: Option<bool> },
    Stash { files: usize, only_copy: bool },
    Files { files: usize, bytes: u64, unsaved: usize },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum ConsequenceBlocker {
    BranchCheckedOutElsewhere {
        #[serde(rename = "worktreePath")]
        worktree_path: String,
    },
    WorktreeIsCurrent,
    WorktreeLocked,
    BranchUnmerged {
        #[serde(rename = "branchName")]
        branch_name: String,
        #[serde(rename = "checkedRef")]
        checked_ref: String,
    },
    BranchMergeUnknown {
        #[serde(rename = "branchName")]
        branch_name: String,
    },
    DirtyWorktree,
    NestedRepository {
        path: String,
        reason: shared_errors::NestedReason,
    },
    CommitOutsideRewritableRange {
        #[serde(rename = "commitOid")]
        commit_oid: String,
    },
    MergeCommitUnsupported {
        #[serde(rename = "commitOid")]
        commit_oid: String,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationConsequence {
    pub operation: DestructiveOperation,
    pub discarded_commits: Vec<CommitNode>,
    pub deleted_refs: Vec<String>,
    pub discarded_paths: Vec<String>,
    pub changed_paths: Vec<String>,
    pub removed_worktree_paths: Vec<String>,
    pub truncated: bool,
    pub blockers: Vec<ConsequenceBlocker>,
    #[serde(default)]
    pub remote_rewrite: Option<RemoteRewrite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss: Option<DeletionLoss>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches_above: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub landed: Vec<String>,
    #[serde(default, skip_serializing_if = "SignatureLoss::is_none")]
    pub signatures: SignatureLoss,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureLoss {
    pub commits: usize,
}

impl SignatureLoss {
    pub fn is_none(&self) -> bool {
        self.commits == 0
    }

    pub fn sentence(&self) -> Option<String> {
        (!self.is_none())
            .then(|| format!("{} signed commit(s) lose their signature.", self.commits))
    }
}

pub fn branches_above_sentence(branches: &[String]) -> Option<String> {
    let mut named = branches.iter().take(MAX_NAMED_BRANCHES).cloned().collect::<Vec<_>>();
    if branches.len() > MAX_NAMED_BRANCHES {
        named.push(format!("{} more", branches.len() - MAX_NAMED_BRANCHES));
    }
    (!named.is_empty()).then(|| {
        format!("Branches built on rewritten commits keep the old ones: {}.", named.join(", "))
    })
}

impl OperationConsequence {
    pub fn unchanged(operation: DestructiveOperation) -> Self {
        Self {
            operation,
            discarded_commits: Vec::new(),
            deleted_refs: Vec::new(),
            discarded_paths: Vec::new(),
            changed_paths: Vec::new(),
            removed_worktree_paths: Vec::new(),
            truncated: false,
            blockers: Vec::new(),
            remote_rewrite: None,
            loss: None,
            branches_above: Vec::new(),
            landed: Vec::new(),
            signatures: SignatureLoss::default(),
        }
    }

    pub fn loss_sentences(&self) -> Vec<String> {
        let Some(loss) = &self.loss else {
            return self.landed.clone();
        };
        let at_least = if self.truncated { "At least " } else { "" };
        let mut sentences = match loss {
            DeletionLoss::Branches { merged, published } => vec![
                match self.discarded_commits.len() {
                    0 => "No commits are lost: another branch, tag or HEAD keeps them.".to_owned(),
                    lost => {
                        format!("{at_least}{lost} commit(s) would be reachable from nowhere else.")
                    }
                },
                match merged {
                    Some(true) => "Merged: yes.",
                    Some(false) => "Merged: no.",
                    None => "Merged: not known.",
                }
                .to_owned(),
                if *published { "Published: yes." } else { "Published: no." }.to_owned(),
            ],
            DeletionLoss::Tag { commit_reachable } => vec![
                match commit_reachable {
                    Some(true) => "The tagged commit stays reachable without this tag.",
                    Some(false) => "Nothing else reaches the tagged commit.",
                    None => "Whether the tagged object stays reachable is not known.",
                }
                .to_owned(),
            ],
            DeletionLoss::Stash { files, only_copy } => vec![
                format!("{at_least}{files} file(s) are in this stash."),
                if *only_copy {
                    "No branch or tag holds these changes: this is the only copy."
                } else {
                    "A branch or tag also holds this commit."
                }
                .to_owned(),
            ],
            DeletionLoss::Files { files, bytes, unsaved } => vec![
                format!("{at_least}{files} file(s), {bytes} bytes on disk."),
                match *unsaved {
                    0 => "A copy is kept under Discarded changes.".to_owned(),
                    lost if lost == *files => {
                        format!("No copy can be kept: {lost} file(s) would be gone for good.")
                    }
                    lost => format!(
                        "{lost} file(s) cannot be saved and would be gone for good; a copy of \
                         the rest is kept under Discarded changes."
                    ),
                },
            ],
        };
        sentences.extend(self.landed.iter().cloned());
        sentences
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRewrite {
    pub published_commits: usize,
    #[serde(default)]
    pub capped: bool,
    #[serde(default)]
    pub incomplete: bool,
    pub branches: std::collections::BTreeMap<String, usize>,
    #[serde(default)]
    pub last_fetched_unix: Option<i64>,
    #[serde(default)]
    pub touches_default_branch: Option<bool>,
    pub own_branch: bool,
    #[serde(default)]
    pub rewritten_branch: Option<String>,
}

const INCOMPLETE_CHECK_TEXT: &str =
    "Could not check all remote branches. These commits might already be on a remote.";

pub const MAX_CONSEQUENCE_ENTRIES: usize = 5_000;
const MAX_NAMED_BRANCHES: usize = 3;

impl RemoteRewrite {
    fn sorted_branches(&self) -> Vec<(&String, &usize)> {
        let mut branches = self.branches.iter().collect::<Vec<_>>();
        branches.sort_by_key(|(name, _)| {
            self.rewritten_branch.as_deref() != name.split_once('/').map(|(_, local)| local)
        });
        branches
    }

    fn places_text(&self) -> String {
        let branches = self.sorted_branches();
        let mut places = branches
            .into_iter()
            .take(MAX_NAMED_BRANCHES)
            .map(|(name, count)| match self.published_commits {
                1 => name.clone(),
                _ => format!("{count} on {name}"),
            })
            .collect::<Vec<_>>();
        if self.branches.len() > MAX_NAMED_BRANCHES {
            places.push(format!("{} more", self.branches.len() - MAX_NAMED_BRANCHES));
        }
        places.join(", ")
    }

    fn places_text_short(&self) -> String {
        let mut branches = self.sorted_branches().into_iter();
        match branches.next() {
            None => String::new(),
            Some((name, _)) => match branches.count() {
                0 => name.clone(),
                rest => format!("{name} and {rest} more"),
            },
        }
    }

    fn consequence_sentence(&self) -> &'static str {
        match (self.touches_default_branch, self.own_branch) {
            (Some(true), _) => "Default branch: revert is safer, others may have this.",
            (_, true) => "These are your commits.",
            _ => "Others may have this work.",
        }
    }

    fn published_sentence(&self, places: String) -> String {
        match (self.published_commits, self.capped) {
            (1, false) => format!("1 commit is already on {places}"),
            (count, false) => format!("{count} commits are already on a remote ({places})"),
            (count, true) => {
                format!("At least {count} commits are already on a remote ({places})")
            }
        }
    }

    pub fn warning_text(&self, fetch_note: Option<&str>) -> String {
        if self.published_commits == 0 {
            return match (self.capped, self.incomplete) {
                (true, _) => format!(
                    "Only the newest {MAX_CONSEQUENCE_ENTRIES} commits were checked; none were found on a remote. Older commits might already be published."
                ),
                (false, true) => INCOMPLETE_CHECK_TEXT.to_owned(),
                (false, false) => String::new(),
            };
        }
        let published = self.published_sentence(self.places_text());
        let warning = format!(
            "{published}. {} Rewriting needs a remote overwrite.",
            self.consequence_sentence()
        );
        match fetch_note {
            Some(note) => format!("{warning} Last fetch: {note}."),
            None => format!("{warning} The time of the last fetch is not known."),
        }
    }

    pub fn summary_text(&self, fetch_note: Option<&str>) -> String {
        if self.published_commits == 0 {
            return self.warning_text(fetch_note);
        }
        let published = self.published_sentence(self.places_text_short());
        format!("Rewriting needs a remote overwrite. {} {published}.", self.consequence_sentence())
    }
}

mod feedback;
pub use feedback::{
    FeedbackAttachment, FeedbackAttachmentKind, FeedbackDraft, FeedbackKind, FeedbackLogPreview,
    FeedbackReceipt, FeedbackReporter,
};

mod issue_source;
mod issue_tracker;
pub use issue_source::{
    ConnectedIssue, IssueComment, IssueDetails, IssueRelation, IssueSource, JiraAttachment,
    JiraDetails, JiraFieldKind,
};
pub use issue_tracker::{
    IssueTransition, MAX_REPOSITORY_ISSUE_PREFIXES, NewTrackerIssue, RepositoryTrackerBinding,
    RepositoryTrackerBindingsOutcome, TrackerAsset, TrackerAssignee, TrackerColor,
    TrackerConnection, TrackerField, TrackerFieldUpdate, TrackerIssueListFailure,
    TrackerIssueListOutcome, TrackerIssueOutcome, TrackerIssuePreview, TrackerLatestComment,
    TrackerLinkType, TrackerLinkedIssue, TrackerProject, TrackerProjectLookupFailure,
    TrackerSource, TrackerStateCategory, TrackerSubtaskProgress, TrackerUnavailableReason,
    derive_tracker_connection, validate_tracker_connection,
};

mod repository_provider_link;
pub use repository_provider_link::{
    ForwardRepositoryLinkOutcome, ForwardRepositoryLinkResolution, LinkedProviderRepository,
    MappedProviderRepository, RemoteBranchReviewUnavailableReason,
    ResolveRemoteBranchReviewRequest, ResolveRemoteBranchReviewResolution,
    ReverseRepositoryLinkResolution, ReviewTabRepositoryResolution, StaleRemoteUrl,
    UnrecognizedRemote,
};
