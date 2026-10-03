import type { StackNodeOutcome, StackOperation, StackOperationStep } from '@/types/generated/bindings'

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
  inSync: '#3fb950', parentMoved: '#e0a82e', tipMovedExternally: '#6cb2ff',
  parentMovedAndTipMovedExternally: '#f0883e', parentMerged: '#a597ff',
  conflicted: '#ff6b62', orphaned: '#d889ce', joinBlocked: '#8b91a1',
} as const satisfies Record<StackNodeOutcome['kind'], string>

export const STACK_VERDICT_COLORS = {
  unchanged: '#9aa0ad', clean: '#3fb950', autoResolved: '#39c5cf',
  needsResolution: '#ff6b62', joinTreeDiverged: '#f0883e', blockedByUpstreamConflict: '#e0a82e',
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
