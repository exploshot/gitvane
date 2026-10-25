import type { BranchIntegrationBlockReason, BranchIntegrationOperation } from '@/types/generated/bindings'
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs'
import { pluralize } from '@/utils/pluralize'

const REMOTE_BRANCH_PREFIX = 'refs/remotes/'

export function integrationBranchName(reference: string): string {
  if (reference.startsWith(LOCAL_BRANCH_REF_PREFIX)) return reference.slice(LOCAL_BRANCH_REF_PREFIX.length)
  if (reference.startsWith(REMOTE_BRANCH_PREFIX)) return reference.slice(REMOTE_BRANCH_PREFIX.length)
  return reference
}

function commits(count: number): string {
  return pluralize(count, 'commit')
}

const DIRTY_TARGET_OVERLAP = 'Local changes would be overwritten by this operation'
const DIRTY_TARGET_IN_PROGRESS = 'The target worktree has an operation in progress'
const DIRTY_SOURCE_OVERLAP = 'The source worktree has uncommitted changes'
const DIRTY_SOURCE_IN_PROGRESS = 'The source worktree has an operation in progress'
const DIRTY_PATH_PREVIEW_LIMIT = 3

function dirtyWorktreeReason(overlap: string, inProgress: string, paths: readonly string[], omitted: number): string {
  if (paths.length === 0) return `${inProgress}.`
  const shown = paths.slice(0, DIRTY_PATH_PREVIEW_LIMIT).join(', ')
  const hidden = paths.length - DIRTY_PATH_PREVIEW_LIMIT + omitted
  return hidden > 0 ? `${overlap}: ${shown} and ${hidden} more.` : `${overlap}: ${shown}.`
}

export const BRANCH_INTEGRATION_COPY = {
  title: (operation: BranchIntegrationOperation, source: string, target: string) => {
    const sourceName = integrationBranchName(source)
    const targetName = integrationBranchName(target)
    switch (operation) {
      case 'rebase': return `Rebase ${sourceName} onto ${targetName}`
      case 'merge': return `Merge ${sourceName} into ${targetName}`
      case 'fastForward': return `Fast-forward ${targetName} to ${sourceName}`
    }
  },
  resultTitle: 'Branch integration result',
  originalCommitsBeforeRebase: 'Original commits before rebase',
  integratedCommits: 'Integrated commits',
  fastForward: 'Fast-forward',
  merge: 'Merge',
  rebase: 'Rebase onto',
  fastForwardUnavailable: (source: string, target: string) => `Fast-forward is not possible: ${integrationBranchName(target)} is not a strict ancestor of ${integrationBranchName(source)}.`,
  sourceMoved: 'The source branch changed after the drag began. Start the drag again.',
  targetUnavailable: 'This branch cannot accept the drop.',
  previewFailed: 'Could not inspect branch targets.',
  recoveryFailed: 'Could not recover branch integration sessions.',
  recoveryRemoteUnavailable: 'Branch integration sessions are not available for remote repositories.',
  recoveryWorktreeUnavailable: (source: string, target: string) => `Cannot resume ${integrationBranchName(source)} into ${integrationBranchName(target)}: its worktree is unavailable.`,
  resumeSession: (source: string, target: string) => `Resume ${integrationBranchName(source)} into ${integrationBranchName(target)}`,
  operationFailed: 'Could not integrate these branches.',
  continueFailed: 'Could not complete the merge.',
  abortFailed: 'Could not abort the merge.',
  continueRebaseFailed: 'Could not continue the rebase.',
  abortRebaseFailed: 'Could not abort the rebase.',
  undoFailed: 'Could not undo the branch integration.',
  cancel: 'Cancel',
  confirm: 'Run operation',
  moved: (count: number) => `${commits(count)} will be integrated`,
  moreCommits: (count: number) => `${commits(count)} more`,
  loadMoreCommits: 'Show more commits',
  commitListFailed: 'Could not load the remaining commits.',
  applied: (operation: BranchIntegrationOperation, count: number, branch: string) => {
    const name = integrationBranchName(branch)
    if (operation === 'merge') return `Merge completed on ${name}; ${commits(count)} integrated and a merge commit created.`
    if (operation === 'rebase') return `Rebase completed on ${name}; ${commits(count)} replayed.`
    return `Fast-forward completed on ${name}; ${commits(count)} integrated.`
  },
  undo: 'Undo integration',
  undoReference: (reference: string) => `Reflog entry: ${reference}`,
  undone: (branch: string) => `Integration undone on ${integrationBranchName(branch)}.`,
  conflicted: 'Conflicts need resolution. Open conflict resolution to continue.',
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
  dirtyTarget: (paths: readonly string[], omitted: number) => dirtyWorktreeReason(DIRTY_TARGET_OVERLAP, DIRTY_TARGET_IN_PROGRESS, paths, omitted),
  dirtySource: (paths: readonly string[], omitted: number) => dirtyWorktreeReason(DIRTY_SOURCE_OVERLAP, DIRTY_SOURCE_IN_PROGRESS, paths, omitted),
  mergeCommitReplay: 'Rebase cannot replay merge commits.',
  rebaseCommitLimit: 'Too many commits to rebase in one operation.',
  dismiss: 'Dismiss',
} as const

export function branchIntegrationReason(reason: BranchIntegrationBlockReason): string {
  switch (reason.kind) {
    case 'invalidPair': return BRANCH_INTEGRATION_COPY.invalidPair
    case 'empty': return BRANCH_INTEGRATION_COPY.empty
    case 'checkedOutElsewhere': return BRANCH_INTEGRATION_COPY.checkedOutElsewhere(reason.branchRef, reason.path)
    case 'dirtyTarget': return BRANCH_INTEGRATION_COPY.dirtyTarget(reason.paths, reason.omitted)
    case 'dirtySource': return BRANCH_INTEGRATION_COPY.dirtySource(reason.paths, reason.omitted)
    case 'mergeCommitReplay': return BRANCH_INTEGRATION_COPY.mergeCommitReplay
    case 'rebaseCommitLimit': return BRANCH_INTEGRATION_COPY.rebaseCommitLimit
  }
}

export const BRANCH_INTEGRATION_OPERATIONS = ['fastForward', 'merge', 'rebase'] as const
export const BRANCH_DRAG_MIME = 'text/plain'
export const BRANCH_DRAG_MARKER = 'GitVane branch'
export const BRANCH_INTEGRATION_COMMIT_PAGE_SIZE = 256
export const BRANCH_INTEGRATION_RECOVERY_RETRY_MS = 1_000
