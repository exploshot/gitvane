import type { PullRefusalReason, PullStatus } from '@/types/generated/bindings'

export const REPOSITORY_COMMAND_LOCK = 'repository-command'
export const SIGNATURE_MILLISECONDS_PER_SECOND = 1000
export const REPOSITORY_COMMAND_COPY = {
  commit: 'Commit', branch: 'Branch', fetch: 'Fetch', pull: 'Pull', push: 'Push', close: 'Close',
  summary: 'Summary', description: 'Description', authorName: 'Author name', authorEmail: 'Author email',
  authorHint: 'Identity changes here apply only to this commit. Git configuration stays unchanged.',
  commitOptions: 'Commit options', editIdentity: 'Edit author for this commit',
  loadingIdentity: 'Loading Git identity…', identityFailed: 'Could not load Git identity.',
  identityMissing: 'Git user.name or user.email is missing. Enter an author for this commit.',
  identity: (name: string, email: string) => `Author: ${name} <${email}>`,
  staged: 'staged files', noStaged: 'Stage changes before committing.',
  amend: 'Amend the current commit', amendWarning: 'Replace HEAD with these staged changes, message and author. This rewrites the commit.',
  amendHeadChanged: 'The commit you chose to amend is no longer HEAD. Amend the new HEAD instead, or turn amend off to commit normally. Your message is kept.',
  amendHeadUnknown: 'The current commit is unknown, so amend has no target. Turn amend off to commit normally.',
  amendRetarget: 'Amend the current HEAD instead',
  createBranch: 'Create branch', deleteBranch: 'Delete branch', branchName: 'Branch name',
  startPoint: 'Start at commit or reference', chooseBranch: 'Choose a local branch',
  deleteWarning: 'Delete this local branch reference. The current branch and branches used by worktrees cannot be deleted.',
  confirmDelete: 'I want to delete this branch', createHint: 'Creates a reference; your current checkout stays active.',
  remote: 'Remote', loadingRemotes: 'Loading remotes…', noRemotes: 'No configured remotes.',
  prune: 'Prune deleted remote references', tags: 'Download tags',
  pushHint: 'Push the current local branch to the same branch name on this remote. Force push is disabled.',
  detached: 'Check out a local branch before pushing.', working: 'Working…',
  refreshFailed: 'Operation completed, but refreshing repository state failed. Refresh before continuing.',
  invalid: 'The command returned invalid data.', invalidInput: 'Complete the required fields before continuing.',
  unavailable: 'The repository is busy or unavailable.', completed: 'Operation completed.',
  error: 'Repository operation failed.', retry: 'Retry',
  pullPolicy: 'Integration policy', choosePullPolicy: 'Choose how to integrate',
  fastForwardOnly: 'Fast-forward only', rebase: 'Rebase local commits',
  pullDetached: 'Check out a local branch before pulling.',
  pullHint: 'Fetch and integrate the current branch’s configured upstream.',
  rebaseHint: 'Replay local commits on the upstream. Conflicts pause in a retained recovery session.',
  pullCurrent: 'Current branch', pullUpstream: 'Upstream reference', pullPrevious: 'Previous commit', pullTarget: 'Fetched commit',
  pullRecovery: 'Open Rebase to inspect the retained session and resolve conflicts, continue, or abort.',
  cancelPull: 'Cancel pull', cancellingPull: 'Cancellation requested. Integration already started may finish.',
} as const

export const PULL_STATUS_COPY = {
  upToDate: 'Already up to date.', fastForwarded: 'Pulled with a fast-forward.',
  rebased: 'Pulled and rebased local commits.', paused: 'Pull paused for conflict resolution.',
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
