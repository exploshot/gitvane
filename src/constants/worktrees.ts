export const WORKTREE_COPY = {
  heading: 'Worktrees',
  idle: 'Open a repository to manage its worktrees.',
  repositoryLoading: 'Loading repository…',
  repositoryUnavailable: 'This repository is unavailable. Reopen it to manage its worktrees.',
  loading: 'Loading worktrees…',
  empty: 'No worktrees.',
  refresh: 'Refresh',
  add: 'Create worktree',
  name: 'Name',
  path: 'Path relative to the repository parent, or an absolute path',
  branch: 'Branch name',
  required: 'Name, worktree path and branch name are required.',
  current: 'Current',
  locked: 'Locked',
  prunable: 'Prunable',
  detached: 'No branch',
  unborn: 'No HEAD commit',
  remove: 'Remove',
  removeRegistration: 'Remove registration',
  open: 'Open worktree',
  prune: 'Prune worktrees',
  attentionSeparator: '; ',
  pruneAttention: (paths: string[]) => `Worktree staging requires attention: ${paths.join(', ')}`,
  stagedPathAttention: (path: string, reason: string | null) => reason === null ? path : `${path} (${reason})`,
  stagedPathReasons: {
    stagedTreeDepth: 'the staged tree is nested too deeply to delete safely',
  },
  cleanupAttention: (path: string, detail: string | null, command: string) =>
    `Merge cleanup requires attention: ${path}. ${detail ?? ''} Recovery command: ${command}`,
  confirmRemove: 'Remove this worktree and its directory?',
  confirmRemoveRegistration: 'Remove this worktree registration? Its directory will not be changed.',
  confirmPrune: 'Prune stale worktree registrations in this repository?',
  pruneScope: 'Pruning applies to all stale registrations in the repository. Currently eligible paths:',
  confirm: 'Confirm',
  cancel: 'Cancel',
  unavailable: 'Worktree status unavailable.',
  permissionDenied: 'Worktree unavailable: permission denied when reading its checkout or Git metadata.',
  noRepository: 'Open a repository first.',
  invalid: 'The worktree response is invalid.',
  missing: 'The worktree is no longer available. Refresh the list.',
  remoteMissing: 'This remote checkout is not granted in the current connection.',
  protected: 'The current or locked worktree cannot be removed.',
  stale: 'The worktree selection changed. Review it again.',
  failed: 'The worktree request failed.',
  unlock: 'Unlock this worktree',
  noBranch: 'This worktree has no branch to delete.',
  lockedNotice: (path: string) => `${path} is locked.`,
  unlockedNotice: (path: string) => `${path} is unlocked.`,
  removedWithBranch: (path: string, branch: string) => `${path} was removed and ${branch} deleted.`,
  branchSurvives: (path: string, branch: string) => `${path} was removed, but ${branch} still exists. Delete the branch separately.`,
  unsupportedOperation: 'This confirmation does not belong to a worktree action.',
  dismiss: 'Dismiss',
  compareWip: 'Compare WIP with ref',
  compareHeading: 'Compare worktree WIP',
  compareTarget: 'Target branch, tag, or SHA',
  compareFile: 'Changed file',
  compareLoad: 'Compare',
  compareEmpty: 'No WIP changes since the common ancestor.',
  compareLoading: 'Loading comparison…',
  compareClose: 'Close comparison',
} as const

export const WORKTREE_INSPECTION_MESSAGE_IDENTITY = {
  kind: 'worktree-inspection',
  subject: (repository: string | null, path: string, code: string) => JSON.stringify([repository, path, code]),
  key: (subject: string) => `worktree-inspection:${subject}`,
} as const

export const WORKTREE_UNAVAILABLE_REASON_COPY = {
  permissionDenied: WORKTREE_COPY.permissionDenied,
  missing: 'Worktree unavailable: its directory is missing.',
  invalidRepository: 'Worktree unavailable: its Git metadata is invalid.',
} as const

export const WORKTREE_TEMPLATE_REPO = '{repo}'
export const WORKTREE_TEMPLATE_BRANCH = '{branch}'
export const WORKTREE_PATH_SEPARATOR = '/'
export const WORKTREE_BRANCH_PATH_SEPARATOR = /[\\/]/g
