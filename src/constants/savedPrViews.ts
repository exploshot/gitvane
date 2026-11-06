import type { PrQueryState } from '@/types/generated/bindings'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'

// see NGG-237
export const SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS = 200
export const SAVED_PR_VIEW_COUNT_BUDGET = 24
export const SAVED_PR_VIEW_RAW_QUERY_MAX_CHARS = 16_384
export const SAVED_PR_VIEW_CLAUSE_TEXT_MAX_CHARS = 256
export const REPOSITORY_PROVIDER_LEASE_RETRY_MS = 500
export const REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS = 5_000
export const REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER = 2
export const REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT = 10
export const REPOSITORY_PROVIDER_LEASE_BUSY_CODE = TRANSIENT_ERROR_CODE.providerLeaseBusy

export type SavedPrViewClauseField =
  | 'state'
  | 'author'
  | 'label'
  | 'titleContains'
  | 'repoPattern'
  | 'repositories'
  | 'headOidEquals'
  | 'assignee'
  | 'reviewRequested'
  | 'ciStatus'
  | 'hasConflict'
  | 'isStacked'
  | 'stackedOnMyBranches'

export const SAVED_PR_VIEW_CLAUSE_FIELDS: readonly { id: SavedPrViewClauseField; label: string }[] = [
  { id: 'state', label: 'State' },
  { id: 'author', label: 'Author' },
  { id: 'label', label: 'Label' },
  { id: 'titleContains', label: 'Title contains' },
  { id: 'repoPattern', label: 'Repository name contains' },
  { id: 'repositories', label: 'Repository' },
  { id: 'headOidEquals', label: 'Head commit' },
  { id: 'assignee', label: 'Assignee' },
  { id: 'reviewRequested', label: 'Review requested' },
  { id: 'ciStatus', label: 'CI status' },
  { id: 'hasConflict', label: 'Has conflict' },
  { id: 'isStacked', label: 'Is stacked' },
  { id: 'stackedOnMyBranches', label: 'Stacked on my branches' },
] as const

export const SAVED_PR_VIEW_STATE_OPTIONS: readonly { id: PrQueryState; label: string }[] = [
  { id: 'open', label: 'Open' },
  { id: 'merged', label: 'Merged' },
  { id: 'closed', label: 'Closed' },
  { id: 'locked', label: 'Locked' },
] as const

export const SAVED_PR_VIEW_REPOSITORY_FIELD = 'repositories' satisfies SavedPrViewClauseField
export const SAVED_PR_VIEW_DEFAULT_CLAUSE_FIELD: SavedPrViewClauseField = 'state'
export const SAVED_PR_VIEW_DEFAULT_STATE: PrQueryState = 'open'

export interface SavedPrViewRepositoryOption { id: string; label: string }

export const SAVED_PR_VIEW_BOOLEAN_OPTIONS = [
  { id: 'true', label: 'Yes' },
  { id: 'false', label: 'No' },
] as const
export const SAVED_PR_VIEW_DEFAULT_BOOLEAN = 'true'

// see NGG-324: the wire names an unsupported predicate by its stored key; an
// unknown key is rendered generically rather than echoed into the UI.
export const SAVED_PR_VIEW_PREDICATE_COPY: Readonly<
  Record<'assignee' | 'ci_status' | 'has_conflict' | 'is_stacked', string>
> = {
  assignee: 'assignee',
  ci_status: 'CI status',
  has_conflict: 'conflict',
  is_stacked: 'stacked branches',
}

export const SAVED_PR_VIEW_COPY = {
  heading: 'PR views',
  listLabel: 'Saved pull request views',
  empty: 'No PR views yet.',
  noAccount: 'PR views need a provider account. None is selected for this workspace yet.',
  accountFailed: 'Repository provider lookup failed',
  accountPending: 'Waiting for repository worktree',
  retryAccount: 'Retry provider lookup',
  accountUnresolved: (message: string) => `PR views need a provider account. ${message}`,
  create: 'New view',
  createTitle: 'New PR view',
  editTitle: 'Edit PR view',
  edit: 'Edit',
  remove: 'Delete',
  removeConfirm: 'Delete this view?',
  removeConfirmYes: 'Yes, delete it',
  removeConfirmCancel: 'Cancel',
  moveUp: 'Move up',
  moveDown: 'Move down',
  reorderHint: 'Alt with the arrow keys reorders the focused view.',
  invalidFilter: 'invalid filter — edit to fix',
  invalidFilterDetail: (predicate: string) => `Invalid ${predicate} condition. Edit to fix.`,
  invalidClause: 'Invalid condition — remove or replace it.',
  undecodable: 'This filter could not be read. Edit to fix.',
  unknownPredicate: 'an unsupported condition',
  truncated: (limit: number) => `Only the first ${limit} views are shown. Reordering is off until the rest fit.`,
  countsTruncated: (budget: number) => `Match counts are shown for the first ${budget} views.`,
  matches: (matched: number) => `${matched} matching`,
  matchesTruncated: (limit: number) => `${limit}+ matching`,
  nameLabel: 'View name',
  namePlaceholder: 'My review queue',
  conditionsLabel: 'Conditions',
  allConditions: 'Match all conditions',
  anyCondition: 'Match any condition',
  negateCondition: 'Exclude matches',
  rawQueryLabel: 'Query JSON',
  rawQueryHelp: 'Edit the complete saved view query.',
  addCondition: 'Add condition',
  removeCondition: 'Remove condition',
  conditionFieldLabel: 'Condition field',
  conditionValueLabel: 'Condition value',
  conditionStateLabel: 'Pull request state',
  conditionValuePlaceholder: 'Value',
  conditionRepositoriesLabel: 'Repositories',
  noKnownRepositories: 'No repositories are known yet. Refresh the inbox to load them.',
  save: 'Save view',
  cancel: 'Cancel',
  previewPending: 'Counting matches…',
  previewFailed: 'Could not count matches.',
  previewEmpty: 'Add a condition to count matches.',
  operationFailed: 'The PR view operation failed.',
  authenticationFailed: 'Sign in again to use PR views.',
} as const

export const SAVED_PR_VIEW_OPERATOR_OPTIONS = [
  { value: 'and', label: SAVED_PR_VIEW_COPY.allConditions },
  { value: 'or', label: SAVED_PR_VIEW_COPY.anyCondition },
] as const
