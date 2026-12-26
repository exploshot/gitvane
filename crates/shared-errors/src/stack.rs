use crate::render_conflict_paths;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StackRejection {
    #[error("stack schema version {found} is not supported; this build reads version {supported}")]
    SchemaVersionUnsupported { found: u32, supported: u32 },
    #[error("stack id must not be empty")]
    StackIdEmpty,
    #[error("stack '{stack_id}' has no nodes to land")]
    LandEmpty { stack_id: String },
    #[error(
        "remote-tracking trunk '{remote}/{trunk_branch}' is unavailable or out of date; fetch before landing"
    )]
    LandTrunkUnavailable { remote: String, trunk_branch: String },
    #[error("stack branches outside remote-tracking trunk '{remote}/{trunk_branch}': {branches:?}")]
    LandHeadsOutsideTrunk { remote: String, trunk_branch: String, branches: Vec<String> },
    #[error("stack branch '{branch_name}' has no provider pull request to land")]
    LandBindingMissing { branch_name: String },
    #[error("stack branch '{branch_name}' matches more than one provider pull request")]
    ProviderBindingAmbiguous { branch_name: String },
    #[error(
        "provider pull request for '{branch_name}' targets '{observed_base}', expected primary parent '{expected_base}'"
    )]
    ProviderBindingBaseMismatch {
        branch_name: String,
        expected_base: String,
        observed_base: String,
    },
    #[error(
        "stacks are linked and landed through GitHub only, not through {provider}; \
         merge the requests one at a time, bottom first"
    )]
    LandProviderUnsupported { provider: String },
    #[error("stack land preview for '{stack_id}' no longer matches the repository or provider")]
    LandPreviewStale { stack_id: String },
    #[error("pull request {number} for '{branch_name}' has a different source repository")]
    LandSourceRepositoryMismatch { branch_name: String, number: u64 },
    #[error(
        "checks of pull request {number} for '{branch_name}' are still running; continue the land when they are done"
    )]
    LandChecksPending { branch_name: String, number: u64 },
    #[error(
        "pull request {number} for '{branch_name}' conflicts with '{trunk_branch}'; restack the stack, submit it and preview the land again"
    )]
    LandLayerConflicts { branch_name: String, number: u64, trunk_branch: String },
    #[error(
        "pull request {number} for '{branch_name}' is merged, but neither its head nor its merge commit is on '{trunk_branch}'; fetch and preview the land again, or bring the change to the trunk if it was merged into another branch"
    )]
    LandLayerNotOnTrunk { branch_name: String, number: u64, trunk_branch: String },
    #[error(
        "'{branch_name}' still carries commits of '{lower_branch}' that are not on the trunk; update the local trunk, restack the stack, submit it and preview the land again"
    )]
    LandLayerCarriesLower { stack_id: String, branch_name: String, lower_branch: String },
    #[error("stack holds {count} nodes, more than the {max} an operation may scan")]
    TooManyNodes { count: usize, max: usize },
    #[error("stack holds {count} edges, more than the {max} an operation may scan")]
    TooManyEdges { count: usize, max: usize },
    #[error("branch name '{branch_name}' appears more than once in the stack")]
    DuplicateBranchName { branch_name: String },
    #[error("branch '{branch_name}' is the stack trunk and cannot also be a node")]
    TrunkListedAsNode { branch_name: String },
    #[error("edge child '{branch_name}' is not a node of the stack")]
    EdgeChildUnknown { branch_name: String },
    #[error("branch '{branch_name}' declares parent '{parent_branch}', which is not in the stack")]
    DanglingParent { branch_name: String, parent_branch: String },
    #[error("branch '{branch_name}' declares parent '{parent_branch}' more than once")]
    DuplicateEdge { branch_name: String, parent_branch: String },
    #[error("branch '{branch_name}' has no parent edge")]
    ParentlessNode { branch_name: String },
    #[error("branch '{branch_name}' has {parent_count} parents but none is marked primary")]
    PrimaryParentMissing { branch_name: String, parent_count: usize },
    #[error("branch '{branch_name}' marks more than one primary parent: {primary_parents:?}")]
    MultiplePrimaryParents { branch_name: String, primary_parents: Vec<String> },
    #[error("native chain override names fork '{fork_branch}', which is not in the stack")]
    OverrideForkUnknown { fork_branch: String },
    #[error(
        "native chain override child '{native_child_branch}' has no primary edge to '{fork_branch}'"
    )]
    OverrideChildNotForked { fork_branch: String, native_child_branch: String },
    #[error("fork '{fork_branch}' has more than one native chain override")]
    DuplicateOverride { fork_branch: String },
    #[error("provider binding of branch '{branch_name}' lacks an account, repository or number")]
    ProviderBindingIncomplete { branch_name: String },
    #[error(
        "change request {change_request_number} is bound to both '{branch_name}' and \
         '{other_branch_name}'"
    )]
    DuplicateChangeRequest {
        change_request_number: u64,
        branch_name: String,
        other_branch_name: String,
    },
    #[error("stack parent relationships form a cycle: {cycle:?}")]
    CycleDetected { cycle: Vec<String> },
    #[error(
        "edge '{branch_name}' -> '{parent_branch}' fork commit '{fork_oid}' is not an ancestor \
         of the branch tip"
    )]
    EdgeForkNotAncestor { branch_name: String, parent_branch: String, fork_oid: String },
    #[error("branch '{branch_name}' belongs to both stack '{stack_id}' and '{other_stack_id}'")]
    BranchInTwoStacks { branch_name: String, stack_id: String, other_stack_id: String },
    #[error(
        "branch '{branch_name}' of stack plan '{plan_name}' already belongs to stack '{stack_id}'"
    )]
    PlanBranchInStack { branch_name: String, stack_id: String, plan_name: String },
    #[error("no observed tip was supplied for branch '{branch_name}'")]
    ObservedTipMissing { branch_name: String },
    #[error("stack branch '{branch_name}' is missing")]
    BranchTipMissing { branch_name: String },
    #[error("branch '{branch_name}' is at '{observed_oid}', expected '{expected_oid}'")]
    ExpectedTipMismatch { branch_name: String, expected_oid: String, observed_oid: String },
    #[error("{tool} stack metadata version '{found}' is not importable by this version")]
    ForeignSchemaUnsupported { tool: String, found: String },
    #[error("{tool} is busy with its own metadata; import was not attempted")]
    ForeignToolBusy { tool: String },
    #[error("{tool} stack metadata changed since the import preview was built")]
    ForeignStateChanged { tool: String },
    #[error("{tool} import preview offers no membership choice for branch '{branch_name}'")]
    ForeignMembershipChoiceUnoffered { tool: String, branch_name: String },
    #[error("{tool} import was given more than one membership choice for branch '{branch_name}'")]
    ForeignMembershipChoiceDuplicated { tool: String, branch_name: String },
    #[error("{tool} import needs a membership choice for branch '{branch_name}'")]
    ForeignMembershipChoiceUnanswered { tool: String, branch_name: String },
    #[error("ancestry walk from '{descendant_oid}' exceeded {max_commits} commits")]
    AncestryWalkBoundExceeded { descendant_oid: String, max_commits: usize },
    #[error("repository holds more than {max} local branches to scan for stacks")]
    TooManyLocalBranches { max: usize },
    #[error("branch '{branch_name}' has more than one secondary parent, which cannot be restacked")]
    JoinRestackUnsupported { branch_name: String },
    #[error(
        "branch '{branch_name}' replays merge commit '{commit_oid}', which merged \
         '{merged_branch}'; this restack does not support it"
    )]
    RestackMergeCommitUnsupported { branch_name: String, commit_oid: String, merged_branch: String },
    #[error(
        "branch '{branch_name}' replays merge commit '{commit_oid}' whose secondary parent \
         '{secondary_oid}' no longer matches any local branch"
    )]
    RestackExternalSecondaryUnresolved {
        branch_name: String,
        commit_oid: String,
        secondary_oid: String,
    },
    #[error(
        "'{branch_name}' is merged, but local '{trunk_branch}' does not hold its change. Update {trunk_branch}; if it is already up to date, the change was reverted, edited again or squashed so that it cannot be compared: if {trunk_branch} already has it, mark '{branch_name}' as merged and restack"
    )]
    RestackTrunkBehind { branch_name: String, trunk_branch: String },
    #[error(
        "'{branch_name}' was merged, but its branch differs from the merged head by {count} later commits; move them to another branch or reset it to the merged head first"
    )]
    RestackMergedLayerChanged { branch_name: String, count: usize },
    #[error(
        "stopped before a write that was not on the confirmed list ({write} of pull request {number}); preview the land again"
    )]
    LandWriteNotListed { number: u64, write: String },
    #[error("the landing was stopped before the {write} of pull request {number}")]
    LandStopped { number: u64, write: String },
    #[error(
        "pull request {number} is merged, but the provider does not show that the merge queue merged it (last queue event: {event}); the landing ends here, preview the land again"
    )]
    LandMergedPastQueue { number: u64, event: String },
    #[error(
        "{detail}; push a fix and preview the land again, or add pull request {number} back to the merge queue"
    )]
    LandQueueRemoved { detail: String, number: u64 },
    #[error("'{branch_name}' is not a merged layer at the bottom of its stack")]
    LayerNotMergedAtBottom { branch_name: String },
    #[error("restack preview of stack '{stack_id}' no longer matches the repository")]
    RestackPreviewStale { stack_id: String },
    #[error("branch '{branch_name}' is checked out with uncommitted changes in '{worktree_path}'")]
    CheckedOutBranchDirty { branch_name: String, worktree_path: String },
    #[error(
        "branch '{branch_name}' is checked out in '{worktree_path}' with changes to {}, marked \
         assume-unchanged or skip-worktree",
        render_conflict_paths(paths)
    )]
    CheckedOutBranchMarkedChanges { branch_name: String, worktree_path: String, paths: Vec<String> },
    #[error(
        "branch '{branch_name}' is checked out in a locked worktree whose \
             directory '{worktree_path}' is missing"
    )]
    CheckedOutBranchMissing { branch_name: String, worktree_path: String },
    #[error("branch '{branch_name}' is not paused in this restack operation")]
    RestackNodeNotPaused { branch_name: String },
    #[error("branch '{branch_name}' still has unresolved conflicts: {conflicted_paths:?}")]
    RestackResolutionUnfinished { branch_name: String, conflicted_paths: Vec<String> },
    #[error("stack operation '{operation_id}' has already finished")]
    RestackOperationFinished { operation_id: String },
    #[error("pause worktree of '{branch_name}' moved from '{expected_oid}' to '{observed_oid}'")]
    RestackPauseHeadMoved { branch_name: String, expected_oid: String, observed_oid: String },
    #[error("branch '{branch_name}' was moved by the restack but backup '{backup_ref}' is gone")]
    RestackBackupMissing { branch_name: String, backup_ref: String },
    #[error("backup '{backup_ref}' holds '{observed_oid}', the journal recorded '{expected_oid}'")]
    RestackBackupDiverged { backup_ref: String, expected_oid: String, observed_oid: String },
    #[error(
        "branch '{branch_name}' holds commits {new_commits:?} beyond '{expected_oid}', which \
         abort and skip refuse to discard"
    )]
    RestackCarriedBranchAdvanced {
        branch_name: String,
        expected_oid: String,
        new_commits: Vec<String>,
    },
    #[error("fork commit '{fork_oid}' is not an ancestor of parent tip '{parent_tip_oid}'")]
    ForkNotAncestorOfParentTip { fork_oid: String, parent_tip_oid: String },
    #[error("reparenting '{child_branch}' onto itself as the new parent is not allowed")]
    ReparentSelfLoop { child_branch: String },
    #[error("reparenting '{child_branch}' requires a non-empty upstream branch name")]
    ReparentTargetBranchEmpty { child_branch: String },
    #[error("reparenting '{child_branch}' requires a Merged detection, not the supplied outcome")]
    ReparentRequiresMergedDetection { child_branch: String },
    #[error("observed provider state holds {count} items, more than the {max} a diff may scan")]
    ObservedProviderItemsExceeded { count: usize, max: usize },
    #[error("no provider observation of change request {change_request_number} ('{branch_name}')")]
    ObservedChangeRequestMissing { branch_name: String, change_request_number: u64 },
    #[error("provider observation of '{remote_repository_id}' lists {number} more than once")]
    ObservedProviderDuplicate { remote_repository_id: String, number: u64 },
    #[error("native stack support of '{remote_repository_id}' is observed more than once")]
    ObservedNativeStackRepositoryDuplicate { remote_repository_id: String },
    #[error("native stack support of '{remote_repository_id}' was not observed")]
    NativeStackCapabilityUnobserved { remote_repository_id: String },
    #[error("native chain at '{branch_name}' spans more than one provider repository")]
    NativeChainCrossesRepositories { branch_name: String },
    #[error("native chain override '{fork_branch}' -> '{native_child_branch}' is not eligible")]
    NativeChainOverrideIneligible { fork_branch: String, native_child_branch: String },
    #[error("stack navigation markers in '{branch_name}' description are duplicated or malformed")]
    StackNavigationMarkersCorrupted { branch_name: String },
    #[error("{command}: stack repository_identity '{actual}' does not match target '{expected}'")]
    RepositoryIdentityMismatch { command: String, expected: String, actual: String },
    #[error("{command}: stack '{stack_id}' already exists in the local store")]
    StackAlreadyExists { command: String, stack_id: String },
    #[error("stack '{stack_id}' has incomplete operations and cannot be changed")]
    IncompleteOperationsBlockWrite { stack_id: String },
    #[error("stack '{stack_id}' has incomplete operations and cannot be deleted")]
    IncompleteOperationsBlockDelete { stack_id: String },
    #[error(
        "stack '{stack_id}' no longer contains exactly one requested edge for '{child_branch}'"
    )]
    ReparentEdgeMismatch { stack_id: String, child_branch: String },
    #[error("reparenting '{child_branch}' onto '{upstream_branch}' requires a valid branch name")]
    ReparentTargetBranchInvalid { child_branch: String, upstream_branch: String },
    #[error("reparenting '{child_branch}' onto '{upstream_branch}' requires an existing branch")]
    ReparentTargetBranchNotFound { child_branch: String, upstream_branch: String },
    #[error("stack operation '{operation_id}' stopped at a node boundary and can be resumed")]
    RestackCancelled { operation_id: String },
    #[error("branch '{branch_name}' is not a node of this stack, so its join gate is undecidable")]
    JoinGateBranchUnknown { branch_name: String },
    #[error("stack operation '{operation_id}' never completed, so it holds no restore point")]
    RestackRestoreOperationUnfinished { operation_id: String },
    #[error("branch '{branch_name}' has no restack restore point at '{restore_ref}'")]
    RestackRestorePointMissing { branch_name: String, restore_ref: String },
    #[error(
        "branch '{branch_name}' is at '{observed_oid}' but the restack left it at '{restacked_oid}'"
    )]
    RestackRestoreTipDiverged { branch_name: String, restacked_oid: String, observed_oid: String },
    #[error("stack '{stack_id}' no longer holds the restored branches {changed_branches:?}")]
    RestackRestoreStackChanged { stack_id: String, changed_branches: Vec<String> },
    #[error("stack '{stack_id}' still runs operation '{operation_id}', so it cannot be restored")]
    RestackRestoreOperationInFlight { stack_id: String, operation_id: String },
    #[error("operation '{operation_id}' is not a restack of this stack, so it holds no backup")]
    RestackRestoreOperationMismatch { operation_id: String },
    #[error("restored branch '{branch_name}' no longer exists at '{ref_name}'")]
    RestackRestoreBranchMissing { branch_name: String, ref_name: String },
    // A declined synthetic anchor must name the bound it stopped at.
    #[error(
        "branch '{branch_name}' needs a synthetic anchor, but the ancestry walk from \
         '{descendant_oid}' stopped after {max_commits} commits"
    )]
    RestackSyntheticAnchorBoundExceeded {
        branch_name: String,
        descendant_oid: String,
        max_commits: usize,
    },
    // The caller's merge outcome is never the gate; the engine
    // reads the repository and refuses when the two disagree.
    #[error(
        "the supplied merge outcome for '{child_branch}' does not match the observed state of \
         '{parent_branch}'"
    )]
    ReparentDetectionMismatch { child_branch: String, parent_branch: String },
    // A parent deleted after its merge landed is the default on
    // GitHub and GitLab, so its recorded tip stands in for the gone ref only
    // once this repository can read that commit.
    #[error(
        "the recorded tip '{recorded_tip_oid}' of the missing parent '{parent_branch}' of \
         '{child_branch}' is not a commit this repository holds"
    )]
    ReparentRecordedParentTipUnverifiable {
        child_branch: String,
        parent_branch: String,
        recorded_tip_oid: String,
    },
    #[error(
        "parent branch '{parent_branch}' of '{child_branch}' is gone and its recorded tip \
         '{recorded_tip_oid}' is not merged into '{upstream_branch}'"
    )]
    ReparentParentBranchGoneUnmerged {
        child_branch: String,
        parent_branch: String,
        recorded_tip_oid: String,
        upstream_branch: String,
    },
    // A partly applied restore leaves a checked-out worktree at
    // the pre-restore tree, which is a refresh, not uncommitted work.
    #[error(
        "branch '{branch_name}' is checked out in '{worktree_path}' at '{head_oid}' while its \
         working tree still holds '{stale_oid}' from a partly applied restore"
    )]
    CheckedOutBranchStale {
        branch_name: String,
        worktree_path: String,
        head_oid: String,
        stale_oid: String,
    },
    // Refreshing never discards the caller's checkout.
    #[error(
        "'{worktree_path}' is the main or current checkout, so branch '{branch_name}' is not \
         refreshable from the stack panel"
    )]
    StackCheckoutRefreshMainWorktree { branch_name: String, worktree_path: String },
    #[error(
        "refreshing '{branch_name}' at '{worktree_path}' would overwrite untracked '{untracked_path}'"
    )]
    StackCheckoutRefreshUntrackedCollision {
        branch_name: String,
        worktree_path: String,
        untracked_path: String,
    },
    #[error("restack operation '{operation_id}' has no stale checkout to refresh")]
    StackCheckoutRefreshNothingStale { operation_id: String },
    #[error("stack '{stack_id}' has no submission actions to perform")]
    StackSubmissionNothingToSubmit { stack_id: String },
    #[error("stack '{stack_id}' changed since the submission preview was built")]
    StackSubmissionPreviewStale { stack_id: String },
    #[error("stack '{stack_id}' changed since the recovery preview was built")]
    StackRecoveryPreviewStale { stack_id: String },
    #[error("stack '{stack_id}' changed since the provider binding preview was built")]
    StackProviderBindingPreviewStale { stack_id: String },
    #[error("stack '{stack_id}' changed since sync loaded it")]
    StackSyncStale { stack_id: String },
    #[error(
        "submission operation '{operation_id}' was interrupted; review its journal before retrying"
    )]
    StackSubmissionInterrupted { operation_id: String },
    #[error("provider account '{account_id}' is unavailable for stack submission")]
    StackSubmissionProviderAccountUnavailable { account_id: String },
    #[error("change request {change_request_number} has no stack provider binding")]
    StackSubmissionUnboundChangeRequest { change_request_number: u64 },
    #[error(
        "outside ancestor '{branch_name}' has no current published branch or open change request to use as a base"
    )]
    StackSubmissionBaseUnavailable { branch_name: String },
    #[error(
        "remote branch '{branch_name}' is at {remote_oid} and has commits that are not in the history or reflog of your local branch; fetch and add them to the branch before submitting"
    )]
    StackSubmissionRemoteAhead { branch_name: String, remote_oid: String },
    #[error(
        "branch '{branch_name}' has more than one open change request; close the extra one before submitting"
    )]
    StackSubmissionAmbiguousChangeRequest { branch_name: String },
}
