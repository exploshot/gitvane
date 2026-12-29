use crate::pr_query::PrQueryState;
use crate::provider::{ProviderKind, ProviderRequestState};
use crate::pull_request_ipc::PrReviewDecision;

macro_rules! stack_type {
    (record $name:ident { $($fields:tt)* }) => {
        #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct $name { $($fields)* }
    };
    (enumeration $name:ident { $($variants:tt)* }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($variants)* }
    };
    (tagged $name:ident { $($variants:tt)* }) => {
        #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind", deny_unknown_fields)]
        pub enum $name { $($variants)* }
    };
}

pub const STACK_SCHEMA_VERSION: u32 = 2;

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct StackId(String);

impl StackId {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct StackOperationId(String);

impl StackOperationId {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

stack_type!(enumeration ForeignStackTool {
    GhStack,
    Graphite,
    GitButler,
});

stack_type!(tagged StackProvenance {
    Native {},
    Imported { record: StackImportRecord },
    DiscoveredFromProvider { provider: ProviderKind },
});

stack_type!(record StackForeignSnapshot {
    pub tool: ForeignStackTool,
    pub location: String,
    pub detected_format: String,
    pub detected_version: String,
    pub digest: String,
});

stack_type!(record StackImportRecord {
    pub snapshot: StackForeignSnapshot,
    pub imported_at_unix_ms: i64,
});

stack_type!(record StackProviderBinding {
    pub provider: ProviderKind,
    pub account_id: String,
    pub remote_repository_id: String,
    pub source_repository_id: Option<String>,
    pub change_request_number: u64,
    pub last_seen_head_oid: String,
    pub target_branch: String,
    pub state: ProviderRequestState,
});

stack_type!(record StackNode {
    pub branch_name: String,
    pub tip_oid: String,
    pub provider_binding: Option<StackProviderBinding>,
});

stack_type!(record StackBranchCommit {
    pub oid: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_run: Option<String>,
});

stack_type!(record StackBranchPullRequest {
    pub state: PrQueryState,
    pub ci_status: Option<String>,
    pub review_decision: Option<PrReviewDecision>,
    pub stale: bool,
});

stack_type!(enumeration StackBranchUnavailable {
    MissingBranch,
    MissingParent,
    NoCommonAncestor,
});

stack_type!(record StackBranchSummary {
    pub branch_name: String,
    pub parent_branch: String,
    pub parent_tip_oid: Option<String>,
    pub base_oid: Option<String>,
    pub tip_oid: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files_changed: u32,
    pub additions: u64,
    pub deletions: u64,
    pub commits: Vec<StackBranchCommit>,
    pub commits_truncated: bool,
    pub checked_out: bool,
    pub can_adopt_tip: bool,
    pub pull_request: Option<StackBranchPullRequest>,
    pub unavailable: Option<StackBranchUnavailable>,
});

stack_type!(record StackEdge {
    pub child_branch: String,
    pub parent_branch: String,
    pub fork_oid: String,
    pub primary: bool,
});

stack_type!(record StackNativeChainOverride {
    pub fork_branch: String,
    pub native_child_branch: String,
});

stack_type!(record Stack {
    pub id: StackId,
    pub repository_identity: String,
    pub trunk_branch: String,
    #[serde(default)]
    pub display_name: Option<String>,
    pub schema_version: u32,
    pub provenance: StackProvenance,
    pub nodes: Vec<StackNode>,
    pub edges: Vec<StackEdge>,
    pub native_chain_overrides: Vec<StackNativeChainOverride>,
    #[serde(default)]
    pub frozen_branches: Vec<String>,
});

stack_type!(record StackDiscoveryRejection {
    pub branch_names: Vec<String>,
    pub reason: String,
});

stack_type!(record StackListing {
    pub stacks: Vec<Stack>,
    pub candidates: Vec<StackDiscoveryCandidate>,
    pub rejected: Vec<StackDiscoveryRejection>,
    pub discovery_state: StackDiscoveryState,
});

stack_type!(enumeration StackDiscoveryState {
    Available,
    RepositoryUnavailable,
});

stack_type!(record StackDiscoveryCandidate {
    pub stack: Stack,
    pub overlapping_stack_ids: Vec<StackId>,
});

stack_type!(enumeration StackUnimportableReason {
    BranchMissing,
    BranchNameInvalid,
    ParentMissing,
    ForkNotAncestor,
    ForkMissing,
    ShapeUnsupported,
    BranchInSeveralStacks,
    BranchArchived,
});

stack_type!(record StackUnimportableItem {
    pub branch_name: String,
    pub parent_branch: Option<String>,
    pub reason: StackUnimportableReason,
});

stack_type!(enumeration StackMembershipKeep {
    Existing,
    Imported,
});

stack_type!(record StackMembershipChoice {
    pub branch_name: String,
    pub existing_stack_id: StackId,
    pub imported_stack_id: StackId,
    pub keep: StackMembershipKeep,
});

stack_type!(record StackImportBindingHint {
    pub branch_name: String,
    pub change_request_number: u64,
});

stack_type!(enumeration StackImportVerificationReason {
    NoRemote,
    UnsupportedRemote,
    NoMatchingAccount,
    NoMatchingRepository,
    NoMatchingRequest,
    BaseMismatch,
    Ambiguous,
    ProviderUnavailable,
    RateLimited,
    Unauthorized,
    Forbidden,
    ServerError,
    NotFound,
});

stack_type!(record StackImportVerificationIssue {
    pub hint: StackImportBindingHint,
    pub reason: StackImportVerificationReason,
});

stack_type!(record StackImportPreview {
    pub snapshot: StackForeignSnapshot,
    pub stacks: Vec<Stack>,
    pub unimportable: Vec<StackUnimportableItem>,
    pub membership_choices: Vec<StackMembershipChoice>,
    pub binding_hints: Vec<StackImportBindingHint>,
    pub frozen_branches: Vec<String>,
});

stack_type!(record StackImportOutcome {
    pub record: StackImportRecord,
    pub imported_stacks: Vec<Stack>,
    pub rewritten_stacks: Vec<Stack>,
    pub removed_stack_ids: Vec<StackId>,
    pub verification_issues: Vec<StackImportVerificationIssue>,
});

stack_type!(enumeration StackMergeKind {
    MergeCommit,
    Rebase,
    Squash,
});

stack_type!(enumeration StackMergeProviderHint {
    Unknown,
    MergeCommit,
    Rebase,
    Squash,
});

stack_type!(record StackMergedParent {
    pub parent_branch: String,
    pub merge_kind: StackMergeKind,
});

stack_type!(record StackMergePatchPairing {
    pub branch_commit_oid: String,
    pub upstream_commit_oid: String,
});

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum StackMergeDetection {
    NotMerged,
    Merged {
        merge_kind: StackMergeKind,
        matched: Vec<StackMergePatchPairing>,
    },
    PartiallyMerged {
        merge_kind: StackMergeKind,
        matched: Vec<StackMergePatchPairing>,
        unmatched_branch_commits: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum StackNodeOutcome {
    InSync,
    ParentMoved { moved_parents: Vec<String> },
    TipMovedExternally,
    ParentMovedAndTipMovedExternally { moved_parents: Vec<String> },
    ParentMerged { merged_parents: Vec<StackMergedParent> },
    Conflicted,
    Orphaned,
    JoinBlocked { unmerged_secondary_parents: Vec<String> },
}

stack_type!(record StackReconciliation {
    pub branch_name: String,
    pub outcome: StackNodeOutcome,
});

stack_type!(record ObservedBranchTip {
    pub branch_name: String,
    pub current_tip_oid: String,
});

stack_type!(enumeration StackOperationKind {
    Restack,
    Submit,
    Import,
});

stack_type!(record StackPause {
    pub branch_name: String,
    pub worktree_path: String,
    pub conflicted_paths: Vec<String>,
    pub diverged_paths: Vec<String>,
    pub blocked_descendants: Vec<String>,
    pub reason: StackPauseReason,
});

stack_type!(enumeration StackPauseReason {
    Conflict,
    JoinTreeDiverged,
    Cancelled,
});

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum StackOperationState {
    Planned,
    Running,
    Paused { pauses: Vec<StackPause> },
    Completed,
    Aborted,
    Failed { detail: String },
}

stack_type!(tagged StackStepAction {
    RefUpdate {
        ref_name: String,
        expected_oid: String,
        new_oid: String,
        backup_ref: String,
    },
    Push {
        remote_name: String,
        expected_remote_oid: Option<String>,
        new_oid: String,
    },
    RetargetBase {
        change_request_number: u64,
        target_branch: String,
    },
    RecordImport {
        imported_stack_id: StackId,
    },
    LeasePush {
        remote_name: String,
        layer: StackSubmissionLayer,
        lease_fence: StackSubmissionRemoteTip,
    },
    CreateChangeRequest {
        branch_name: String,
        target_branch: String,
        account_id: String,
        repository: ProviderRepositoryKey,
    },
    SubmissionRetargetBase {
        branch_name: String,
        binding: StackProviderBinding,
        projected_base: StackProjectedBase,
    },
    UnstackPullRequest {
        branch_name: String,
        binding: StackProviderBinding,
        projected_chain: StackProjectedChain,
    },
    AddToNativeStack {
        branch_name: String,
        binding: StackProviderBinding,
        projected_chain: StackProjectedChain,
    },
    CreateNativeStack {
        projected_chain: StackProjectedChain,
        bindings: Vec<StackProviderBinding>,
    },
});

stack_type!(enumeration StackStepState {
    Pending,
    Dispatching,
    Applied,
    NotApplied,
    Diverged,
    Failed,
    Uncertain,
    RolledBack,
    Skipped,
});

stack_type!(enumeration StackResolutionTier {
    CherryPick,
    SyntheticAnchor,
    // Persisted by store migration 35.
    Structural,
});

stack_type!(enumeration StackResolutionProvenance {
    Automatic,
    HumanApproved,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackResolutionDetail {
    pub engine_version: u32,
    pub provenance: StackResolutionProvenance,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", try_from = "StackOperationStepWire")]
pub struct StackOperationStep {
    pub ordinal: u32,
    pub branch_name: String,
    pub action: StackStepAction,
    pub state: StackStepState,
    pub resolution: Option<StackResolutionTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_detail: Option<StackResolutionDetail>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StackOperationStepWire {
    ordinal: u32,
    branch_name: String,
    action: StackStepAction,
    state: StackStepState,
    resolution: Option<StackResolutionTier>,
    #[serde(default)]
    resolution_detail: Option<StackResolutionDetail>,
}

impl TryFrom<StackOperationStepWire> for StackOperationStep {
    type Error = &'static str;

    fn try_from(wire: StackOperationStepWire) -> std::result::Result<Self, Self::Error> {
        if !Self::resolution_detail_matches_tier(wire.resolution, wire.resolution_detail) {
            return Err("resolution detail must accompany only the structural tier");
        }
        Ok(Self {
            ordinal: wire.ordinal,
            branch_name: wire.branch_name,
            action: wire.action,
            state: wire.state,
            resolution: wire.resolution,
            resolution_detail: wire.resolution_detail,
        })
    }
}

impl StackOperationStep {
    pub fn resolution_detail_matches_tier(
        resolution: Option<StackResolutionTier>,
        detail: Option<StackResolutionDetail>,
    ) -> bool {
        (resolution == Some(StackResolutionTier::Structural)) == detail.is_some()
    }
}

stack_type!(record StackOperation {
    pub id: StackOperationId,
    pub stack_id: StackId,
    pub kind: StackOperationKind,
    pub state: StackOperationState,
    pub steps: Vec<StackOperationStep>,
    pub merge_base_collapses: Vec<StackNodeMergeBaseCollapse>,
    pub created_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
});

stack_type!(record StackSubmissionPreviewRequest {
    #[serde(default)]
    pub root_branch: Option<String>,
    pub repo_path: String,
    pub stack_id: StackId,
});

stack_type!(record StackSubmissionLayer {
    pub branch_name: String,
    pub tip_oid: String,
    pub provider_binding: Option<StackProviderBinding>,
});

stack_type!(tagged StackSubmissionRemoteTip {
    Absent,
    AtOid { oid: String },
});

stack_type!(record StackSubmissionObservedTip {
    pub branch_name: String,
    pub tip: StackSubmissionRemoteTip,
});

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRepositoryKey {
    pub provider: ProviderKind,
    pub remote_repository_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeRequestKey {
    pub repository: ProviderRepositoryKey,
    pub number: u64,
}

stack_type!(tagged StackProviderSyncStep {
    UnstackPullRequest {
        pull_request: ChangeRequestKey,
        stack_number: u64,
    },
    RetargetChangeRequestBase {
        change_request: ChangeRequestKey,
        branch_name: String,
        target_branch: String,
    },
    AddToNativeStack {
        pull_request: ChangeRequestKey,
        stack_number: u64,
    },
    CreateNativeStack {
        repository: ProviderRepositoryKey,
        pull_requests_bottom_to_top: Vec<u64>,
    },
});

stack_type!(tagged StackSubmissionAction {
    LeasePush {
        layer: StackSubmissionLayer,
        lease_fence: StackSubmissionRemoteTip,
    },
    CreateChangeRequest {
        branch_name: String,
        target_branch: String,
        account_id: String,
        repository: ProviderRepositoryKey,
    },
    RetargetBase {
        branch_name: String,
        binding: StackProviderBinding,
        projected_base: StackProjectedBase,
    },
    UnstackPullRequest {
        branch_name: String,
        binding: StackProviderBinding,
        projected_chain: StackProjectedChain,
    },
    AddToNativeStack {
        branch_name: String,
        binding: StackProviderBinding,
        projected_chain: StackProjectedChain,
    },
    CreateNativeStack {
        projected_chain: StackProjectedChain,
        bindings: Vec<StackProviderBinding>,
    },
});

stack_type!(record StackSubmissionPreview {
    #[serde(default)]
    pub root_branch: Option<String>,
    pub repository_identity: String,
    pub stack_id: StackId,
    pub stack_schema_version: u32,
    pub trunk_branch: String,
    pub remote_name: String,
    pub layers_bottom_to_top: Vec<StackSubmissionLayer>,
    pub observed_remote_tips: Vec<StackSubmissionObservedTip>,
    pub provider_sync_steps: Vec<StackProviderSyncStep>,
    pub planned_actions: Vec<StackSubmissionAction>,
    pub provider_projection: StackProviderProjection,
});

stack_type!(tagged StackSubmissionRejection {
    LeasePush {
        layer: StackSubmissionLayer,
        lease_fence: StackSubmissionRemoteTip,
        observed_remote_tip: StackSubmissionRemoteTip,
    },
    Provider {
        action: StackSubmissionAction,
    },
});

stack_type!(record StackSubmissionUncertainDelivery {
    pub confirmed_actions: Vec<StackSubmissionAction>,
    pub uncertain_action: StackSubmissionAction,
    pub unattempted_actions: Vec<StackSubmissionAction>,
});

stack_type!(tagged StackSubmissionOutcome {
    Completed,
    Rejected {
        first_rejection: StackSubmissionRejection,
        inconsistent_provider_bindings: Vec<StackProviderBinding>,
        unattempted_actions: Vec<StackSubmissionAction>,
    },
    Uncertain {
        delivery: StackSubmissionUncertainDelivery,
    },
});

stack_type!(record StackSubmissionReceipt {
    pub operation_id: StackOperationId,
    pub outcome: StackSubmissionOutcome,
});

stack_type!(record StackAffectedRef {
    pub ref_name: String,
    pub current_oid: String,
    pub proposed_oid: Option<String>,
});

stack_type!(enumeration StackNodePreviewVerdict {
    Unchanged,
    Clean,
    AutoResolved,
    NeedsResolution,
    JoinTreeDiverged,
    BlockedByUpstreamConflict,
});

// The synthetic anchor's own verdict, so a pause caused by a
// declined anchor is not read as a plain content conflict.
stack_type!(enumeration StackSyntheticAnchorVerdict {
    Recovered,
    DeclinedUpstreamPartiallyMerged,
    DeclinedUpstreamRebaseMerged,
    DeclinedForkPatchUnpaired,
    Unrecorded,
});

stack_type!(record StackMergeBaseCollapse {
    pub fork_oid: String,
    pub graph_merge_base_oid: String,
    pub recovered_anchor_oid: Option<String>,
    pub anchor_verdict: StackSyntheticAnchorVerdict,
});

stack_type!(record StackNodeMergeBaseCollapse {
    pub branch_name: String,
    pub collapse: StackMergeBaseCollapse,
});

pub const MAX_STACK_PREVIEW_CONFLICT_PATHS: usize = 20;

stack_type!(record StackNodePreview {
    pub branch_name: String,
    pub verdict: StackNodePreviewVerdict,
    pub merge_base_collapse: Option<StackMergeBaseCollapse>,
    pub conflicted_paths: Vec<String>,
    pub more_conflicted_paths: usize,
});

stack_type!(record StackPreviewEdge {
    pub child_branch: String,
    pub parent_branch: String,
    pub primary: bool,
    pub child_oid: Option<String>,
});

stack_type!(record StackPreview {
    #[serde(default)]
    pub root_branch: Option<String>,
    pub stack_id: StackId,
    pub operation_kind: StackOperationKind,
    pub affected_refs: Vec<StackAffectedRef>,
    pub nodes: Vec<StackNodePreview>,
    pub before_edges: Vec<StackPreviewEdge>,
    pub after_edges: Vec<StackPreviewEdge>,
    #[serde(default)]
    pub leaving_branches: Vec<String>,
    #[serde(default, skip_serializing_if = "crate::SignatureLoss::is_none")]
    pub signatures: crate::SignatureLoss,
});

stack_type!(record StackProjectedChain {
    pub bottom_to_top_branches: Vec<String>,
});

stack_type!(record StackProjectedBase {
    pub branch_name: String,
    pub target_branch: String,
});

stack_type!(enumeration StackUnprojectedReason {
    SecondaryParent,
    FanOutSibling,
    CrossRepository,
});

stack_type!(record StackUnprojectedEdge {
    pub child_branch: String,
    pub parent_branch: String,
    pub reason: StackUnprojectedReason,
});

stack_type!(enumeration StackOverrideRejectionReason {
    ChildIsJoin,
    ChildUnbound,
    ProviderWithoutNativeStacks,
    ChangeRequestNotOpen,
    CrossRepository,
    ForkNotNative,
});

stack_type!(record StackRejectedOverride {
    pub fork_branch: String,
    pub native_child_branch: String,
    pub reason: StackOverrideRejectionReason,
});

stack_type!(record StackProviderProjection {
    pub stack_id: StackId,
    pub native_chains: Vec<StackProjectedChain>,
    pub native_child_by_branch: std::collections::BTreeMap<String, String>,
    pub base_chains: Vec<StackProjectedChain>,
    pub change_request_bases: Vec<StackProjectedBase>,
    pub unprojected_edges: Vec<StackUnprojectedEdge>,
    pub rejected_overrides: Vec<StackRejectedOverride>,
});

stack_type!(record StackNavigationLink {
    pub branch_name: String,
    pub change_request_number: Option<u64>,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNavigationPosition {
    pub index: u32,
    pub count: u32,
}

// gate_open is derived by git_engine::stack_navigation_view
// and blocks nothing.
stack_type!(record StackNavigationJoin {
    pub secondary_parents: Vec<StackNavigationLink>,
    pub gate_open: bool,
});

stack_type!(record StackNavigationView {
    pub stack_id: StackId,
    pub branch_name: String,
    pub position: StackNavigationPosition,
    pub parents: Vec<StackNavigationLink>,
    pub children: Vec<StackNavigationLink>,
    pub join: Option<StackNavigationJoin>,
});

stack_type!(record StackRestoredRef {
    pub branch_name: String,
    pub ref_name: String,
    pub restored_oid: String,
    pub reverted_oid: String,
});

stack_type!(record StackBackupRestore {
    pub operation_id: StackOperationId,
    pub stack_id: StackId,
    pub restored_refs: Vec<StackRestoredRef>,
});

stack_type!(record StackRestorePointBranch {
    pub branch_name: String,
    pub target_oid: String,
});

stack_type!(enumeration StackRestorePointRefusal {
    InvalidRef,
    OperationUnavailable,
    StackUnavailable,
    OperationMismatch,
    OperationUnfinished,
    OperationInFlight,
    StackChanged,
    PointMissing,
    BranchMissing,
    TipDiverged,
    CheckoutStale,
    CheckoutStaleUnrefreshable,
    CheckoutMissing,
    AlreadyApplied,
});

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum StackRestorePointStatus {
    Restorable,
    Refused { reason: StackRestorePointRefusal },
}

stack_type!(record StackRestorePoint {
    pub operation_id: StackOperationId,
    pub stack_id: Option<StackId>,
    pub branches: Vec<StackRestorePointBranch>,
    pub written_at_unix_ms: Option<i64>,
    pub status: StackRestorePointStatus,
});

// Names one worktree left at the pre-restore tree by a partly
// applied restore, and the tree it was refreshed to.
stack_type!(record StackRefreshedCheckout {
    pub branch_name: String,
    pub worktree_path: String,
    pub head_oid: String,
    pub stale_oid: String,
});

stack_type!(record StackCheckoutRefresh {
    pub operation_id: StackOperationId,
    pub stack_id: StackId,
    pub refreshed_checkouts: Vec<StackRefreshedCheckout>,
});
