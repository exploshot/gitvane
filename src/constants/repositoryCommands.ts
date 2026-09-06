export const REPOSITORY_COMMAND_LOCK = 'repository-command'
export const SIGNATURE_MILLISECONDS_PER_SECOND = 1000
export const REPOSITORY_COMMAND_COPY = {
  commit: 'Commit', branch: 'Branch', fetch: 'Fetch', push: 'Push', close: 'Close',
  message: 'Commit message', authorName: 'Author name', authorEmail: 'Author email',
  authorHint: 'Enter the author identity to record on this commit.',
  staged: 'staged files', noStaged: 'Stage changes before committing.',
  amend: 'Amend the current commit', amendWarning: 'Replace HEAD with these staged changes, message and author. This rewrites the commit.',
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
} as const
