use crate::pr_query::PrQueryState;
use crate::provider::{ProviderKind, ProviderRequestState};
use crate::pull_request_ipc::PrReviewDecision;

pub const STACK_SCHEMA_VERSION: u32 = 2;

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    specta::Type,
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
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    specta::Type,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ForeignStackTool {
    GhStack,
    Graphite,
    GitButler,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum StackProvenance {
    Native {},
    Imported { record: StackImportRecord },
    DiscoveredFromProvider { provider: ProviderKind },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackForeignSnapshot {
    pub tool: ForeignStackTool,
    pub location: String,
    pub detected_format: String,
    pub detected_version: String,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackImportRecord {
    pub snapshot: StackForeignSnapshot,
    pub imported_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackProviderBinding {
    pub provider: ProviderKind,
    pub account_id: String,
    pub remote_repository_id: String,
    pub source_repository_id: Option<String>,
    pub change_request_number: u64,
    pub last_seen_head_oid: String,
    pub target_branch: String,
    pub state: ProviderRequestState,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNode {
    pub branch_name: String,
    pub tip_oid: String,
    pub provider_binding: Option<StackProviderBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackBranchCommit {
    pub oid: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackBranchPullRequest {
    pub state: PrQueryState,
    pub ci_status: Option<String>,
    pub review_decision: Option<PrReviewDecision>,
    pub stale: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackBranchUnavailable {
    MissingBranch,
    MissingParent,
    NoCommonAncestor,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackBranchSummary {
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackEdge {
    pub child_branch: String,
    pub parent_branch: String,
    pub fork_oid: String,
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNativeChainOverride {
    pub fork_branch: String,
    pub native_child_branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Stack {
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackDiscoveryRejection {
    pub branch_names: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackListing {
    pub stacks: Vec<Stack>,
    pub candidates: Vec<StackDiscoveryCandidate>,
    pub rejected: Vec<StackDiscoveryRejection>,
    pub discovery_state: StackDiscoveryState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackDiscoveryState {
    Available,
    RepositoryUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackDiscoveryCandidate {
    pub stack: Stack,
    pub overlapping_stack_ids: Vec<StackId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackUnimportableReason {
    BranchMissing,
    BranchNameInvalid,
    ParentMissing,
    ForkNotAncestor,
    ForkMissing,
    ShapeUnsupported,
    BranchInSeveralStacks,
    BranchArchived,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackUnimportableItem {
    pub branch_name: String,
    pub parent_branch: Option<String>,
    pub reason: StackUnimportableReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackMembershipKeep {
    Existing,
    Imported,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackMembershipChoice {
    pub branch_name: String,
    pub existing_stack_id: StackId,
    pub imported_stack_id: StackId,
    pub keep: StackMembershipKeep,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackImportBindingHint {
    pub branch_name: String,
    pub change_request_number: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackImportVerificationReason {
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackImportVerificationIssue {
    pub hint: StackImportBindingHint,
    pub reason: StackImportVerificationReason,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackImportPreview {
    pub snapshot: StackForeignSnapshot,
    pub stacks: Vec<Stack>,
    pub unimportable: Vec<StackUnimportableItem>,
    pub membership_choices: Vec<StackMembershipChoice>,
    pub binding_hints: Vec<StackImportBindingHint>,
    pub frozen_branches: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackImportOutcome {
    pub record: StackImportRecord,
    pub imported_stacks: Vec<Stack>,
    pub rewritten_stacks: Vec<Stack>,
    pub removed_stack_ids: Vec<StackId>,
    pub verification_issues: Vec<StackImportVerificationIssue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackMergeKind {
    MergeCommit,
    Rebase,
    Squash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackMergeProviderHint {
    Unknown,
    MergeCommit,
    Rebase,
    Squash,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackMergedParent {
    pub parent_branch: String,
    pub merge_kind: StackMergeKind,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackMergePatchPairing {
    pub branch_commit_oid: String,
    pub upstream_commit_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum StackMergeDetection {
    NotMerged,
    Merged {
        #[serde(rename = "mergeKind")]
        merge_kind: StackMergeKind,
        matched: Vec<StackMergePatchPairing>,
    },
    PartiallyMerged {
        #[serde(rename = "mergeKind")]
        merge_kind: StackMergeKind,
        matched: Vec<StackMergePatchPairing>,
        #[serde(rename = "unmatchedBranchCommits")]
        unmatched_branch_commits: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum StackNodeOutcome {
    InSync,
    ParentMoved {
        #[serde(rename = "movedParents")]
        moved_parents: Vec<String>,
    },
    TipMovedExternally,
    ParentMovedAndTipMovedExternally {
        #[serde(rename = "movedParents")]
        moved_parents: Vec<String>,
    },
    ParentMerged {
        #[serde(rename = "mergedParents")]
        merged_parents: Vec<StackMergedParent>,
    },
    Conflicted,
    Orphaned,
    JoinBlocked {
        #[serde(rename = "unmergedSecondaryParents")]
        unmerged_secondary_parents: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackReconciliation {
    pub branch_name: String,
    pub outcome: StackNodeOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedBranchTip {
    pub branch_name: String,
    pub current_tip_oid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackOperationKind {
    Restack,
    Submit,
    Import,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackPause {
    pub branch_name: String,
    pub worktree_path: String,
    pub conflicted_paths: Vec<String>,
    pub diverged_paths: Vec<String>,
    pub blocked_descendants: Vec<String>,
    pub reason: StackPauseReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackPauseReason {
    Conflict,
    JoinTreeDiverged,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum StackOperationState {
    Planned,
    Running,
    Paused { pauses: Vec<StackPause> },
    Completed,
    Aborted,
    Failed { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum StackStepAction {
    RefUpdate {
        #[serde(rename = "refName")]
        ref_name: String,
        #[serde(rename = "expectedOid")]
        expected_oid: String,
        #[serde(rename = "newOid")]
        new_oid: String,
        #[serde(rename = "backupRef")]
        backup_ref: String,
    },
    Push {
        #[serde(rename = "remoteName")]
        remote_name: String,
        #[serde(rename = "expectedRemoteOid")]
        expected_remote_oid: Option<String>,
        #[serde(rename = "newOid")]
        new_oid: String,
    },
    RetargetBase {
        #[serde(rename = "changeRequestNumber")]
        change_request_number: u64,
        #[serde(rename = "targetBranch")]
        target_branch: String,
    },
    RecordImport {
        #[serde(rename = "importedStackId")]
        imported_stack_id: StackId,
    },
    LeasePush {
        #[serde(rename = "remoteName")]
        remote_name: String,
        layer: StackSubmissionLayer,
        #[serde(rename = "leaseFence")]
        lease_fence: StackSubmissionRemoteTip,
    },
    CreateChangeRequest {
        #[serde(rename = "branchName")]
        branch_name: String,
        #[serde(rename = "targetBranch")]
        target_branch: String,
        #[serde(rename = "accountId")]
        account_id: String,
        repository: ProviderRepositoryKey,
    },
    SubmissionRetargetBase {
        #[serde(rename = "branchName")]
        branch_name: String,
        binding: StackProviderBinding,
        #[serde(rename = "projectedBase")]
        projected_base: StackProjectedBase,
    },
    UnstackPullRequest {
        #[serde(rename = "branchName")]
        branch_name: String,
        binding: StackProviderBinding,
        #[serde(rename = "projectedChain")]
        projected_chain: StackProjectedChain,
    },
    AddToNativeStack {
        #[serde(rename = "branchName")]
        branch_name: String,
        binding: StackProviderBinding,
        #[serde(rename = "projectedChain")]
        projected_chain: StackProjectedChain,
    },
    CreateNativeStack {
        #[serde(rename = "projectedChain")]
        projected_chain: StackProjectedChain,
        bindings: Vec<StackProviderBinding>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackStepState {
    Pending,
    Dispatching,
    Applied,
    NotApplied,
    Diverged,
    Failed,
    Uncertain,
    RolledBack,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackResolutionTier {
    CherryPick,
    SyntheticAnchor,
    // see NGG-548/549: persisted by store migration 35.
    Structural,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackResolutionProvenance {
    Automatic,
    HumanApproved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackResolutionDetail {
    pub engine_version: u32,
    pub provenance: StackResolutionProvenance,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackOperation {
    pub id: StackOperationId,
    pub stack_id: StackId,
    pub kind: StackOperationKind,
    pub state: StackOperationState,
    pub steps: Vec<StackOperationStep>,
    pub merge_base_collapses: Vec<StackNodeMergeBaseCollapse>,
    pub created_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackSubmissionPreviewRequest {
    #[serde(default)]
    pub root_branch: Option<String>,
    pub repo_path: String,
    pub stack_id: StackId,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackSubmissionLayer {
    pub branch_name: String,
    pub tip_oid: String,
    pub provider_binding: Option<StackProviderBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum StackSubmissionRemoteTip {
    Absent,
    AtOid { oid: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackSubmissionObservedTip {
    pub branch_name: String,
    pub tip: StackSubmissionRemoteTip,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRepositoryKey {
    pub provider: ProviderKind,
    pub remote_repository_id: String,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeRequestKey {
    pub repository: ProviderRepositoryKey,
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum StackProviderSyncStep {
    UnstackPullRequest {
        #[serde(rename = "pullRequest")]
        pull_request: ChangeRequestKey,
        #[serde(rename = "stackNumber")]
        stack_number: u64,
    },
    RetargetChangeRequestBase {
        #[serde(rename = "changeRequest")]
        change_request: ChangeRequestKey,
        #[serde(rename = "branchName")]
        branch_name: String,
        #[serde(rename = "targetBranch")]
        target_branch: String,
    },
    AddToNativeStack {
        #[serde(rename = "pullRequest")]
        pull_request: ChangeRequestKey,
        #[serde(rename = "stackNumber")]
        stack_number: u64,
    },
    CreateNativeStack {
        repository: ProviderRepositoryKey,
        #[serde(rename = "pullRequestsBottomToTop")]
        pull_requests_bottom_to_top: Vec<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum StackSubmissionAction {
    LeasePush {
        layer: StackSubmissionLayer,
        #[serde(rename = "leaseFence")]
        lease_fence: StackSubmissionRemoteTip,
    },
    CreateChangeRequest {
        #[serde(rename = "branchName")]
        branch_name: String,
        #[serde(rename = "targetBranch")]
        target_branch: String,
        #[serde(rename = "accountId")]
        account_id: String,
        repository: ProviderRepositoryKey,
    },
    RetargetBase {
        #[serde(rename = "branchName")]
        branch_name: String,
        binding: StackProviderBinding,
        #[serde(rename = "projectedBase")]
        projected_base: StackProjectedBase,
    },
    UnstackPullRequest {
        #[serde(rename = "branchName")]
        branch_name: String,
        binding: StackProviderBinding,
        #[serde(rename = "projectedChain")]
        projected_chain: StackProjectedChain,
    },
    AddToNativeStack {
        #[serde(rename = "branchName")]
        branch_name: String,
        binding: StackProviderBinding,
        #[serde(rename = "projectedChain")]
        projected_chain: StackProjectedChain,
    },
    CreateNativeStack {
        #[serde(rename = "projectedChain")]
        projected_chain: StackProjectedChain,
        bindings: Vec<StackProviderBinding>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackSubmissionPreview {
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfirmStackSubmissionRequest {
    pub repo_path: String,
    pub preview: StackSubmissionPreview,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum StackSubmissionRejection {
    LeasePush {
        layer: StackSubmissionLayer,
        #[serde(rename = "leaseFence")]
        lease_fence: StackSubmissionRemoteTip,
        #[serde(rename = "observedRemoteTip")]
        observed_remote_tip: StackSubmissionRemoteTip,
    },
    Provider {
        action: StackSubmissionAction,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackSubmissionUncertainDelivery {
    pub confirmed_actions: Vec<StackSubmissionAction>,
    pub uncertain_action: StackSubmissionAction,
    pub unattempted_actions: Vec<StackSubmissionAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum StackSubmissionOutcome {
    Completed,
    Rejected {
        #[serde(rename = "firstRejection")]
        first_rejection: StackSubmissionRejection,
        #[serde(rename = "inconsistentProviderBindings")]
        inconsistent_provider_bindings: Vec<StackProviderBinding>,
        #[serde(rename = "unattemptedActions")]
        unattempted_actions: Vec<StackSubmissionAction>,
    },
    Uncertain {
        delivery: StackSubmissionUncertainDelivery,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackSubmissionReceipt {
    pub operation_id: StackOperationId,
    pub outcome: StackSubmissionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackAffectedRef {
    pub ref_name: String,
    pub current_oid: String,
    pub proposed_oid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackNodePreviewVerdict {
    Unchanged,
    Clean,
    AutoResolved,
    NeedsResolution,
    JoinTreeDiverged,
    BlockedByUpstreamConflict,
}

// see NGG-427: the synthetic anchor's own verdict, so a pause caused by a
// declined anchor is not read as a plain content conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackSyntheticAnchorVerdict {
    Recovered,
    DeclinedUpstreamPartiallyMerged,
    DeclinedUpstreamRebaseMerged,
    DeclinedForkPatchUnpaired,
    Unrecorded,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackMergeBaseCollapse {
    pub fork_oid: String,
    pub graph_merge_base_oid: String,
    pub recovered_anchor_oid: Option<String>,
    pub anchor_verdict: StackSyntheticAnchorVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNodeMergeBaseCollapse {
    pub branch_name: String,
    pub collapse: StackMergeBaseCollapse,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNodePreview {
    pub branch_name: String,
    pub verdict: StackNodePreviewVerdict,
    pub merge_base_collapse: Option<StackMergeBaseCollapse>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackPreviewEdge {
    pub child_branch: String,
    pub parent_branch: String,
    pub primary: bool,
    pub child_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackPreview {
    #[serde(default)]
    pub root_branch: Option<String>,
    pub stack_id: StackId,
    pub operation_kind: StackOperationKind,
    pub affected_refs: Vec<StackAffectedRef>,
    pub nodes: Vec<StackNodePreview>,
    pub before_edges: Vec<StackPreviewEdge>,
    pub after_edges: Vec<StackPreviewEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackProjectedChain {
    pub bottom_to_top_branches: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackProjectedBase {
    pub branch_name: String,
    pub target_branch: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackUnprojectedReason {
    SecondaryParent,
    FanOutSibling,
    CrossRepository,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackUnprojectedEdge {
    pub child_branch: String,
    pub parent_branch: String,
    pub reason: StackUnprojectedReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackOverrideRejectionReason {
    ChildIsJoin,
    ChildUnbound,
    ProviderWithoutNativeStacks,
    ChangeRequestNotOpen,
    CrossRepository,
    ForkNotNative,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackRejectedOverride {
    pub fork_branch: String,
    pub native_child_branch: String,
    pub reason: StackOverrideRejectionReason,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackProviderProjection {
    pub stack_id: StackId,
    pub native_chains: Vec<StackProjectedChain>,
    pub native_child_by_branch: std::collections::BTreeMap<String, String>,
    pub base_chains: Vec<StackProjectedChain>,
    pub change_request_bases: Vec<StackProjectedBase>,
    pub unprojected_edges: Vec<StackUnprojectedEdge>,
    pub rejected_overrides: Vec<StackRejectedOverride>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNavigationLink {
    pub branch_name: String,
    pub change_request_number: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNavigationPosition {
    pub index: u32,
    pub count: u32,
}

// see NGG-413: gate_open is derived by git_engine::stack_navigation_view;
// non-blocking per NGG-378 S11 (stacked-prs-plan.md section S11).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNavigationJoin {
    pub secondary_parents: Vec<StackNavigationLink>,
    pub gate_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackNavigationView {
    pub stack_id: StackId,
    pub branch_name: String,
    pub position: StackNavigationPosition,
    pub parents: Vec<StackNavigationLink>,
    pub children: Vec<StackNavigationLink>,
    pub join: Option<StackNavigationJoin>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackRestoredRef {
    pub branch_name: String,
    pub ref_name: String,
    pub restored_oid: String,
    pub reverted_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackBackupRestore {
    pub operation_id: StackOperationId,
    pub stack_id: StackId,
    pub restored_refs: Vec<StackRestoredRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackRestorePointBranch {
    pub branch_name: String,
    pub target_oid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackRestorePointRefusal {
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum StackRestorePointStatus {
    Restorable,
    Refused { reason: StackRestorePointRefusal },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackRestorePoint {
    pub operation_id: StackOperationId,
    pub stack_id: Option<StackId>,
    pub branches: Vec<StackRestorePointBranch>,
    pub written_at_unix_ms: Option<i64>,
    pub status: StackRestorePointStatus,
}

// see NGG-426: names one worktree left at the pre-restore tree by a partly
// applied restore, and the tree it was refreshed to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackRefreshedCheckout {
    pub branch_name: String,
    pub worktree_path: String,
    pub head_oid: String,
    pub stale_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackCheckoutRefresh {
    pub operation_id: StackOperationId,
    pub stack_id: StackId,
    pub refreshed_checkouts: Vec<StackRefreshedCheckout>,
}
