import { shortOid } from '@/constants/oid'
import type { ConsequenceBlocker, DeleteRemoteBranchRequest, DestructiveOperation, IpcError, LocalMergeStrategy, OperationConsequence } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export type RemoteDeleteOperation = Omit<DeleteRemoteBranchRequest, 'expectedRemoteOid'> & { kind: 'deleteRemoteBranch'; expectedRemoteOid: string }
export type LocalDeleteOperation = { kind: 'deleteLocalBranch'; branchName: string; merged: boolean; checkedRef: string }
export type LocalMergeConfirmationOperation = {
  kind: 'mergeLocalPullRequest'
  strategy: LocalMergeStrategy
  targetBranch: string
}
export type ConfirmationOperation = DestructiveOperation | RemoteDeleteOperation | LocalDeleteOperation | LocalMergeConfirmationOperation

export const REMOTE_DELETE_COPY = {
  title: 'Delete remote branch',
  description: (remoteName: string, branchName: string, oid: string) => `Delete branch ${branchName} from remote ${remoteName} at ${oid}.`,
  deleted: (remoteName: string, branchName: string) => `Deleted ${branchName} from remote ${remoteName}.`,
} as const

export const LOCAL_DELETE_COPY = {
  title: 'Delete local branch?',
  description: (branch: string) => `Delete local branch ${branch}?`,
  unmerged: (branch: string, checkedRef: string) => `${branch} is not merged into ${checkedRef}. Deleting it may discard commits.`,
} as const

export const LOCAL_MERGE_CONFIRMATION_COPY = {
  title: 'Merge local pull request',
  description: (strategy: LocalMergeStrategy, targetBranch: string) =>
    `${strategy === 'squash' ? 'Squash-merge' : 'Merge'} into ${targetBranch}.`,
} as const

export interface MainlineCandidate {
  index: number
  oid: string
  summary: string | null
}

export type DestructiveConfirmationFailure = IpcError & { alreadyPublished?: true }

export interface DestructiveConfirmationState {
  operation: DestructiveOperation
  consequence: OperationConsequence | null
  mainlineCandidates: readonly MainlineCandidate[]
  selectedMainlineIndex: number | null
  error: DestructiveConfirmationFailure | null
  pending: boolean
}

export const MAINLINE_PICKER_MINIMUM = 2
export const DESTRUCTIVE_CONFIRMATION_FAILURE_KEY = 'destructive-confirmation'
export const DESTRUCTIVE_CONFIRMATION_WARNING_KEY = 'destructive-confirmation-warning'


export const DESTRUCTIVE_CONFIRMATION_COPY = {
  titles: {
    resetHard: 'Reset branch and discard work',
    dropCommit: 'Drop commit',
    revertCommit: 'Revert commit',
    removeWorktreeWithBranch: 'Remove worktree and delete branch',
  },
  descriptions: {
    resetHard: (branchName: string, targetOid: string) => `${branchName} will be reset hard to ${shortOid(targetOid, 'compact')}.`,
    dropCommit: (commitOid: string) => `${shortOid(commitOid, 'compact')} will be removed from the branch history.`,
    revertCommit: (commitOid: string) => `A new commit undoing ${shortOid(commitOid, 'compact')} will be created.`,
    removeWorktreeWithBranch: (worktreePath: string, branchName: string) => `${worktreePath} will be removed and ${branchName} deleted.`,
  },
  blockers: {
    branchCheckedOutElsewhere: (worktreePath: string) => `The branch is checked out in another worktree at ${worktreePath}.`,
    worktreeIsCurrent: () => 'This is the current worktree and cannot be removed.',
    worktreeLocked: () => 'The worktree is locked. Unlock it before removing it.',
    branchUnmerged: (branchName: string, checkedRef: string) => `${branchName} is not merged into ${checkedRef}.`,
    dirtyWorktree: () => 'The worktree has uncommitted changes or contains a nested repository.',
    commitOutsideRewritableRange: (commitOid: string) => `${shortOid(commitOid, 'compact')} lies outside the range this operation can rewrite.`,
    mergeCommitUnsupported: (commitOid: string) => `${shortOid(commitOid, 'compact')} is a merge commit, which this operation does not support.`,
  },
  sections: {
    discardedCommits: (count: number) => `${pluralize(count, 'commit')} discarded`,
    deletedRefs: (count: number) => `${pluralize(count, 'ref')} deleted`,
    discardedPaths: (count: number) => `${pluralize(count, 'path')} discarded`,
    changedPaths: (count: number) => `${pluralize(count, 'path')} this operation will change`,
    removedWorktreePaths: (count: number) => `${pluralize(count, 'worktree')} removed`,
  },
  commitEntry: (oid: string, summary: string) => `${shortOid(oid, 'compact')} ${summary}`,
  blockersHeading: 'This operation cannot proceed:',
  truncated: 'The engine capped this list. More is affected than is shown here.',
  warning: 'This destroys work and cannot be undone here.',
  pending: 'Working out what this will destroy…',
  mainlineLegend: 'Keep the changes from this parent',
  mainlineOption: (index: number, oid: string, summary: string | null) => summary === null
    ? `${index}. ${shortOid(oid, 'compact')}`
    : `${index}. ${shortOid(oid, 'compact')} — ${summary}`,
  cancel: 'Cancel',
  confirm: 'Confirm',
  failed: 'The operation failed.',
  previewFailed: 'The consequences could not be calculated.',
} as const

type BlockerCopyKey = keyof typeof DESTRUCTIVE_CONFIRMATION_COPY.blockers
type BlockerCopyDrift = Exclude<ConsequenceBlocker['kind'], BlockerCopyKey> | Exclude<BlockerCopyKey, ConsequenceBlocker['kind']>
const blockerCopyMatchesEngine: BlockerCopyDrift extends never ? true : never = true
void blockerCopyMatchesEngine

type OperationCopyKey = keyof typeof DESTRUCTIVE_CONFIRMATION_COPY.titles
type OperationCopyDrift = Exclude<DestructiveOperation['kind'], OperationCopyKey> | Exclude<OperationCopyKey, DestructiveOperation['kind']>
const operationCopyMatchesEngine: OperationCopyDrift extends never ? true : never = true
void operationCopyMatchesEngine

export function consequenceBlockerSentence(blocker: ConsequenceBlocker): string {
  const copy = DESTRUCTIVE_CONFIRMATION_COPY.blockers
  switch (blocker.kind) {
    case 'branchCheckedOutElsewhere': return copy.branchCheckedOutElsewhere(blocker.worktreePath)
    case 'worktreeIsCurrent': return copy.worktreeIsCurrent()
    case 'worktreeLocked': return copy.worktreeLocked()
    case 'branchUnmerged': return copy.branchUnmerged(blocker.branchName, blocker.checkedRef)
    case 'dirtyWorktree': return copy.dirtyWorktree()
    case 'commitOutsideRewritableRange': return copy.commitOutsideRewritableRange(blocker.commitOid)
    case 'mergeCommitUnsupported': return copy.mergeCommitUnsupported(blocker.commitOid)
  }
}

export function destructiveOperationTitle(operation: DestructiveOperation): string {
  return DESTRUCTIVE_CONFIRMATION_COPY.titles[operation.kind]
}

export function destructiveConfirmationTitle(operation: ConfirmationOperation): string {
  if (operation.kind === 'deleteRemoteBranch') return REMOTE_DELETE_COPY.title
  if (operation.kind === 'deleteLocalBranch') return LOCAL_DELETE_COPY.title
  if (operation.kind === 'mergeLocalPullRequest') return LOCAL_MERGE_CONFIRMATION_COPY.title
  return destructiveOperationTitle(operation)
}

export function destructiveOperationDescription(operation: DestructiveOperation): string {
  const copy = DESTRUCTIVE_CONFIRMATION_COPY.descriptions
  switch (operation.kind) {
    case 'resetHard': return copy.resetHard(operation.branchName, operation.targetOid)
    case 'dropCommit': return copy.dropCommit(operation.commitOid)
    case 'revertCommit': return copy.revertCommit(operation.commitOid)
    case 'removeWorktreeWithBranch': return copy.removeWorktreeWithBranch(operation.worktreePath, operation.branchName)
  }
}

export interface ConsequenceSection {
  key: keyof typeof DESTRUCTIVE_CONFIRMATION_COPY.sections
  label: string
  entries: readonly string[]
}

export function consequenceSections(consequence: OperationConsequence): ConsequenceSection[] {
  const copy = DESTRUCTIVE_CONFIRMATION_COPY.sections
  const sections: ConsequenceSection[] = [
    { key: 'discardedCommits', label: copy.discardedCommits(consequence.discardedCommits.length), entries: consequence.discardedCommits.map(commit => DESTRUCTIVE_CONFIRMATION_COPY.commitEntry(commit.sha, commit.summary)) },
    { key: 'deletedRefs', label: copy.deletedRefs(consequence.deletedRefs.length), entries: consequence.deletedRefs },
    { key: 'discardedPaths', label: copy.discardedPaths(consequence.discardedPaths.length), entries: consequence.discardedPaths },
    { key: 'changedPaths', label: copy.changedPaths(consequence.changedPaths.length), entries: consequence.changedPaths },
    { key: 'removedWorktreePaths', label: copy.removedWorktreePaths(consequence.removedWorktreePaths.length), entries: consequence.removedWorktreePaths },
  ]
  return sections.filter(section => section.entries.length > 0)
}
