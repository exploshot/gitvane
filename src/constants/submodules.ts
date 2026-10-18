import type {
  JobCancellationReason,
  SubmoduleCheckout,
  SubmoduleDirty,
  SubmoduleDirtyUnknown,
  SubmoduleHead,
  SubmoduleIndexPin,
  SubmoduleIssueReason,
  SubmoduleOpenFailure,
  SubmodulePin,
  SubmodulePresence,
  SubmoduleRefusal,
  SubmoduleTruncation,
  SubmoduleUrlScheme,
} from '@/types/generated/bindings'

export const SUBMODULE_MESSAGE_IDENTITY = {
  kind: 'submodule-inspection',
  failureKey: (repository: string | null, operation: string, code: string) => `submodule:${repository}:${operation}:${code}`,
  failureSubject: (repository: string | null, operation: string, code: string) => JSON.stringify([repository, operation, code]),
  issueKey: (repository: string, path: string | null, reason: string) => `submodule-issue:${repository}:${path ?? ''}:${reason}`,
  issueSubject: (repository: string, path: string | null, reason: string) => `${repository}:issue:${path ?? ''}:${reason}`,
  presenceKey: (repository: string, path: string) => `submodule-presence:${repository}:${path}`,
  presenceSubject: (repository: string, path: string) => `${repository}:presence:${path}`,
  truncationKey: (repository: string) => `submodule-truncation:${repository}`,
  truncationSubject: (repository: string) => `${repository}:truncation`,
  checkoutKey: (repository: string, path: string, reason: string) => `submodule-checkout:${repository}:${path}:${reason}`,
  checkoutSubject: (repository: string, path: string, reason: string) => `${repository}:checkout:${path}:${reason}`,
  dirtyTruncatedKey: (repository: string, path: string) => `submodule-dirty-truncated:${repository}:${path}`,
  dirtyTruncatedSubject: (repository: string, path: string) => `${repository}:dirty-truncated:${path}`,
  addValidationKey: (namespace: string) => `subtree-add-validation:${namespace}`,
  pullValidationKey: (repository: string | null | undefined, prefix: string) => `subtree-pull-validation:${repository ?? ''}:${prefix}`,
  removalKey: (repository: string | null | undefined, path: string) => `submodule-remove-warning:${repository ?? ''}:${path}`,
} as const

export const SUBMODULE_COPY = {
  heading: 'Submodules',
  inspector: 'Submodule',
  idle: 'Open a repository to see its submodules.',
  loading: 'Loading submodules…',
  empty: 'No submodules declared or staged.',
  failed: 'The submodule request failed.',
  invalid: 'The application returned invalid submodule data.',
  retry: 'Retry',
  refresh: 'Refresh submodules',
  close: 'Close submodule inspector',
  select: (path: string) => `Inspect submodule: ${path}`,
  issueAt: (path: string, issue: string) => `${path} · ${issue}`,
  inspecting: 'Inspection only · active workspace unchanged',
  open: 'Open submodule',
  openUnavailable: 'This submodule has no readable checkout to open.',
  loadingInspection: 'Inspecting submodule…',
  noSelection: 'Select a submodule to inspect its checkout.',
  declaredAs: 'Declared name',
  undeclared: 'Not declared in .gitmodules',
  url: 'URL',
  urlAbsent: 'No URL declared',
  urlRedacted: 'Sanitized for display',
  headPin: 'HEAD pin',
  indexPin: 'Index pin',
  presence: 'Working tree',
  checkout: 'Checkout',
  childHead: 'Submodule HEAD',
  workdir: 'Checkout path',
  dirty: 'Local state',
  matchesHeadPin: 'Matches HEAD pin',
  matchesIndexPin: 'Matches index pin',
  unknownMatch: 'Unknown',
  matches: 'Yes',
  differs: 'No',
  conflictBase: 'Base',
  conflictOurs: 'Ours',
  conflictTheirs: 'Theirs',
  conflictStageAbsent: 'No stage recorded',
  issues: 'Reported problems',
  noIssues: 'No problems reported.',
  wholeRepositoryIssue: 'Repository-wide',
  repositoryIssues: 'Discovery problems',
  headPinHelp: 'The commit the parent HEAD records for this submodule.',
  indexPinHelp: 'The commit the parent index records for this submodule, staged for the next commit.',
  detachedHelp: 'The checkout is on a detached HEAD rather than on a branch.',
  truncated: 'The listing stopped at the discovery budget and is incomplete.',
  dirtyTruncated: 'Inspection is incomplete; these counts are a lower bound.',
  modified: (count: number) => `${count} modified`,
  staged: (count: number) => `${count} staged`,
  untracked: (count: number) => `${count} untracked`,
  copyOid: 'Copy full object id',
  copied: 'Copied',
  copyFailed: 'Could not copy the object id. Try again.',
  backToParent: (label: string) => `Back to ${label}`,
  initSubmodule: 'Init',
  syncUrlSubmodule: 'Sync URL',
  updateSubmodule: 'Update',
  removeSubmodule: 'Remove',
  actionPending: 'Working…',
  actionNoRepository: 'Open a repository first.',
  removeConfirmTitle: 'Remove submodule',
  removeConfirmBody: (path: string) => `This removes the local checkout and configuration entries for ${path}.`,
  removeConfirmWarning: 'This does not rewrite parent history and cannot be undone locally.',
  removeConfirmCancel: 'Cancel',
  removeConfirmConfirm: 'Remove submodule',
  subtreesHeading: 'Subtrees',
  subtreesLoading: 'Loading subtree history…',
  subtreesEmpty: 'No subtree history detected.',
  subtreesIncomplete: 'Subtree history is incomplete; older commits may be unscanned or have unreadable metadata.',
  subtreesIncompleteBadge: 'Incomplete history',
  subtreesSidebarEmpty: 'No subtrees',
  subtreeSplit: 'Split commit',
  subtreeLastSync: 'Last synced commit',
  subtreeNone: 'None recorded',
  subtreePullRemoteLabel: 'Remote URL',
  subtreePullRefLabel: 'Ref',
  subtreePullSquashLabel: 'Squash',
  subtreePull: 'Pull',
  addSubtreeHeading: 'Add subtree',
  addSubtreePrefixLabel: 'Prefix',
  addSubtreeRemoteLabel: 'Remote URL',
  addSubtreeRefLabel: 'Ref',
  addSubtreeSquashLabel: 'Squash',
  addSubtreeSubmit: 'Add subtree',
  addSubtreePrefixRequired: 'Enter a prefix.',
  addSubtreePrefixInvalid: 'The prefix cannot start with / or contain a .. component.',
  addSubtreeUrlRequired: 'Enter a remote URL.',
} as const

export const SUBMODULE_PRESENCE_LABELS = {
  missing: 'Missing from the working tree',
  empty: 'Not initialized (empty directory)',
  notARepository: 'Not initialized (no Git repository)',
  present: 'Present',
  refused: 'Refused',
} as const satisfies Record<SubmodulePresence['kind'], string>

export const SUBMODULE_REFUSAL_LABELS = {
  pathEscapesWorktree: 'The path leaves the repository working tree.',
  pathIsSymlink: 'The submodule path is a symbolic link.',
  pathIsNotDirectory: 'The submodule path is not a directory.',
  pathUnreadable: 'The submodule path could not be read.',
  gitdirIsSymlink: 'The submodule Git directory is a symbolic link.',
  gitdirEscapesRepository: 'The submodule Git directory lies outside this repository.',
  gitdirUnreadable: 'The submodule Git directory could not be read.',
  workdirNotOwnedByChild: 'The checkout does not belong to the submodule repository.',
} as const satisfies Record<SubmoduleRefusal, string>

export const SUBMODULE_HEAD_PIN_LABELS = {
  pinned: 'Pinned',
  absent: 'Not recorded in HEAD',
  notGitlink: 'Recorded in HEAD as a regular file, not a submodule',
  unborn: 'The repository has no commits yet',
  unavailable: 'Unavailable',
} as const satisfies Record<SubmodulePin['kind'], string>

export const SUBMODULE_INDEX_PIN_LABELS = {
  staged: 'Staged',
  absent: 'Not recorded in the index',
  notGitlink: 'Recorded in the index as a regular file, not a submodule',
  conflicted: 'Conflicted',
  unavailable: 'Unavailable',
} as const satisfies Record<SubmoduleIndexPin['kind'], string>

export const SUBMODULE_CHECKOUT_LABELS = {
  missing: 'No checkout on disk',
  notARepository: 'The directory is not a Git repository',
  refused: 'Refused',
  unreadable: 'Unreadable',
  available: 'Available',
} as const satisfies Record<SubmoduleCheckout['kind'], string>

export const SUBMODULE_OPEN_FAILURE_LABELS = {
  notAGitRepository: 'The directory is not a Git repository.',
  bare: 'The submodule repository is bare and has no working tree.',
  headUnreadable: 'The submodule HEAD could not be read.',
  indexUnreadable: 'The submodule index could not be read.',
} as const satisfies Record<SubmoduleOpenFailure, string>

export const SUBMODULE_HEAD_LABELS = {
  unborn: 'No commits yet',
  detached: 'Detached',
  branch: 'Branch',
} as const satisfies Record<SubmoduleHead['kind'], string>

export const SUBMODULE_DIRTY_LABELS = {
  clean: 'Clean',
  dirty: 'Local changes',
  unknown: 'Unknown',
} as const satisfies Record<SubmoduleDirty['kind'], string>

export const SUBMODULE_DIRTY_UNKNOWN_LABELS = {
  indexTooLarge: 'The submodule index is larger than the scan budget.',
  headTreeBudgetExhausted: 'The HEAD tree scan reached its budget.',
  worktreeBudgetExhausted: 'The working tree scan reached its budget.',
  timeBudgetExhausted: 'The scan reached its time budget.',
  contentFiltersUnsupported: 'Content filters are configured and are not evaluated here.',
  contentBudgetExhausted: 'The content comparison reached its budget.',
  fileTooLarge: 'A file is larger than the comparison budget.',
  ignoreBudgetExhausted: 'The ignore-rule evaluation reached its budget.',
  unsupportedIgnoreRules: 'Unsupported ignore rules; inspection is incomplete.',
  nestedChildOutOfScope: 'The submodule contains its own submodules, which are out of scope.',
  filemodeUnsupported: 'A file mode cannot be compared on this platform.',
  pathNotUtf8: 'A path in the submodule is not valid UTF-8.',
  pathRefused: 'A path in the submodule was refused by the safety checks.',
  scanFailed: 'The scan could not be completed.',
} as const satisfies Record<SubmoduleDirtyUnknown, string>

export const SUBMODULE_ISSUE_LABELS = {
  gitmodulesTooLarge: '.gitmodules is larger than the parse budget.',
  gitmodulesIsSymlink: '.gitmodules is a symbolic link and was not parsed.',
  gitmodulesUnreadable: '.gitmodules could not be read.',
  gitmodulesMalformed: '.gitmodules is malformed; parsing stopped.',
  pathRejected: 'A declared path was rejected by the safety checks.',
  pathTooDeep: 'A declared path is nested deeper than the supported limit.',
  pathTooLong: 'A declared path is longer than the supported limit.',
  duplicatePath: 'The path is declared more than once; the first declaration was kept.',
  nameRejected: 'A declared name was rejected by the safety checks.',
  urlRejected: 'The declared URL was rejected by the safety checks.',
  urlUnsupportedForm: 'The declared URL uses an unsupported form and is not displayed.',
  indexUnreadable: 'The index could not be read.',
  headUnreadable: 'HEAD could not be read.',
} as const satisfies Record<SubmoduleIssueReason, string>

export const SUBMODULE_TRUNCATION_LABELS = {
  entryBudgetExhausted: 'The submodule count reached the discovery budget.',
  metadataBudgetExhausted: 'The .gitmodules parse reached its budget.',
  headTreeBudgetExhausted: 'The HEAD tree read reached its budget.',
  indexBudgetExhausted: 'The index read reached its budget.',
} as const satisfies Record<SubmoduleTruncation, string>

export const SUBMODULE_URL_SCHEME_LABELS = {
  https: 'HTTPS',
  http: 'HTTP',
  ssh: 'SSH',
  git: 'Git',
  scpLike: 'SSH (scp-like)',
  file: 'Local path',
  relative: 'Relative',
} as const satisfies Record<SubmoduleUrlScheme, string>

export const SUBMODULE_LIST_JOB_PREFIX = 'submodules-list-'
export const SUBMODULE_INSPECT_JOB_PREFIX = 'submodules-inspect-'
export const SUBMODULE_MAX_ENTRIES = 256
export const SUBMODULE_MAX_ISSUES = 512
export const SUBMODULE_OID_PATTERN = /^[a-f0-9]{40}$/i
export const SUBMODULE_MAX_PATH_LENGTH = 1024
export const SUBMODULE_MAX_URL_LENGTH = 2048
export const SUBMODULE_MAX_NAME_LENGTH = 1024
export const SUBMODULE_MAX_BRANCH_LENGTH = 1024
export const SUBMODULE_CANCELLATION_REASON = 'requestedByUser' satisfies JobCancellationReason
export const SUBMODULE_OPENABLE_CHECKOUT = 'available' satisfies SubmoduleCheckout['kind']
// see NGG-193: git clone leaves a gitlink `empty`, never `missing`.
export const SUBMODULE_UNINITIALIZED_PRESENCE_KINDS: ReadonlySet<SubmodulePresence['kind']> = new Set([
  'missing', 'empty', 'notARepository',
] satisfies SubmodulePresence['kind'][])

export const SUBTREE_LIST_JOB_PREFIX = 'submodules-subtrees-'
export const SUBTREE_MAX_ENTRIES = 512
export const SUBTREE_MAX_PREFIX_LENGTH = 1024
export const SUBTREE_MAX_REMOTE_HINT_LENGTH = 2048
export const SUBTREE_DEFAULT_REF = 'HEAD'
export const SUBTREE_ADD_ACTION_KEY = 'subtree-add'
export const SUBTREE_PULL_ACTION_KEY_PREFIX = 'subtree-pull:'
