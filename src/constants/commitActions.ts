import { HISTORY_PROMPT_COPY, RESET_ACTION_IDS } from '@/constants/historyActions'

export const COMMIT_ACTION_IDS = {
  select: 'select',
  copySha: 'copy-sha',
  createBranch: 'create-branch',
  resetSoft: RESET_ACTION_IDS.soft,
  resetMixed: RESET_ACTION_IDS.mixed,
  resetHard: RESET_ACTION_IDS.hard,
  editMessage: 'edit-message',
  revert: 'revert',
  drop: 'drop',
  moveDown: 'move-down',
  compare: 'compare',
  pin: 'pin',
  tag: 'tag',
  annotatedTag: 'annotated-tag',
} as const

export const EMITTED_COMMIT_ACTIONS = [
  COMMIT_ACTION_IDS.createBranch,
  COMMIT_ACTION_IDS.resetSoft,
  COMMIT_ACTION_IDS.resetMixed,
  COMMIT_ACTION_IDS.resetHard,
  COMMIT_ACTION_IDS.editMessage,
  COMMIT_ACTION_IDS.revert,
  COMMIT_ACTION_IDS.drop,
  COMMIT_ACTION_IDS.moveDown,
  COMMIT_ACTION_IDS.compare,
  COMMIT_ACTION_IDS.pin,
  COMMIT_ACTION_IDS.tag,
  COMMIT_ACTION_IDS.annotatedTag,
] as const

export type EmittedCommitAction = typeof EMITTED_COMMIT_ACTIONS[number]

export function isEmittedCommitAction(value: string): value is EmittedCommitAction {
  return (EMITTED_COMMIT_ACTIONS as readonly string[]).includes(value)
}

export interface CommitActionRequest {
  repositoryKey: string | null
  contextKey: string | null
  sha: string
  fullName: string | null
  action: EmittedCommitAction
}

export const COMMIT_PROMPT_KINDS = ['branch', 'reword', 'tag', 'annotatedTag'] as const
export type CommitPromptKind = typeof COMMIT_PROMPT_KINDS[number]

export const COMMIT_MESSAGE_SEPARATOR = '\n\n'

export const COMMIT_PROMPT_BY_ACTION = {
  [COMMIT_ACTION_IDS.createBranch]: 'branch',
  [COMMIT_ACTION_IDS.editMessage]: 'reword',
  [COMMIT_ACTION_IDS.tag]: 'tag',
  [COMMIT_ACTION_IDS.annotatedTag]: 'annotatedTag',
} as const satisfies Record<string, CommitPromptKind>

export interface CommitActionPrompt {
  kind: CommitPromptKind
  sha: string
  text: string
  annotation: string
}

export const COMMIT_ACTION_COPY = {
  prompts: {
    branch: { title: 'Create branch here', field: 'Branch name', annotationField: null, multiline: false, submit: 'Create branch' },
    reword: HISTORY_PROMPT_COPY.reword,
    tag: HISTORY_PROMPT_COPY.tag,
    annotatedTag: HISTORY_PROMPT_COPY.annotatedTag,
  },
  refusals: {
    busy: 'Wait for the current commit action to finish.',
    unsupportedOperation: 'This confirmation does not belong to a commit action.',
    pinWithoutRef: 'This row carries no ref to pin.',
  },
  outcomes: {
    branchCreated: (name: string) => `Created branch ${name}.`,
  },
  failed: 'The commit action failed.',
  outcomeTitle: 'Commit action',
} as const

type PromptCopyKey = keyof typeof COMMIT_ACTION_COPY.prompts
type PromptCopyDrift = Exclude<CommitPromptKind, PromptCopyKey> | Exclude<PromptCopyKey, CommitPromptKind>
const promptCopyIsExhaustive: PromptCopyDrift extends never ? true : never = true
void promptCopyIsExhaustive
