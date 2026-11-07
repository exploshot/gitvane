import { FETCH_SHORTCUT, PULL_SHORTCUT, PUSH_SHORTCUT } from '@/constants/keyboardShortcuts'
import type { KeyboardShortcut } from '@/constants/keyboardShortcuts'
import type { IconName } from '@/constants/shell'
import type { PullRefusalReason, PullStatus } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const REPOSITORY_COMMAND_LOCK = 'repository-command'
export const REPOSITORY_COMMAND_MESSAGE_IDENTITY = {
  pull: (path: string, status: PullStatus) => `repository-command:${path}:pull:${status}`,
  invalid: (path: string) => `repository-command:${path}:invalid`,
  refreshFailed: (path: string) => `repository-command:${path}:refresh-failed`,
  remotesUnavailable: (path: string) => `repository-command:${path}:remotes-unavailable`,
  completed: (path: string) => `repository-command:${path}:completed`,
  branch: (path: string, operation: 'create' | 'delete') => `repository-command:${path}:branch:${operation}`,
} as const
export const REPOSITORY_FETCH_REFSPEC = (remoteName: string) => `+refs/heads/*:refs/remotes/${remoteName}/*`
export const REPOSITORY_COMMAND_COMPLETION = {
  completed: 'completed', refreshFailed: 'refreshFailed', abandoned: 'abandoned',
} as const
export type RepositoryCommandCompletion = typeof REPOSITORY_COMMAND_COMPLETION[keyof typeof REPOSITORY_COMMAND_COMPLETION]
export const MESSAGE_INSIGHTS_DEBOUNCE_MS = 250
export const MESSAGE_INSIGHTS_RETRY_MS = 1000
export const REPOSITORY_COMMAND_GROUPS = [
  { label: 'localCommands', commands: ['commit', 'branch'] },
  { label: 'networkCommands', commands: ['fetch', 'pull', 'push'] },
] as const
export const REPOSITORY_COMMAND_KINDS = REPOSITORY_COMMAND_GROUPS.flatMap(group => group.commands)
export const REPOSITORY_COMMAND_COMPACT_GROUPS = [REPOSITORY_COMMAND_GROUPS[0]] as const
export type RepositoryCommandKind = typeof REPOSITORY_COMMAND_GROUPS[number]['commands'][number]
export const REPOSITORY_COMMAND_NETWORK_MENU_KINDS = ['pull', 'push'] as const
export type RememberedCommandKind = Extract<RepositoryCommandKind, 'fetch' | 'pull' | 'push'>
export const REPOSITORY_REMEMBERED_COMMAND_KINDS: readonly RememberedCommandKind[] = ['fetch', 'pull', 'push']
export type SplitCommandKind = Exclude<RepositoryCommandKind, 'commit'>
export const REPOSITORY_SPLIT_COMMAND_ICONS = {
  branch: 'branch', fetch: 'refresh', pull: 'download', push: 'upload',
} as const satisfies Record<SplitCommandKind, IconName>
export const REMEMBERED_RUN = { ran: 'ran', failed: 'failed', needsOptions: 'needsOptions' } as const
export type RememberedRun = typeof REMEMBERED_RUN[keyof typeof REMEMBERED_RUN]
export const REPOSITORY_DEFAULT_REMOTE = 'origin'
export const REPOSITORY_REMOTES_FAILURE_KIND = 'repository-remotes'
export const REPOSITORY_COMMAND_OPTIONS_TASK_IDENTITY = {
  read: 'repository-command-options-read',
  write: 'repository-command-options-write',
} as const

export const REPOSITORY_COMMAND_SHORTCUTS: readonly { readonly shortcut: KeyboardShortcut, readonly kind: RepositoryCommandKind }[] = [
  { shortcut: FETCH_SHORTCUT, kind: 'fetch' },
  { shortcut: PULL_SHORTCUT, kind: 'pull' },
  { shortcut: PUSH_SHORTCUT, kind: 'push' },
]
export const REPOSITORY_COMMAND_PANEL ={ width: 480, viewportMargin: 16, gap: 6, minimumHeight: 180 } as const
export const REPOSITORY_COMMAND_COPY = {
  commit: 'Commit', branch: 'Branch', fetch: 'Fetch', pull: 'Pull', push: 'Push', close: 'Close',
  localCommands: 'Local repository actions', networkCommands: 'Remote repository actions',
  workingAction: (action: string) => `${action} in progress…`,
  summary: 'Summary', description: 'Description', authorName: 'Author name', authorEmail: 'Author email',
  messageSuggestion: (type: string, scope: string | null) => `Suggested prefix: ${type}${scope ? `(${scope})` : ''}:`,
  applyMessageSuggestion: 'Use suggested prefix',
  messageInsightsUnavailable: 'Commit-message guidance is unavailable for this repository.',
  loadingMessageInsights: 'Inspecting commit-message conventions…',
  messageSubjectTooLong: (limit: number) => `Subject exceeds this repository’s ${limit}-character guideline.`,
  messageSubjectTooLongGeneric: 'Subject exceeds this repository’s length guideline.',
  messageExpectedConventional: 'This repository usually uses conventional commit subjects.',
  messageExpectedTicketPrefix: 'This repository usually starts subjects with a ticket key.',
  messageExpectedTicketSuffix: 'This repository usually ends subjects with a ticket key.',
  authorHint: 'Identity changes here apply only to this commit. Git configuration stays unchanged.',
  commitOptions: 'Commit options', editIdentity: 'Edit author for this commit',
  loadingIdentity: 'Loading Git identity…', identityFailed: 'Could not load Git identity.',
  identityMissing: 'Git user.name or user.email is missing. Enter an author for this commit.',
  identity: (name: string, email: string) => `Author: ${name} <${email}>`,
  stagedFiles: (count: number) => pluralize(count, 'staged file'), noStaged: 'Stage changes before committing.',
  amend: 'Amend the current commit', amendWarning: 'Replace HEAD with these staged changes, message and author. This rewrites the commit.',
  amendHeadChanged: 'The commit you chose to amend is no longer HEAD. Amend the new HEAD instead, or turn amend off to commit normally. Your message is kept.',
  amendHeadUnknown: 'The current commit is unknown, so amend has no target. Turn amend off to commit normally.',
  amendRetarget: 'Amend the current HEAD instead',
  createBranch: 'Create branch', deleteBranch: 'Delete branch', branchName: 'Branch name',
  startPoint: 'Start at commit or reference', chooseBranch: 'Choose a local branch',
  deleteWarning: 'Delete this local branch reference. The current branch and branches used by worktrees cannot be deleted.',
  confirmDelete: 'I want to delete this branch', createHint: 'Creates a reference; your current checkout stays active.',
  remote: 'Remote', loadingRemotes: 'Loading remotes…', noRemotes: 'No configured remotes.',
  repositoryUnavailable: 'Repository unavailable',
  prune: 'Prune deleted remote references', tags: 'Download tags',
  pushHint: 'Push the current local branch to the same branch name on this remote. Force push is disabled.',
  detached: 'Check out a local branch before pushing.', working: 'Working…',
  refreshFailed: 'The command succeeded, but refreshing repository state failed. Refresh before continuing.',
  invalid: 'The command returned invalid data.', invalidInput: 'Complete the required fields before continuing.',
  unavailable: 'The repository is busy or unavailable.',
  error: 'Repository operation failed.', retry: 'Retry',
  pullPolicy: 'Integration policy', choosePullPolicy: 'Choose how to integrate',
  fastForwardOnly: 'Fast-forward only', merge: 'Merge upstream changes', rebase: 'Rebase local commits',
  pullDetached: 'Check out a local branch before pulling.',
  pullHint: 'Fetch and integrate the current branch’s configured upstream.',
  rebaseHint: 'Replay local commits on the upstream. A conflict restores your original branch.',
  pullCurrent: 'Current branch', pullUpstream: 'Upstream reference', pullPrevious: 'Previous commit', pullTarget: 'Fetched commit',
  optionsOf: (action: string) => `${action} options`,
  loadingOptions: 'Loading command options…',
  optionsLoadFailed: 'Could not load the remembered command options.',
  optionsSaveFailed: 'Could not remember the command options.',
  cancelPull: 'Cancel pull', cancellingPull: 'Cancellation requested. Integration already started may finish.',
} as const

export const REPOSITORY_COMPLETION_COPY = {
  committed: (shortSha: string, branch: string | null) =>
    branch === null ? `Committed ${shortSha}` : `Committed ${shortSha} on ${branch}`,
  amended: (shortSha: string, branch: string | null) =>
    branch === null ? `Amended to ${shortSha}` : `Amended to ${shortSha} on ${branch}`,
  createdBranch: (name: string) => `Created branch ${name}`,
  deletedBranch: (name: string) => `Deleted branch ${name}`,
  fetched: (remote: string, detail: string) => `Fetched ${remote}: ${detail}`,
  pushed: (branch: string, remote: string, detail: string | null) =>
    detail === null ? `Pushed ${branch} to ${remote}` : `Pushed ${branch} to ${remote}: ${detail}`,
  noChanges: 'no changes',
  updatedRefs: (count: number) => pluralize(count, 'updated reference'),
  ahead: (count: number) => `${count} ahead`,
  behind: (count: number) => `${count} behind`,
  deltaSeparator: ', ',
} as const

export const PULL_STATUS_COPY = {
  upToDate: 'Already up to date.', fastForwarded: 'Pulled with a fast-forward.',
  merged: 'Pulled and merged upstream changes.', rebased: 'Pulled and rebased local commits.', paused: 'Pull stopped at conflicts.',
  refused: 'Pull could not integrate the upstream.', cancelled: 'Pull cancelled. Your branch was not changed.',
} as const satisfies Record<PullStatus, string>

export const PULL_REFUSAL_COPY = {
  missingUpstream: 'Configure an upstream for this branch before pulling.',
  detachedHead: 'Check out a local branch before pulling.',
  dirtyWorktree: 'Commit or preserve your local changes before pulling.',
  operationInProgress: 'Complete the current Git operation before pulling.',
  diverged: 'The histories have diverged. Choose Rebase local commits to integrate them.',
  headChanged: 'The current branch changed during fetch. Review it before retrying.',
  unrelatedHistories: 'The local branch and upstream do not share a history.',
} as const satisfies Record<PullRefusalReason, string>
