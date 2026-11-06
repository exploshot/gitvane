import { LAYER } from '@/constants/layers'

export const CONTEXT_MENU_GEOMETRY = {
  panelWidth: 360,
  viewportMargin: 12,
  triggerGap: 4,
  estimatedItemHeight: 36,
  layer: LAYER.menu,
} as const

export const CONTEXT_MENU_KEYS = {
  dismiss: 'Escape',
  next: 'ArrowDown',
  previous: 'ArrowUp',
  first: 'Home',
  last: 'End',
} as const

export const CONTEXT_MENU_COPY = {
  label: 'Context actions',
  labelFor: (target: string) => `Actions for ${target}`,
  copyPathFailed: 'Could not copy the file path.',
  unavailable: {
    remoteDelete: 'Deleting a remote branch requires an open repository and a remote branch commit.',
    reviewLoading: 'Looking up the pull request.',
    branchMutation: 'Git mutation is not available from this menu yet.',
    connectProviderAccount: 'Connect a GitHub or GitLab account to start a pull request.',
    remoteNotLinked: 'This remote is not linked to a connected provider repository.',
    startPrCheckFailed: 'Could not check whether this pull request can be started.',
    startPrRequiresRemoteBranch: 'Start a pull request from a remote branch or a local branch with an upstream.',
    startPrRequiresRepository: 'Open a repository to start a pull request.',
    unsupportedProviderHost: 'Starting a pull request is unavailable for this provider host.',
    githubEnterpriseStartPr: 'GitHub Enterprise Server pull requests are coming soon.',
    selfHostedStartPr: 'Self-hosted provider pull requests are coming soon.',
    missingDefaultBranch: 'The provider repository has no default branch.',
    defaultBranchStartPr: 'The source branch is the default branch.',
    staleRemoteBranch: 'The selected remote branch changed. Open the menu again.',
    graphAction: 'This graph action is not available from this menu yet.',
    upstream: 'Upstream configuration is not available from this menu yet.',
    patchExport: 'Patch export is not available from this menu yet.',
    fileStash: 'File-level stashing is not available from this menu yet.',
    externalDiff: 'External diff-tool selection is not connected yet.',
    externalEditor: 'External editor selection is not connected yet.',
    editViaDiff: 'Open the file diff to edit it.',
    committedFiles: 'Committed files are read-only in History.',
    historyReadOnly: 'This History view inspector is read-only.',
    worktreeBusy: 'Wait for the current worktree operation to finish.',
    worktreeRemoval: 'This worktree cannot be removed while it is current or locked.',
    pinRequiresRef: 'Pin to Left needs a branch or tag on this commit.',
    rebaseChecking: 'Checking whether this range can be rebased.',
    rebaseCheckFailed: 'Could not check whether this range can be rebased.',
    rebaseAvailabilityUnknown: 'Could not determine whether this range can be rebased.',
    rebaseRequiresRepository: 'Open a repository to rebase interactively.',
    rebaseRequiresHead: 'Interactive rebase needs a checked-out branch with a commit.',
    rebaseRangeContainsMerge: (mergeSha: string) =>
      `Interactive rebase cannot replay merge commit ${mergeSha}. Choose a commit above the merge.`,
    revertRootCommit: 'A root commit has no parent line of development to revert onto.',
    targetInspecting: 'Checking this commit against the current branch.',
    targetUnavailable: 'The current branch and commit could not be checked.',
    targetChanged: 'The repository or commit changed. Open the menu again.',
    rewriteOutsideHead: 'This commit is not reachable from the current checked-out branch.',
    rewriteRoot: 'A root commit cannot be replayed by the history editor.',
    moveWithoutOlderNeighbor: 'There is no older commit to move past.',
    branchDeleteCheckedOut: 'A checked-out branch cannot be deleted here.',
    branchDeleteWorktreeUnavailable: 'Worktree occupancy could not be checked for this branch.',
    interactiveRebaseEmptyRange: 'The selected commit has no commits after it to replay.',
    interactiveRebaseMerge: 'The replay range contains a merge commit.',
    deleteFile: (path: string) => `Deleting ${path} is not available from this menu yet.`,
  },
  labels: {
    selectCommit: 'Select commit',
    copyBranchName: 'Copy branch name',
    copyCommitSha: 'Copy commit SHA',
    copyFilePath: 'Copy file path',
    openDiff: 'Open diff',
    openWorktree: 'Open worktree',
    openThisWorktree: 'Open this worktree',
    openWorktreeInNewTab: 'Open worktree in new tab',
    removeWorktreeAndBranch: 'Remove worktree and delete branch',
    lockWorktree: 'Lock this worktree',
    setUpstream: 'Set Upstream',
    createBranchHere: 'Create branch here',
    checkoutCommit: 'Checkout this commit (detached HEAD)',
    createWorktreeFromCommit: 'Create worktree from this commit',
    createPatchFromCommit: 'Create patch from commit (copy)',
    resetBranch: 'Reset branch to this commit',
    resetCurrentBranchSoft: 'Reset current branch to this commit (soft)',
    resetCurrentBranchMixed: 'Reset current branch to this commit (mixed)',
    resetCurrentBranchHard: 'Reset current branch to this commit (hard)',
    editCommitMessage: 'Edit commit message',
    revertCommit: 'Revert commit',
    cherryPick: 'Cherry-pick',
    dropCommit: 'Drop commit',
    moveCommitDown: 'Move commit down',
    rebaseInteractiveFromHere: 'Rebase interactively from here…',
    startPullRequest: 'Start a pull request',
    viewPullRequestChanges: 'View pull request changes',
    openPullRequestInBrowser: 'Open pull request in browser',
    viewPullRequestOnGitHub: 'View pull request',
    applyPatch: 'Apply patch',
    hide: 'Hide',
    pinToLeft: 'Pin to Left',
    unpinFromLeft: 'Unpin from Left',
    solo: 'Solo',
    compareWithWorkingDirectory: 'Compare commit against working directory',
    createTag: 'Create tag here',
    createAnnotatedTag: 'Create annotated tag here',
    ignoreFile: 'Ignore',
    stashFile: 'Stash file',
    openInExternalDiff: 'Open in external diff tool',
    openInExternalEditor: 'Open in external editor',
    openInDefaultProgram: 'Open file in default program',
    showInFinder: 'Show in Finder',
    createPatchFromFile: 'Create patch from file changes',
    editFile: 'Edit file',
    deleteFile: 'Delete file',
    checkout: (ref: string) => `Checkout ${ref}`,
    mergeIntoCurrent: 'Merge into current',
    rebaseCurrentOnto: 'Rebase current onto',
    createWorktreeFrom: (ref: string) => `Create worktree from ${ref}`,
    resetRef: (name: string) => `Reset ${name} to this commit`,
    renameRef: (name: string) => `Rename ${name}`,
    deleteRef: (name: string) => `Delete ${name}`,
    pullRequestTo: (ref: string) => `Start a pull request to ${ref}`,
  },
} as const

export interface ContextMenuSeparator {
  kind: 'separator'
  id: string
}

export interface ContextMenuCommand {
  kind: 'command'
  id: string
  label: string
  destructive: boolean
}

export interface ContextMenuDisabledCommand {
  kind: 'disabled'
  id: string
  label: string
  reason: string
  destructive: boolean
}

export type ContextMenuAction = ContextMenuSeparator | ContextMenuCommand | ContextMenuDisabledCommand

export function menuSeparator(id: string): ContextMenuSeparator {
  return { kind: 'separator', id }
}

export function menuItem(id: string, label: string, destructive = false): ContextMenuCommand {
  return { kind: 'command', id, label, destructive }
}

export function disabledItem(id: string, label: string, reason: string, destructive = false): ContextMenuDisabledCommand {
  return { kind: 'disabled', id, label, reason, destructive }
}

export function conditionalItem(
  available: boolean, id: string, label: string, reason: string, destructive = false,
): ContextMenuAction {
  return available ? menuItem(id, label, destructive) : disabledItem(id, label, reason, destructive)
}

export function withoutEmptySeparatorGroups(actions: readonly ContextMenuAction[]): ContextMenuAction[] {
  const grouped: ContextMenuAction[] = []
  for (const action of actions) {
    const previous = grouped.at(-1)
    if (action.kind === 'separator' && (previous === undefined || previous.kind === 'separator')) continue
    grouped.push(action)
  }
  return grouped.at(-1)?.kind === 'separator' ? grouped.slice(0, -1) : grouped
}
