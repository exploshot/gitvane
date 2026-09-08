import { shortOid } from '@/constants/destructiveConfirmation'
import { MILLISECONDS_PER_SECOND } from '@/constants/repositoryView'
import type { CommitMoveDirection, RebaseExecution, ResetMode, Signature } from '@/types/generated/bindings'

export const FIRST_MAINLINE_PARENT_INDEX = 1
export const ROOT_COMMIT_PARENT_COUNT = 0
export const MOVE_COMMIT_DOWN_DIRECTION: CommitMoveDirection = 'older'

export const RESET_ACTION_IDS = {
  soft: 'reset-soft',
  mixed: 'reset-mixed',
  hard: 'reset-hard',
} as const

export const RESET_MODE_BY_ACTION = {
  [RESET_ACTION_IDS.soft]: 'soft',
  [RESET_ACTION_IDS.mixed]: 'mixed',
  [RESET_ACTION_IDS.hard]: 'hard',
} as const satisfies Record<string, ResetMode>

export type ResetActionId = keyof typeof RESET_MODE_BY_ACTION

export const CONFIRMED_RESET_MODE: ResetMode = RESET_MODE_BY_ACTION[RESET_ACTION_IDS.hard]

export const DIRECT_RESET_MODES = [
  RESET_MODE_BY_ACTION[RESET_ACTION_IDS.soft],
  RESET_MODE_BY_ACTION[RESET_ACTION_IDS.mixed],
] as const satisfies readonly ResetMode[]
export type DirectResetMode = typeof DIRECT_RESET_MODES[number]

export interface HistoryPromptCopy {
  title: string
  field: string
  annotationField: string | null
  multiline: boolean
  submit: string
}

export const HISTORY_PROMPT_COPY = {
  reword: {
    title: 'Edit commit message', field: 'Commit message', annotationField: null,
    multiline: true, submit: 'Save commit message',
  },
  tag: {
    title: 'Create tag here', field: 'Tag name', annotationField: null,
    multiline: false, submit: 'Create tag',
  },
  annotatedTag: {
    title: 'Create annotated tag here', field: 'Tag name', annotationField: 'Tag message',
    multiline: false, submit: 'Create annotated tag',
  },
} as const satisfies Record<string, HistoryPromptCopy>

export const HISTORY_ACTION_COPY = {
  refusals: {
    noRepository: 'Open a repository before running this action.',
    detachedHead: 'Check out a branch before resetting it.',
    commitNotLoaded: 'This commit is outside the loaded graph, so its parents are unknown.',
    incompleteInput: 'Fill in every field before continuing.',
    identityUnavailable: 'No commit identity is configured, so an annotated tag cannot be signed.',
  },
  outcomes: {
    reset: 'The current branch was reset to this commit.',
    reverted: 'A revert commit was created.',
    dropped: 'The commit was dropped from the branch history.',
    moved: 'The commit was moved down.',
    reworded: 'The commit message was rewritten.',
    tagCreated: (name: string) => `Created tag ${name}.`,
    historyEditPaused: (oid: string) => `The history edit paused at ${oid}. Resolve the conflict before continuing.`,
  },
  cancel: 'Cancel',
  close: 'Close',
} as const

export function taggerSignature(identity: { name: string, email: string }, now: Date): Signature {
  return {
    name: identity.name,
    email: identity.email,
    timestamp: Math.floor(now.getTime() / MILLISECONDS_PER_SECOND),
    offsetMinutes: -now.getTimezoneOffset(),
  }
}

export function historyEditSummary(completed: string): (execution: RebaseExecution) => string {
  return execution => execution.pause === null ? completed : HISTORY_ACTION_COPY.outcomes.historyEditPaused(shortOid(execution.pause.editCommitOid))
}
