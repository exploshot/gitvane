import type { StackBranchUnavailable, StackNodeOutcome, StackOperation, StackOperationStep } from '@/types/generated/bindings'
import type { StatusTone } from '@/constants/shell'
import { pluralize } from '@/utils/pluralize'

export const STACK_RESTORE_POINT_PREVIEW_LIMIT = 3
export const STACK_LOADING_SKELETON_LINES = 3
export const STACK_COLUMN_HEADER_CLASSES = 'min-h-gc-60 shrink-0 border-b border-bd px-gc-16'

export const STACK_CONFIRMATION_UI = {
  undo: 'stacks.undo',
  refreshCheckout: 'stacks.refresh-checkout',
  restorePoint: 'stacks.restore-point',
  restorePointRefresh: 'stacks.restore-point-refresh',
  restack: 'stacks.restack',
  submission: 'stacks.submission',
  import: 'stacks.import',
} as const

export const STACK_CREATE_FAILURE_IDENTITY = {
  name: 'name',
  branch: 'branch',
} as const

export const STACK_VIEW_MESSAGE_IDENTITY = {
  trunkUnavailable: (repoPath: string, stackId: string) => `stack-trunk:${repoPath}:${stackId}`,
  importUnavailable: (repoPath: string) => `stack-import-unavailable:${repoPath}`,
  projection: (repoPath: string) => `stack-projection:${repoPath}`,
  projectionKind: 'stack-projection',
  name: (repoPath: string, stackId: string) => `stack-name:${repoPath}:${stackId}`,
} as const

export const STACK_CONFIRMATION_HOOKS = {
  undo: {
    wrapper: { 'data-ui': 'stacks.undo-confirm' },
    confirm: { 'data-stack-undo-confirm': '' },
    cancel: { 'data-stack-undo-cancel': '' },
  },
  refreshCheckout: {
    wrapper: { 'data-ui': 'stacks.refresh-checkout-confirm' },
    confirm: { 'data-stack-refresh-checkout-confirm': '' },
    cancel: { 'data-stack-refresh-checkout-cancel': '' },
  },
  restorePoint: {
    wrapper: { 'data-stack-restore-confirm': '' },
    confirm: { 'data-stack-restore-confirm-action': '' },
    cancel: { 'data-stack-restore-cancel': '' },
  },
  restorePointRefresh: {
    wrapper: { 'data-stack-restore-point-refresh-confirm': '' },
    confirm: { 'data-stack-restore-point-refresh-confirm-action': '' },
    cancel: { 'data-stack-restore-point-refresh-cancel': '' },
  },
  restack: {
    confirm: { 'data-stack-apply-restack': '' },
    cancel: { 'data-stack-cancel-restack': '' },
  },
  submission: {
    confirm: { 'data-stack-submission-confirm': '' },
    cancel: { 'data-stack-submission-cancel': '' },
  },
  import: {
    confirm: { 'data-stack-confirm-import': '' },
    cancel: { 'data-stack-cancel-import-preview': '' },
  },
} as const

export const STACK_VIEW_COPY = {
  overview: 'Overview',
  mode: 'Stack view',
  native: 'Native',
  stackOverview: 'Stack overview',
  stacks: 'Stacks',
  noStacks: 'No stacks yet',
  noStacksReason: 'No native stacks or stacked branches were detected in this repository.',
  candidatesReason: 'Local stack candidates are ready to adopt. You can also create or import a stack.',
  importableReason: 'An importable stack was detected. Review its metadata or create a native stack.',
  unsupportedReason: 'Stack metadata was detected in an unsupported format. See the message centre for details.',
  repositoryUnavailable: 'Repository unavailable. Refresh or reopen it to see stacks.',
  nativeStackCount: (count: number) => `${count} native stacks in this repository`,
  stackListFooter: 'Stacks keep related branches in order from trunk to tip. Select a stack to inspect its branches.',
  unnamedStack: 'Unnamed stack',
  renameStack: 'Rename stack',
  nameLabel: 'Stack name',
  saveName: 'Save name',
  cancelName: 'Cancel',
  nameRequired: 'Enter a stack name.',
  renameFailed: 'Could not save the stack name. Refresh and retry.',
  builtOn: (trunk: string, count: number, fork: string) => `Built on ${trunk} · ${pluralize(count, 'branch', 'branches')} · fork point ${fork}`,
  trunkCard: (trunk: string) => `trunk ${trunk}`,
  healthy: 'Healthy',
  needsAttention: 'Needs attention',
  healthUnavailable: 'Health unavailable',
  trunkUnavailable: 'Trunk branch unavailable. Restore the branch or refresh the repository.',
  branches: 'Branches',
  branchHint: 'Branch tips and parent links · trunk at bottom',
  branchState: 'Current branch',
  selectedBranch: 'Selected branch',
  branchActions: 'Branch actions',
  aheadBehind: 'Ahead / behind',
  restackBranches: (count: number) => `Restack ${pluralize(count, 'branch', 'branches')}`,
  moreActions: 'More stack actions',
  moreGlyph: '⋯',
  expandedGlyph: '⌄',
  collapsedGlyph: '›',
  ciShort: 'CI',
  noPullRequest: 'No PR',
  trunk: 'Trunk',
  pullRequestChip: (number: number, state: string, ci: string | null) => `#${number} ${state.charAt(0).toUpperCase()}${state.slice(1)}${ci === null ? '' : ` · ✓ ${ci}`}`,
  pullRequestDetail: (number: number, state: string, ciPassed: boolean) => `#${number} · ${state.charAt(0).toUpperCase()}${state.slice(1)}${ciPassed ? ' · CI passed' : ''}`,
  parentBase: (parent: string, fork: string) => `${parent} · ${fork}`,
  forkPoint: (fork: string) => `fork point · ${fork}`,
  aheadBehindCompact: (ahead: number, behind: number) => `+${ahead} / −${behind}`,
  completeOperation: (label: string, count: number) => `${label} ✓ · ${pluralize(count, 'branch', 'branches')}`,
  restorePointLabel: 'Restore point',
  restorePointNote: 'Restore points are saved before restack operations.',
  undoRestack: 'Undo restack',
  showAllRestorePoints: (count: number) => `Show all (${count})`,
  showFewerRestorePoints: 'Show fewer',
  buildFromTrunk: 'Build from your trunk',
  trunkOnlyHeading: 'Give related branches a path forward.',
  trunkOnlyDetail: (trunk: string) => `A stack connects branches in order from ${trunk}. Review each branch, restack when a parent moves, and submit pull requests from one place.`,
  healthyTrunk: 'Healthy trunk',
  readyForBranch: 'Ready for the first branch in a stack',
  trunkOnly: 'Trunk only',
  createStack: 'Create stack',
  createStackName: 'Stack name',
  createStackTrunk: 'Trunk branch',
  createStackInitialBranch: 'Initial branch',
  createStackSave: 'Create stack',
  createStackCancel: 'Cancel',
  createStackNameRequired: 'Enter a stack name.',
  createStackBranchRequired: 'Select a trunk and an initial branch.',
  createStackNoBranches: 'Create a local branch from the trunk, then refresh the repository.',
  createStackFailed: 'Could not create the stack. Refresh and retry.',
  createStackDuplicate: 'This branch already belongs to another stack.',
  createStackProgress: 'Creating stack',
  importStack: 'Import stack',
  importUnavailable: 'No importable local stack was found.',
  showBranches: (count: number) => `Show ${pluralize(count, 'branch', 'branches')}`,
  tree: 'Tree',
  linear: 'Linear',
  details: 'Branch details',
  subtree: 'Descendants',
  outsideSubtree: 'Outside subtree',
  restackSubtree: 'Restack subtree',
  submitSubtree: 'Submit subtree',
  subtreeScope: (branch: string) => `Subtree rooted at ${branch}`,
  layer: (depth: number) => `Layer ${depth}`,
  timeline: 'Operations and restore points',
  uncertainSubmissionGuidance: 'Check remote branches and pull requests before retrying. Delivery has not been confirmed.',
  recoverSubmission: 'Recover',
  recoveringSubmission: 'Checking remote…',
  recoverSubmissionFailed: 'Could not recover this submission.',
  recoverSubmissionLeaseHeld: 'Another agent holds the repository lease. Try again after it releases the lease.',
  parent: 'Parent',
  fork: 'Fork point',
  tip: 'Tip',
  pullRequest: 'Pull request',
  base: 'PR base',
  children: 'Children',
  worktree: 'Worktree',
  conflicts: 'Conflicted paths',
  blocked: 'Blocked descendants',
  resolver: 'Open in conflict resolver',
  previous: 'Previous in walk',
  next: 'Next in walk',
  steps: 'Operation steps',
  branch: 'Branch',
  step: '#',
  action: 'Action',
  state: 'State',
  checkMerges: 'Check upstream merges',
  noSelection: 'Select a branch to inspect its parents and pull request.',
  walk: (position: number, count: number) => `${position} of ${count} in tree walk`,
} as const

export const STACK_OUTCOME_LABELS = {
  inSync: 'In sync', parentMoved: 'Parent moved', tipMovedExternally: 'Tip moved externally',
  parentMovedAndTipMovedExternally: 'Parent and tip moved', parentMerged: 'Parent merged',
  conflicted: 'Conflicted', orphaned: 'Orphaned', joinBlocked: 'Join blocked',
} as const satisfies Record<StackNodeOutcome['kind'], string>

export const STACK_OUTCOME_COLORS = {
  inSync: 'var(--gc-green)', parentMoved: 'var(--gc-amber)', tipMovedExternally: 'var(--gc-blue)',
  parentMovedAndTipMovedExternally: 'var(--gc-agent-conflict)', parentMerged: 'var(--gc-ac2)',
  conflicted: 'var(--gc-red)', orphaned: 'var(--gc-pink)', joinBlocked: 'var(--gc-tx3)',
} as const satisfies Record<StackNodeOutcome['kind'], string>

export const STACK_OUTCOME_TONES = {
  inSync: 'success', parentMoved: 'warning', tipMovedExternally: 'info',
  parentMovedAndTipMovedExternally: 'danger', parentMerged: 'accent',
  conflicted: 'danger', orphaned: 'danger', joinBlocked: 'neutral',
} as const satisfies Record<StackNodeOutcome['kind'], StatusTone>

export const STACK_VERDICT_COLORS = {
  unchanged: 'var(--gc-tx3)', clean: 'var(--gc-green)', autoResolved: 'var(--gc-teal)',
  needsResolution: 'var(--gc-red)', joinTreeDiverged: 'var(--gc-agent-conflict)', blockedByUpstreamConflict: 'var(--gc-amber)',
} as const

export const STACK_ROW_COPY = {
  inSync: 'The parent and branch tips match the recorded stack.',
  parentMoved: 'The parent branch moved. Preview a restack from this branch to replay its commits.',
  tipMovedExternally: 'This branch moved outside GitVane. Adopt its tip if the move only added commits.',
  parentMovedAndTipMovedExternally: 'The parent and this branch both moved. Adopt a fast-forwarded tip, then preview a restack.',
  parentMerged: 'The parent was merged upstream. Review the upstream merge before restacking.',
  conflicted: 'Restack stopped at a conflict. Resolve it in the operation panel.',
  orphaned: 'The parent branch is missing. Restore it or reparent this branch before restacking.',
  joinBlocked: 'A secondary parent is not merged. Resolve the join before continuing.',
  tipRewritten: 'This tip was rewritten or its recorded commit is missing. Review history before changing the stack.',
  summary: 'Stack health',
  checkingStates: 'Checking branch states…',
  layerExplainer: 'This branch is a layer in the pending submission.',
  skippedExplainer: 'The previous restack skipped this branch. Retry it from here.',
  frozenExplainer: 'This imported branch is frozen until its ownership is reviewed.',
  inSyncCount: (count: number) => `${count} in sync`,
  restackCount: (count: number) => `${count} need restack`,
  driftCount: (count: number) => `${count} drifted`,
  lastRefresh: (value: string) => `Updated ${value}`,
  neverRefreshed: 'Waiting for first refresh',
  retry: 'Retry branch details',
  partial: 'Some branch details are unavailable.',
  branchDetailsLoading: 'Loading branch details…',
  branchDetailsError: 'Branch details could not be loaded.',
  unavailable: 'Unavailable',
  commits: (count: number) => pluralize(count, 'commit'),
  showCommits: 'Show commits',
  hideCommits: 'Hide commits',
  moreCommits: 'Showing the newest commits only.',
  aheadBehind: (ahead: number, behind: number) => `${ahead} ahead · ${behind} behind`,
  changeSize: (files: number, additions: number, deletions: number) => `${pluralize(files, 'file')} · +${additions} −${deletions}`,
  checkout: 'Checkout',
  checkedOut: 'Checked out',
  restack: 'Restack from here',
  resolveConflict: 'Resolve conflict',
  reviewMerge: 'Review upstream merge',
  adoptTip: 'Adopt tip',
  openHistory: 'History',
  openDiff: 'Diff',
  openPullRequest: 'Open PR',
  copyName: 'Copy name',
  copied: 'Branch name copied.',
  copyFailed: 'Could not copy branch name.',
  checkoutFailed: 'Checkout failed. Review the repository state and retry.',
  prOpenFailed: 'Could not open this pull request.',
  historyUnavailable: 'The branch tip is unavailable. Refresh and retry.',
  diffUnavailable: 'The branch or parent tip is unavailable. Refresh and retry.',
  prUnavailable: 'Pull request status, CI, and review are unavailable.',
  ci: (value: string) => `CI: ${value}`,
  review: (value: string) => `Review: ${value}`,
  prStale: 'PR facts may be stale for this tip.',
} as const

export const STACK_BRANCH_UNAVAILABLE_COPY = {
  missingBranch: 'Branch is missing. Refresh the stack.',
  missingParent: 'Parent branch is missing. Restore it or reparent this branch.',
  noCommonAncestor: 'The branch and parent have no shared commit. Review their history.',
} as const satisfies Record<StackBranchUnavailable, string>

export const STACK_BRANCH_UNAVAILABLE_REASONS: ReadonlySet<string> = new Set(Object.keys(STACK_BRANCH_UNAVAILABLE_COPY))

export const STACK_ROW_PR_STATES: ReadonlySet<string> = new Set(['open', 'closed', 'merged', 'locked'])
export const STACK_ROW_REVIEW_STATES: ReadonlySet<string> = new Set(['approved', 'changesRequested', 'reviewRequired'])

export const STACK_VERDICT_EXPLAINERS = {
  unchanged: 'The preview leaves this branch unchanged.',
  clean: 'The preview can replay this branch without a conflict.',
  autoResolved: 'The preview reused or computed a resolution for this branch.',
  needsResolution: 'The preview found a conflict that needs your decision.',
  joinTreeDiverged: 'The join branch content changed and needs review.',
  blockedByUpstreamConflict: 'An earlier conflict blocks this branch.',
} as const

export const STACK_STEP_LABELS = {
  pending: 'Pending', dispatching: 'Dispatching', applied: 'Applied', failed: 'Failed',
  notApplied: 'Not applied', diverged: 'Diverged', uncertain: 'Uncertain',
  rolledBack: 'Rolled back', skipped: 'Skipped',
} as const satisfies Record<StackOperationStep['state'], string>

export const STACK_ACTION_LABELS = {
  refUpdate: 'Update ref', push: 'Push', retargetBase: 'Retarget base', recordImport: 'Record import',
  leasePush: 'Lease push', createChangeRequest: 'Create PR', submissionRetargetBase: 'Retarget PR base', unstackPullRequest: 'Unstack PR',
  addToNativeStack: 'Add to native stack', createNativeStack: 'Create native stack',
} as const satisfies Record<StackOperationStep['action']['kind'], string>

export const STACK_ACTIVITY_LABELS = {
  restack: 'Restack', submit: 'Submission', import: 'Import',
} as const satisfies Record<StackOperation['kind'], string>

export const STACK_ACTIVITY_STATE_LABELS = {
  planned: 'Planned', running: 'Running', paused: 'Paused', completed: 'Completed',
  aborted: 'Aborted', failed: 'Failed',
} as const satisfies Record<StackOperation['state']['kind'], string>

export const STACK_SCOPE_EXCLUSION_REF_PREFIX = 'refs/ngg/stack-scope-excluded/'
