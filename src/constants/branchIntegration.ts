import type { BranchIntegrationBlockReason } from '@/types/generated/bindings'

export const BRANCH_INTEGRATION_COPY = {
  title: (source: string, target: string) => `Integrate ${source} into ${target}`,
  resultTitle: 'Branch integration result',
  fastForward: 'Fast-forward',
  merge: 'Merge',
  rebase: 'Rebase onto',
  fastForwardUnavailable: 'Target is not a strict ancestor of the dragged branch.',
  sourceMoved: 'The source branch changed after the drag began. Start the drag again.',
  targetUnavailable: 'This branch cannot accept the drop.',
  previewFailed: 'Could not inspect branch targets.',
  recoveryFailed: 'Could not recover branch integration sessions.',
  resumeSession: (source: string, target: string) => `Resume ${source} into ${target}`,
  operationFailed: 'Could not integrate these branches.',
  continueFailed: 'Could not complete the merge.',
  abortFailed: 'Could not abort the merge.',
  continueRebaseFailed: 'Could not continue the rebase.',
  abortRebaseFailed: 'Could not abort the rebase.',
  undoFailed: 'Could not undo the branch integration.',
  cancel: 'Cancel',
  confirm: 'Run operation',
  moved: (count: number) => `${count} commits will move`,
  moreCommits: (count: number) => `${count} more commits`,
  loadMoreCommits: 'Show more commits',
  loadingCommits: 'Loading commits…',
  commitListFailed: 'Could not load the remaining commits.',
  applied: (operation: string, count: number, branch: string) => `${operation} completed on ${branch}; ${count} commits moved.`,
  undo: 'Undo integration',
  undoReference: (reference: string) => `Reflog entry: ${reference}`,
  undone: (branch: string) => `Integration undone on ${branch}.`,
  conflicted: (path: string) => `Conflicts need resolution in ${path}.`,
  inspectConflicts: 'Open conflict resolution',
  continueRebase: 'Continue rebase',
  abortRebase: 'Abort rebase',
  rebaseResolution: 'Resolve or abort the branch rebase',
  continueMerge: 'Complete merge',
  abortMerge: 'Abort merge',
  mergeResolution: 'Resolve or abort the branch merge',
  invalidPair: 'Choose a different source and target branch.',
  empty: 'No commits can be moved between these branches.',
  checkedOutElsewhere: (branch: string, path: string) => `${branch} is checked out in another worktree: ${path}`,
  dirtyTarget: (path: string) => `Target worktree has uncommitted changes: ${path}`,
  dirtySource: (path: string) => `Source worktree has uncommitted changes: ${path}`,
  mergeCommitReplay: 'Rebase cannot replay merge commits.',
  rebaseCommitLimit: 'Too many commits to rebase in one operation.',
  dismiss: 'Dismiss',
} as const

export function branchIntegrationReason(reason: BranchIntegrationBlockReason): string {
  switch (reason.kind) {
    case 'invalidPair': return BRANCH_INTEGRATION_COPY.invalidPair
    case 'empty': return BRANCH_INTEGRATION_COPY.empty
    case 'checkedOutElsewhere': return BRANCH_INTEGRATION_COPY.checkedOutElsewhere(reason.branchRef, reason.path)
    case 'dirtyTarget': return BRANCH_INTEGRATION_COPY.dirtyTarget(reason.path)
    case 'dirtySource': return BRANCH_INTEGRATION_COPY.dirtySource(reason.path)
    case 'mergeCommitReplay': return BRANCH_INTEGRATION_COPY.mergeCommitReplay
    case 'rebaseCommitLimit': return BRANCH_INTEGRATION_COPY.rebaseCommitLimit
  }
}

export const BRANCH_INTEGRATION_OPERATIONS = ['fastForward', 'merge', 'rebase'] as const
export const BRANCH_DRAG_MIME = 'text/plain'
export const BRANCH_DRAG_MARKER = 'GitVane branch'
export const BRANCH_INTEGRATION_COMMIT_PAGE_SIZE = 256
