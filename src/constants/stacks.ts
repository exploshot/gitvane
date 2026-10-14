import type { StatusTone } from '@/constants/shell'
import type {
  ForeignStackTool,
  IpcStackRefusal,
  StackMembershipKeep,
  StackMergeBaseCollapse,
  StackNodePreviewVerdict,
  StackOperationState,
  StackResolutionProvenance,
  StackResolutionTier,
  StackSyntheticAnchorVerdict,
  StackUnimportableReason,
  StackImportVerificationReason,
} from '@/types/generated/bindings'
import { pluralize, pluralNoun } from '@/utils/pluralize'

export type StackTone = StatusTone

export const STACK_LIST_LABEL = 'Stacks'
export const STACK_INITIAL_NODE_COUNT = 1
export const STACK_CANDIDATE_MAX_ADOPT_OVERLAPS = 1
export const STACK_NODE_INDENT_PX = 16
export const STACK_OID_PATTERN = /^[0-9a-f]{40}$/
export const STACK_SUBMISSION_RECOVERY_TOAST_PREFIX = 'stack-submission-recovery:'

export const STACK_IMPORT_VERIFICATION_REASON_LABELS = {
  noRemote: 'No usable Git remote was found.',
  noMatchingAccount: 'No connected provider account matches the Git remote.',
  unsupportedRemote: 'The Git remote cannot be used to verify provider pull requests.',
  noMatchingRepository: 'The provider repository does not match the Git remote.',
  noMatchingRequest: 'No pull request matched the imported branch and commit.',
  baseMismatch: 'The pull request base differs from this branch’s primary parent. Re-parent the branch or change the pull request base, then retry.',
  ambiguous: 'Several pull requests matched this branch.',
  providerUnavailable: 'The provider could not be reached or verified.',
  rateLimited: 'The provider rate limit was reached.',
  unauthorized: 'The provider account needs to be signed in again.',
  forbidden: 'The provider account cannot access this repository.',
  serverError: 'The provider returned a server error.',
  notFound: 'The pull request or repository was not found.',
} as const satisfies Record<StackImportVerificationReason, string>

export const STACK_NODE_VERDICT_LABELS = {
  unchanged: 'Unchanged',
  clean: 'Clean',
  autoResolved: 'Auto-resolved',
  needsResolution: 'Needs you',
  joinTreeDiverged: 'Join content changed',
  blockedByUpstreamConflict: 'Blocked upstream',
} as const satisfies Record<StackNodePreviewVerdict, string>

export const STACK_PROVISIONAL_VERDICTS: ReadonlySet<StackNodePreviewVerdict> = new Set<StackNodePreviewVerdict>([
  'blockedByUpstreamConflict',
])

export const STACK_NODE_VERDICT_TONES = {
  unchanged: 'neutral',
  clean: 'success',
  autoResolved: 'success',
  needsResolution: 'warning',
  joinTreeDiverged: 'warning',
  blockedByUpstreamConflict: 'danger',
} as const satisfies Record<StackNodePreviewVerdict, StackTone>

export const STACK_RESOLUTION_TIER_LABELS = {
  cherryPick: 'Replayed',
  syntheticAnchor: 'Auto-resolved',
  structural: 'Structurally merged',
} as const satisfies Record<StackResolutionTier, string>

export const STACK_RESOLUTION_TIER_TONES = {
  cherryPick: 'neutral',
  syntheticAnchor: 'success',
  structural: 'success',
} as const satisfies Record<StackResolutionTier, StackTone>

export const STACK_RESOLUTION_TIER_EXPLAINERS = {
  cherryPick: 'GitVane replayed this branch commit by commit onto its new base.',
  syntheticAnchor: 'The parent was rewritten, so GitVane replayed this branch against the recovered content-equivalent commit instead of the graph merge base.',
  structural: 'GitVane compared the parsed syntax tree on each side and merged this branch structurally instead of replaying a line-based diff.',
} as const satisfies Record<StackResolutionTier, string>

export const STACK_RESOLUTION_PROVENANCE_LABELS = {
  automatic: 'Computed automatically',
  humanApproved: 'Matches an approved resolution',
} as const satisfies Record<StackResolutionProvenance, string>

export const STACK_RESOLUTION_PROVENANCE_TONES = {
  automatic: 'neutral',
  humanApproved: 'success',
} as const satisfies Record<StackResolutionProvenance, StackTone>

export const STACK_RESOLUTION_PROVENANCE_EXPLAINERS = {
  automatic: 'GitVane computed this resolution itself, without reusing an earlier human decision.',
  humanApproved: 'GitVane reused byte-identical content a human already approved for this exact conflict.',
} as const satisfies Record<StackResolutionProvenance, string>

export type StackJoinGate = 'open' | 'blocked'

export const STACK_JOIN_GATE_LABELS = {
  open: 'Join ready',
  blocked: 'Join blocked',
} as const satisfies Record<StackJoinGate, string>

export const STACK_JOIN_GATE_TONES = {
  open: 'success',
  blocked: 'danger',
} as const satisfies Record<StackJoinGate, StackTone>

export const STACK_GRAPH_TONE_MARK_CLASSES = {
  neutral: 'text-tx2',
  success: 'text-green',
  danger: 'text-red',
  warning: 'text-amber',
} as const satisfies Record<(typeof STACK_NODE_VERDICT_TONES)[StackNodePreviewVerdict], string>

export const STACK_OPERATION_STATE_LABELS = {
  planned: 'Restack planned',
  running: 'Restacking',
  paused: 'Restack paused',
  completed: 'Restack completed',
  aborted: 'Restack aborted',
  failed: 'Restack failed',
} as const satisfies Record<StackOperationState['kind'], string>

export const STACK_OPERATION_STATE_TONES = {
  planned: 'neutral',
  running: 'warning',
  paused: 'warning',
  completed: 'success',
  aborted: 'neutral',
  failed: 'danger',
} as const satisfies Record<StackOperationState['kind'], StackTone>

export const STACK_ABORTABLE_OPERATION_STATES: readonly StackOperationState['kind'][] = [
  'planned', 'running', 'paused', 'failed',
]

export const STACK_UNDOABLE_OPERATION_STATES: readonly StackOperationState['kind'][] = ['completed']

export const FOREIGN_STACK_TOOL_LABELS = {
  ghStack: 'gh-stack',
  graphite: 'Graphite',
  gitButler: 'GitButler',
} as const satisfies Record<ForeignStackTool, string>

export const STACK_UNIMPORTABLE_REASON_LABELS = {
  branchMissing: 'The branch no longer exists locally.',
  branchNameInvalid: 'The branch name is not valid.',
  parentMissing: 'Its parent branch could not be found.',
  forkNotAncestor: 'The recorded fork point is not an ancestor of this branch.',
  forkMissing: 'The recorded fork point commit could not be found.',
  shapeUnsupported: 'This branch shape is not supported yet.',
  branchInSeveralStacks: 'This branch appears in more than one stack.',
  branchArchived: 'This branch is archived.',
} as const satisfies Record<StackUnimportableReason, string>

export const STACK_MEMBERSHIP_KEEP_LABELS = {
  existing: 'Keep the existing GitVane stack membership',
  imported: 'Use the imported stack membership',
} as const satisfies Record<StackMembershipKeep, string>

export const STACK_MEMBERSHIP_KEEP_OPTIONS = ['existing', 'imported'] as const satisfies readonly StackMembershipKeep[]

export type StackRestoreRefusal = Extract<IpcStackRefusal, `restackRestore${string}`>

export type StackReparentRefusal = Extract<IpcStackRefusal, `reparent${string}`>

export const STACK_RESTORE_REFUSAL_COPY = {
  restackRestoreOperationUnfinished: 'This restack never completed, so it kept no restore point to undo from.',
  restackRestorePointMissing: 'A branch in this restack has no restore point, so the undo was refused.',
  restackRestoreTipDiverged: 'A branch moved since this restack finished. Undoing it now would discard that work.',
  restackRestoreStackChanged: 'The stack no longer holds every branch this restack touched, so the undo was refused.',
  restackRestoreOperationInFlight: 'Another stack operation is still open. Finish or abort it before undoing this restack.',
  restackRestoreOperationMismatch: 'That operation is not a restack of this stack, so it holds no restore point.',
  restackRestoreBranchMissing: 'A branch this restack touched no longer exists, so the undo was refused.',
} as const satisfies Record<StackRestoreRefusal, string>

export const STACK_RESTORE_POINT_REFUSAL_COPY = {
  invalidRef: 'A saved restore ref has an invalid name and cannot be used.',
  operationUnavailable: 'The operation journal is gone, so this restore point cannot be safely replayed.',
  stackUnavailable: 'The stack was deleted, so this restore point cannot be replayed.',
  operationMismatch: 'The operation no longer matches this stack restore point.',
  operationUnfinished: 'This restack did not finish, so its restore point cannot be replayed.',
  operationInFlight: 'Another stack operation is running; finish it before restoring.',
  stackChanged: 'The stack no longer contains every branch in this restore point.',
  pointMissing: 'A branch in this stack has no restore ref.',
  branchMissing: 'A branch in this stack no longer exists.',
  tipDiverged: 'A branch moved after this restack; restoring it would discard work.',
  checkoutStale: 'A worktree still holds the restacked files of a branch this restore already moved back.',
  checkoutStaleUnrefreshable: 'The main or current worktree still holds the restacked files of a branch this restore moved back. Check that branch out again there to refresh it.',
  checkoutMissing: 'A branch in this restore point is checked out in a locked worktree whose directory is missing. Restore or unlock that worktree first.',
  alreadyApplied: 'This restore point has already been applied.',
} as const satisfies Record<import('@/types/generated/bindings').StackRestorePointRefusal, string>

// see NGG-409: mirrored from crates/git-engine/src/stack_restack/replay.rs
// because specta emits field types, not const values. Drift-guarded by
// src/constants/__tests__/stackRefusalCopy.spec.ts.
export const STACK_RESTACK_MAX_REPLAY_COMMITS = 10_000

export const STACK_REFUSAL_COPY: Record<IpcStackRefusal, string> = {
  ...STACK_RESTORE_REFUSAL_COPY,
  stackIdEmpty: 'This stack has no identity. Reload the repository before trying again.',
  landEmpty: 'This stack has no branches to land. Refresh the stack before trying again.',
  landTrunkUnavailable: 'The remote trunk is unavailable. Fetch the remote and try again.',
  landHeadsOutsideTrunk: 'Some stack branches are outside the remote trunk. Update the stack before landing.',
  landBindingMissing: 'A stack branch has no linked pull request. Link or submit it before landing.',
  providerBindingAmbiguous: 'Several pull requests match this branch. Resolve the duplicate requests before binding.',
  providerBindingBaseMismatch: 'The pull request base differs from the branch’s primary parent. Re-parent the branch or change the pull request base, then retry.',
  stackProviderBindingPreviewStale: 'The stack or provider binding changed since the preview. Preview the binding again.',
  landProviderUnsupported: 'This provider cannot remove pull requests from a native stack.',
  landPreviewStale: 'The stack or provider changed since the land preview. Preview it again.',
  landSourceRepositoryMismatch: 'A pull request comes from a different source repository. Review its binding before landing.',
  tooManyNodes: 'This stack has more branches than GitVane can process in one operation. Split it into smaller stacks.',
  tooManyEdges: 'This stack has more parent relationships than GitVane can process. Simplify its branch relationships.',
  duplicateBranchName: 'A branch appears more than once in this stack. Remove the duplicate membership before trying again.',
  trunkListedAsNode: 'The stack trunk is also listed as a stack branch. Remove it from the stack branches.',
  edgeChildUnknown: 'A parent relationship refers to a branch missing from this stack. Reload and review the stack membership.',
  danglingParent: 'A branch names a parent missing from this stack. Restore the parent membership or choose a valid parent.',
  duplicateEdge: 'A branch lists the same parent more than once. Remove the duplicate parent relationship.',
  parentlessNode: 'A stack branch has no parent. Choose its parent before trying again.',
  primaryParentMissing: 'A branch has no primary parent. Choose which parent it should follow.',
  multiplePrimaryParents: 'A branch has more than one primary parent. Keep exactly one primary parent.',
  overrideForkUnknown: 'A native chain choice refers to a fork missing from this stack. Reload and review the chain choice.',
  overrideChildNotForked: 'The chosen native chain child does not follow the selected fork. Review its primary parent.',
  duplicateOverride: 'A fork has more than one native chain choice. Keep one choice for that fork.',
  providerBindingIncomplete: 'A branch is missing its provider account, repository or change request number. Complete its provider binding.',
  duplicateChangeRequest: 'The same change request is linked to two stack branches. Correct the duplicate binding.',
  cycleDetected: 'The stack parent relationships form a loop. Choose parents that lead back to the trunk.',
  edgeForkNotAncestor: 'A recorded fork commit is no longer in the child branch history. Refresh the stack and review its parent relationship.',
  observedTipMissing: 'GitVane has no current commit for a stack branch. Refresh the repository before trying again.',
  branchTipMissing: 'A stack branch no longer exists. Restore the branch or remove it from the stack before trying again.',
  expectedTipMismatch: 'A branch moved since GitVane read it. Refresh the repository and review the updated stack.',
  forkNotAncestorOfParentTip: 'The recorded fork commit is no longer in the parent branch history. Refresh the stack and review its base.',
  observedProviderItemsExceeded: 'The provider snapshot is larger than GitVane can process in one operation. Reduce the requested set of change requests.',
  observedChangeRequestMissing: 'A linked change request is missing from the provider snapshot. Refresh the provider data and check the binding.',
  observedProviderDuplicate: 'The provider snapshot lists a change request more than once. Refresh the provider data before trying again.',
  observedNativeStackRepositoryDuplicate: 'The provider snapshot repeats a repository’s native stack support. Refresh the provider data before trying again.',
  nativeStackCapabilityUnobserved: 'GitVane has not read whether this repository supports native stacks. Refresh the provider data before trying again.',
  nativeChainCrossesRepositories: 'A native chain spans different provider repositories. Keep each native chain within one repository.',
  nativeChainOverrideIneligible: 'The selected native chain relationship is not eligible. Review the chain choice and its branch relationships.',
  stackNavigationMarkersCorrupted: 'A change request description has malformed or duplicate stack navigation markers. Repair those markers before updating it.',
  stackNavigationBodyTooLarge: 'Adding stack navigation would make a change request description too long. Shorten the description before trying again.',
  stackNavigationBranchNameUnrenderable: 'A branch name cannot be rendered safely in stack navigation. Rename that branch before updating navigation.',
  stackNavigationPositionOutOfRange: 'A branch has an invalid position in stack navigation. Refresh the stack before updating navigation.',
  stackNavigationJoinWithoutSecondaryParents: 'Stack navigation describes a join with no secondary parents. Refresh the stack and review the join relationships.',
  repositoryIdentityMismatch: 'This stack belongs to a different repository. Open its repository before trying again.',
  restackCancelled: 'The restack stopped at a branch boundary. Review the operation state before taking further action.',
  joinGateBranchUnknown: 'The branch whose join is being checked is missing from this stack. Refresh the stack membership before trying again.',
  schemaVersionUnsupported: 'This stack was written by a newer version of GitVane. Update GitVane to continue.',
  foreignSchemaUnsupported: 'This foreign stack format is not supported by this version of GitVane.',
  foreignToolBusy: 'The foreign stack tool is mid-operation. Try the import again once it finishes.',
  foreignStateChanged: 'The foreign stack changed since this preview was built. Re-import to see the current state.',
  foreignMembershipChoiceUnoffered: 'A membership choice in this import names a branch the preview never offered. Review the import again.',
  foreignMembershipChoiceDuplicated: 'A branch in this import was given more than one membership choice. Review the import again.',
  foreignMembershipChoiceUnanswered: 'A branch in this import still needs a membership choice before it can be imported.',
  joinMergeGateClosed: 'A join in this stack has unmerged secondary parents. Resolve them before restacking through the join.',
  restackPreviewStale: 'The stack changed since this preview was built. Preview again before applying.',
  checkedOutBranchDirty: 'A branch in this stack is checked out with uncommitted changes. Commit or stash first.',
  checkedOutBranchMissing: 'A branch in this stack is checked out in a locked worktree whose directory is missing. Restore or unlock that worktree first.',
  checkedOutBranchStale: 'A branch in this stack is checked out in a worktree that still holds the pre-undo files, so the undo stopped. Refresh that worktree below, then undo again.',
  stackCheckoutRefreshMainWorktree: 'That branch is checked out in the main worktree or the checkout you are using. Open another checkout before refreshing it.',
  stackCheckoutRefreshUntrackedCollision: 'Refreshing this worktree would overwrite an untracked file. Move that file before refreshing.',
  stackCheckoutRefreshNothingStale: 'No worktree in this stack is holding stale files, so there was nothing to refresh.',
  stackSubmissionBaseUnavailable: 'An ancestor outside this subtree has no current published branch or open pull request to use as its base. Publish the ancestor before submitting this subtree.',
  stackSubmissionNothingToSubmit: 'This stack has no changes to submit.',
  stackSubmissionPreviewStale: 'This stack changed since the submission preview. Preview it again before submitting.',
  stackRecoveryPreviewStale: 'This stack changed since the recovery preview. Preview it again before continuing.',
  stackSyncStale: 'This stack changed while it was being synced. Sync it again.',
  stackSubmissionInterrupted: 'A previous submission stopped while sending a change. Review its operation before retrying.',
  stackSubmissionProviderAccountUnavailable: 'The provider account for this stack is unavailable. Reconnect it before submitting.',
  stackSubmissionUnboundChangeRequest: 'A change request in this stack has no provider binding. Refresh the stack before submitting.',
  restackNodeNotPaused: 'This node is not paused, so it cannot be continued, skipped or resumed.',
  restackResolutionUnfinished: 'Conflicts on this node are not fully resolved yet.',
  restackOperationFinished: 'This action is unavailable for this restack state.',
  restackPauseHeadMoved: 'The paused worktree HEAD moved since the pause. Restore it before continuing.',
  restackBackupMissing: 'No backup ref was found for this operation, so it cannot be restored.',
  restackBackupDiverged: 'A ref moved since the backup was taken. The restore was refused to avoid discarding work.',
  restackCarriedBranchAdvanced: 'A branch carried through this restack has new commits. Aborting or skipping would discard them, so nothing was reset. Continue the restack, or move those commits to another branch first.',
  ancestryWalkBoundExceeded: 'This restack needs to walk further than GitVane allows in one pass.',
  tooManyLocalBranches: 'This repository has more local branches than a single stack scan supports.',
  joinRestackUnsupported: 'Restacking through this join shape is not supported yet.',
  restackMergeCommitUnsupported: 'A merge commit in this range is not supported by restack yet.',
  restackExternalSecondaryUnresolved: 'A merge in this branch brought in another branch that no longer exists locally. Restore it to continue.',
  branchInTwoStacks: 'A branch in this import already belongs to another GitVane stack.',
  stackAlreadyExists: 'A stack with this identity already exists in this repository.',
  incompleteOperationsBlockWrite: 'An unfinished stack operation is still open. Finish or abort it first.',
  incompleteOperationsBlockDelete: 'An unfinished stack operation is still open. Finish or abort it first.',
  reparentEdgeMismatch: 'This stack’s parent edge changed. Refresh the stack and try again.',
  reparentDetectionMismatch: 'The repository no longer matches the merge this panel shows. GitVane re-read it and refused the reparent. Refresh the stack and check again.',
  reparentRecordedParentTipUnverifiable: 'The parent branch is gone and GitVane cannot find the commit it last recorded for it, so it cannot confirm the merge. Fetch the repository and try again.',
  reparentParentBranchGoneUnmerged: 'The parent branch is gone, but its work is not on the branch you are reparenting onto. GitVane refused rather than move the child onto a base that never took the parent.',
  reparentRequiresMergedDetection: 'GitVane re-read the repository and the parent branch is not fully merged into the new base after all, so nothing moved.',
  reparentSelfLoop: 'That reparent would put this branch on itself, so GitVane refused it.',
  reparentTargetBranchEmpty: 'This reparent named no branch to move onto, so GitVane refused it.',
  reparentTargetBranchInvalid: 'The branch this reparent would move onto is not a valid branch name, so GitVane refused it.',
  reparentTargetBranchNotFound: 'The branch this reparent would move onto no longer exists in this repository. Fetch it and try again.',
  restackSyntheticAnchorBoundExceeded: `A branch in this stack needs a rebuilt anchor, but the history search passed ${STACK_RESTACK_MAX_REPLAY_COMMITS} commits without finding one. GitVane stopped rather than restack against the wrong base.`,
} as const

export const STACK_STALE_CHECKOUT_REFUSAL = 'checkedOutBranchStale' as const satisfies IpcStackRefusal
export const STACK_RESTORE_POINT_CHECKOUT_STALE = 'checkoutStale' as const satisfies import('@/types/generated/bindings').StackRestorePointRefusal
export const STACK_RESTORE_POINT_CHECKOUT_STALE_UNREFRESHABLE = 'checkoutStaleUnrefreshable' as const satisfies import('@/types/generated/bindings').StackRestorePointRefusal

export const STACK_REFRESH_FAILURE_COPY = {
  completed: 'Refreshed:',
  failed: 'Failed; files may have changed:',
  untouched: 'Untouched:',
} as const

export const STACK_JOB_RESTACK_PREFIX = 'stack-restack-'
export const STACK_JOB_RESTORE_PREFIX = 'stack-restore-'
export const STACK_JOB_SUBMISSION_PREFIX = 'stack-submission-'
export const STACK_UPSTREAM_MERGE_SCAN_LIMIT = 24
export const STACK_OPERATION_HISTORY_LIMIT = 50
export const STACK_GRAPH_LABEL_MAX_CHARS = 18

export const STACK_COPY = {
  importHandoffDismiss: 'Dismiss',
  nodeNotChecked: 'Not checked',
  operationHistory: 'Last operation details',
  parentBranches: (branches: string) => `Parent: ${branches}`,
  trunkBranch: (branch: string) => `Trunk: ${branch}`,
  heading: 'Stacked PRs',
  idle: 'Open a repository to see its stacks.',
  loading: 'Loading stacks…',
  loadFailed: 'Could not load stacks.',
  discoveryRejected: 'Some local stack candidates could not be discovered:',
  discoveryCandidates: 'Discovered local stack candidates',
  discoveryCandidateTitle: (branches: string[]) => branches.join(' → '),
  discoveryRepositoryUnavailable: 'Saved stacks are available, but automatic discovery is unavailable until this repository is restored.',
  discoveryOverlap: (names: string) => `Overlaps saved stack: ${names}`,
  discoveryAdopt: 'Adopt stack',
  discoveryAdoptInto: 'Update saved stack',
  empty: 'No stacks in this repository yet. Discover local branches and adopt a chain, or import one from gh-stack, Graphite or GitButler.',
  emptyWithImportOffer: 'No stacks yet. Review the import offer above.',
  nodeCount: (count: number) => pluralize(count, 'branch', 'branches'),
  provenanceNative: 'Native',
  provenanceImported: (tool: string) => `Imported from ${tool}`,
  provenanceDiscovered: (provider: string) => `Discovered from ${provider}`,
  frozenBranch: 'Frozen',

  previewHeading: 'Restack preview',
  previewBefore: 'Before',
  previewAfter: 'After',
  previewMovingRefs: (count: number) => pluralize(count, 'ref move'),
  previewVerdictCount: (label: string, count: number) => `${label}: ${count}`,
  previewConflicts: 'Some nodes need you before this restack can finish.',
  previewUnchangedOid: 'unchanged',
  previewProvisionalOid: (shortOid: string) => `${shortOid} (provisional, holds conflict markers)`,
  previewEmpty: 'Nothing to restack — the stack already matches its bases.',
  previewGraphHeading: 'Restack shape',
  previewGraphBefore: 'Before this restack',
  previewGraphAfter: 'After this restack',
  previewGraphLabel: (branchName: string) => branchName.length > STACK_GRAPH_LABEL_MAX_CHARS
    ? `${branchName.slice(0, STACK_GRAPH_LABEL_MAX_CHARS - 1)}…`
    : branchName,
  previewGraphNode: (branchName: string, verdictLabel: string) => `${branchName} — ${verdictLabel}`,
  previewGraphUnresolvedNode: (branchName: string, verdictLabel: string) =>
    `${branchName} — ${verdictLabel}; this restack could not resolve where it lands.`,
  previewGraphParentEdge: (childBranch: string, parentBranch: string) => `${childBranch} sits on ${parentBranch}`,
  previewGraphJoinEdge: (childBranch: string, parentBranch: string) => `${childBranch} also merges ${parentBranch}`,
  previewGraphUnresolvedLegend: 'Hollow nodes have no resolved position in this restack.',
  previewGraphJoinLegend: 'Dashed edges are joins — a second parent merged into the branch.',
  previewNextSteps: 'Next step: push and retarget',
  previewNextStepsEmpty: 'No pushes or provider retargets are needed after this restack.',
  previewPush: (branch: string) => `Push ${branch} to its remote`,
  previewRetarget: (branch: string, target: string) => `Update ${branch}'s pull request base to ${target} in its provider — not automated yet`,
  buildPreview: 'Preview restack',
  buildingPreview: 'Building restack preview…',
  applyPreview: 'Restack now',
  applying: 'Restacking…',
  applyFailed: 'Restack failed.',
  submissionPreview: 'Preview submission',
  submissionPreviewHeading: 'Submission preview',
  submissionPreviewFailed: 'Could not build the submission preview.',
  submissionConfirm: 'Submit stack',
  submissionConfirming: 'Submitting stack…',
  submissionCancel: 'Cancel',
  submissionLayerHeading: 'Layers, bottom to top',
  submissionLeaseAbsent: 'Absent on remote',
  submissionLeaseMissing: 'Remote tip unavailable',
  submissionProviderActions: 'Provider actions',
  submissionCompleted: 'Submission completed.',
  submissionRejected: 'Submission rejected.',
  submissionExpected: 'Expected remote tip:',
  submissionActual: 'Actual remote tip:',
  submissionNotApplicable: 'Not applicable',
  submissionInconsistent: 'Inconsistent pull requests:',
  submissionUnattempted: 'Actions not attempted:',
  submissionUncertain: 'Delivery is uncertain.',
  submissionCheckProvider: 'Check the provider state before retrying.',
  submissionUnconfirmed: 'Unconfirmed action:',
  submissionActionLeasePush: (branchName: string) => `Push ${branchName}`,
  submissionActionCreateChangeRequest: (branchName: string, targetBranch: string) => `Create PR for ${branchName} targeting ${targetBranch}`,
  submissionActionRetarget: (branchName: string) => `Retarget ${branchName}`,
  submissionActionUnstack: (branchName: string) => `Remove ${branchName} from its native stack`,
  submissionActionAdd: (branchName: string) => `Add ${branchName} to its native stack`,
  submissionActionCreate: 'Create native stack',

  continue: 'Continue restack',
  skip: 'Skip this node',
  abort: 'Abort restack',
  aborting: 'Aborting…',
  cleanUp: 'Clean up restack leftovers',
  cleaningUp: 'Cleaning up…',
  operationPaused: (branch: string) => `Paused on ${branch}`,
  divergedHeading: 'Rebuilding this merge would change its content',
  divergedExplainer: 'The original merge deliberately left this content out. Restore the exclusion here before continuing, or continue to accept the rebuilt merge.',

  undo: 'Undo restack',
  undoConfirmQuestion: 'Move every branch in this stack back to the commit it sat on before the restack?',
  undoConfirm: 'Undo the restack',
  undoCancel: 'Keep the restack',
  undoing: 'Undoing restack…',
  undoFailed: 'The undo did not finish. Check the branch tips before retrying.',
  undoRestored: (count: number) => `${pluralize(count, 'branch', 'branches')} moved back to the pre-restack commit.`,
  undoRestoredNone: 'Every branch was already at its pre-restack commit.',
  restorePointsHeading: 'Restore points',
  restorePointOperation: 'Before restack',
  restorePointsEmpty: 'No restore points yet.',
  restorePointsNotLoaded: 'Restore points have not loaded.',
  restorePointsLoading: 'Loading restore points…',
  restorePointsLoadFailed: 'Restore points could not be loaded.',
  restorePointStackChanged: 'Stack changed',
  restorePointUnknownStack: 'Unknown stack',
  skippedBranch: 'Skipped / behind parent',
  retrySkipped: 'Preview restack to retry skipped branches',
  completedWithSkipped: (branches: string, descendants: number) => `Restack completed with skipped branches: ${branches}${descendants > 0 ? ` and ${pluralize(descendants, 'descendant')}` : ''}. They still need a restack.`,
  importTrunk: (branch: string) => `Trunk: ${branch}`,
  importParent: (branch: string, primary: boolean) => `${primary ? 'Parent' : 'Join parent'}: ${branch}`,
  restorePointBranch: (branch: string, oid: string) => `${branch} → ${oid}`,

  refreshCheckout: 'Refresh the stale worktree',
  refreshCheckoutConfirmQuestion: 'Discard the files in that worktree and put it back on its branch? Uncommitted work there is lost.',
  refreshCheckoutConfirm: 'Discard and refresh',
  refreshCheckoutCancel: 'Leave the worktree alone',
  refreshingCheckout: 'Refreshing the worktree…',
  refreshCheckoutFailed: 'Checkout refresh stopped.',
  refreshCheckoutDone: (count: number) => `${pluralize(count, 'worktree')} put back on its branch.`,

  upstreamMergeBannerHeading: 'Upstream branch was merged',
  upstreamMergeBannerBody: (mergedBranch: string, newBaseBranch: string, childBranch: string) =>
    `${mergedBranch} was merged into ${newBaseBranch}, so ${childBranch} needs a new base. Review the restack preview before anything changes.`,
  upstreamMergePartialHeading: 'Upstream branch was partly merged',
  upstreamMergePartialBody: (mergedBranch: string, newBaseBranch: string, childBranch: string, unmatched: number) =>
    `Part of ${mergedBranch} was merged into ${newBaseBranch}, but ${pluralize(unmatched, 'commit')} did not land. Review the restack preview before anything changes; ${childBranch} may still need a new base.`,
  upstreamMergeBannerAction: 'Review restack preview',
  upstreamMergeBannerDismiss: 'Dismiss',
  upstreamMergeReparentAction: (childBranch: string, newBaseBranch: string) => `Move ${childBranch} onto ${newBaseBranch}`,
  upstreamMergeReparenting: 'Moving the branch…',
  upstreamMergeReparentFailed: 'The reparent was refused.',
  upstreamMergeReparented: (childBranch: string, newBaseBranch: string) => `${childBranch} now sits on ${newBaseBranch} in this stack. Preview a restack to move its commits.`,
  upstreamMergeCheckFailed: 'Could not check whether an upstream branch was merged.',
  upstreamMergeCheckRetry: 'Check again',
  upstreamMergeScanIncomplete: 'Some stacked branches have not been checked for a merged upstream yet.',
  upstreamMergeScanContinue: 'Check the rest',

  recoveryBannerHeading: 'Unfinished stack operations',
  recoveryBannerBody: (count: number) => `${pluralize(count, 'stack operation needs', 'stack operations need')} recovery.`,
  recoveryBannerAction: 'Review',
  recoveryIncompleteHeading: 'Unfinished',
  recoveryRecoverableHeading: 'Needs recovery',
  recoveryLoadFailed: 'Could not load unfinished stack operations.',

  importOfferHeading: (tool: string) => `Import your ${tool} stack`,
  importOfferAction: 'Review import',
  importOfferDismiss: 'Not now',
  importUnsupportedVersion: (tool: string) => `Detected a ${tool} stack in a format GitVane does not support yet.`,
  importBusy: (tool: string) => `${tool} is mid-operation. Try again once it finishes.`,
  importNothingImportable: (tool: string) => `A ${tool} stack was found, but nothing in it can be imported.`,
  importPreviewHeading: 'Import preview',
  importPreviewStacks: (count: number) => `${pluralize(count, 'stack')} to import`,
  importPreviewUnimportable: (count: number) => `${pluralize(count, 'branch', 'branches')} cannot be imported`,
  importPreviewBindingHints: (count: number) => `${pluralize(count, 'pull request binding')} detected`,
  importPreviewBindingHint: (branch: string, changeRequestNumber: number) => `${branch} → #${changeRequestNumber}`,
  importUnverifiedBindingHints: (count: number) => `${pluralize(count, 'pull request hint')} could not be verified and remain unbound.`,
  importPreviewMembershipChoice: (count: number) => `${pluralNoun(count, 'This branch is', `These ${count} branches are`)} already in a GitVane stack. Choose which membership to keep.`,
  importPreviewAlreadyImported: 'Already imported — existing membership retained',
  importPreviewFrozen: (count: number) => `${pluralize(count, 'branch', 'branches')} frozen by the foreign tool`,
  importConfirm: 'Import',
  importing: 'Importing…',
  importFailed: 'Import failed.',
  importDetectionFailed: 'Could not check for additional stacks.',
  importDetectionRetry: 'Check again',
  importHandoff: (tool: string) => `Now managed by GitVane; ${tool} metadata was left unchanged; further ${tool} changes are not picked up.`,
  reimportOffer: 'The foreign stack changed. Review the updated import preview.',

  joinGateSeparator: ', ',
  joinGateOpenExplainer: (parents: string, count: number) =>
    `${parents} ${pluralNoun(count, 'is', 'are')} merged into this branch and already landed on the trunk, so a restack will not rebuild that merge.`,
  joinGateBlockedExplainer: (parents: string, count: number) =>
    `${parents} ${pluralNoun(count, 'is', 'are')} merged into this branch but ${pluralNoun(count, 'has', 'have')} not landed on the trunk yet. Land ${pluralNoun(count, 'it', 'them')} before restacking, or the merge is rebuilt from unlanded work.`,
  joinNavigationFailed: 'Could not check whether this stack\'s joins are ready.',

  refusalFallback: 'The stack operation was refused.',
  ipcFailed: 'The stack request failed unexpectedly.',

  mergeBaseCollapseBadge: 'Parent rewritten',
  mergeBaseCollapseRecovered: (graphMergeBaseOid: string, recoveredAnchorOid: string) =>
    `The parent branch was squashed or rebased, so the graph merge base (${graphMergeBaseOid}) no longer matches what this branch actually forked from. GitVane replayed against the recovered content-equivalent commit (${recoveredAnchorOid}) instead.`,
  mergeBaseCollapseUnresolved: (graphMergeBaseOid: string) =>
    `The parent branch was rewritten and the graph merge base (${graphMergeBaseOid}) no longer matches what this branch forked from, but GitVane could not recover a reliable replacement. Review this restack carefully.`,

  anchorDeclineBadge: 'Anchor declined',
  anchorDeclineHeading: 'Paused by a rewritten upstream, not by a plain content conflict',
  anchorDeclinePartiallyMerged: (graphMergeBaseOid: string) =>
    `Part of the parent branch was squashed or rebased onto the trunk and part of it was not, so the graph merge base (${graphMergeBaseOid}) no longer describes where this branch forked. GitVane declined to replay against a recovered anchor that would have discarded the parent commits still waiting to land, and fell back to a commit-by-commit replay. The conflicts below come from that upstream rewrite.`,
  anchorDeclineRebaseMerged: (graphMergeBaseOid: string) =>
    `The parent branch landed on the trunk through a rebase, so the graph merge base (${graphMergeBaseOid}) no longer describes where this branch forked. GitVane could not prove a safe content-equivalent anchor and fell back to a commit-by-commit replay. The conflicts below come from that upstream rewrite.`,
  anchorDeclineForkUnpaired: (graphMergeBaseOid: string) =>
    `The parent branch landed on the trunk, but this branch's fork commit has no content-equivalent commit there, so the graph merge base (${graphMergeBaseOid}) cannot be replaced safely. GitVane declined the recovered anchor and fell back to a commit-by-commit replay. The conflicts below come from that upstream rewrite.`,
  anchorDeclineReparentNextStep: 'The parent has fully landed on the trunk, so reparenting this branch onto the merged upstream avoids replaying it against a rewritten base.',
  anchorDeclineNoReparent: 'Reparenting onto the merged upstream is not offered here, because the parent has not fully landed on the trunk. Land the rest of it, then restack.',
} as const

export const STACK_ANCHOR_VERDICT_LABELS = {
  recovered: STACK_COPY.mergeBaseCollapseBadge,
  declinedUpstreamPartiallyMerged: STACK_COPY.anchorDeclineBadge,
  declinedUpstreamRebaseMerged: STACK_COPY.anchorDeclineBadge,
  declinedForkPatchUnpaired: STACK_COPY.anchorDeclineBadge,
  unrecorded: STACK_COPY.mergeBaseCollapseBadge,
} as const satisfies Record<StackSyntheticAnchorVerdict, string>

export const STACK_ANCHOR_VERDICT_TONES = {
  recovered: 'warning',
  declinedUpstreamPartiallyMerged: 'danger',
  declinedUpstreamRebaseMerged: 'danger',
  declinedForkPatchUnpaired: 'danger',
  unrecorded: 'warning',
} as const satisfies Record<StackSyntheticAnchorVerdict, StackTone>

export const STACK_ANCHOR_VERDICT_EXPLAINERS = {
  recovered: (collapse: StackMergeBaseCollapse) => collapse.recoveredAnchorOid === null
    ? STACK_COPY.mergeBaseCollapseUnresolved(collapse.graphMergeBaseOid)
    : STACK_COPY.mergeBaseCollapseRecovered(collapse.graphMergeBaseOid, collapse.recoveredAnchorOid),
  declinedUpstreamPartiallyMerged: (collapse: StackMergeBaseCollapse) =>
    STACK_COPY.anchorDeclinePartiallyMerged(collapse.graphMergeBaseOid),
  declinedUpstreamRebaseMerged: (collapse: StackMergeBaseCollapse) =>
    STACK_COPY.anchorDeclineRebaseMerged(collapse.graphMergeBaseOid),
  declinedForkPatchUnpaired: (collapse: StackMergeBaseCollapse) =>
    STACK_COPY.anchorDeclineForkUnpaired(collapse.graphMergeBaseOid),
  unrecorded: (collapse: StackMergeBaseCollapse) =>
    STACK_COPY.mergeBaseCollapseUnresolved(collapse.graphMergeBaseOid),
} as const satisfies Record<StackSyntheticAnchorVerdict, (collapse: StackMergeBaseCollapse) => string>
