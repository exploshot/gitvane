import type { StackBranchUnavailable, StackNodeOutcome, StackOperation, StackOperationStep } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const STACK_VIEW_COPY = {
  overview: 'Overview',
  restack: 'Restack preview',
  paused: 'Paused',
  submission: 'Submission preview',
  merged: 'Parent merged upstream',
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
  detailsHeader: 'Branch details and actions',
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
  prUnavailable: 'CI and review status unavailable in the local cache.',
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
