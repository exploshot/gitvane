import { HISTORY_PROMPT_COPY } from '@/constants/historyActions'

export const BRANCH_ACTION_PROMPT_KINDS = ['rename', 'reword', 'tag', 'annotatedTag', 'patch'] as const
export type BranchActionPromptKind = typeof BRANCH_ACTION_PROMPT_KINDS[number]

export interface BranchActionPrompt {
  kind: BranchActionPromptKind
  text: string
  annotation: string
}

function plural(count: number, singular: string, many: string): string {
  return `${count} ${count === 1 ? singular : many}`
}

export const BRANCH_ACTION_COPY = {
  unavailable: {
    busy: 'Wait for the current branch action to finish.',
  },
  prompts: {
    rename: {
      title: 'Rename branch', field: 'New branch name', annotationField: null,
      multiline: false, submit: 'Rename branch',
    },
    reword: HISTORY_PROMPT_COPY.reword,
    tag: HISTORY_PROMPT_COPY.tag,
    annotatedTag: HISTORY_PROMPT_COPY.annotatedTag,
    patch: {
      title: 'Apply patch', field: 'Patch text', annotationField: null,
      multiline: true, submit: 'Apply patch',
    },
  },
  outcomeTitle: 'Branch action',
  summarySeparator: ', ',
  invalidOutcome: 'The engine returned a response this view cannot read.',
  failed: 'The branch action failed.',
  refreshFailed: 'The action reached the engine but the repository view could not be refreshed.',
  unsupportedOperation: 'This confirmation does not belong to a branch action.',
  renamed: (name: string) => `The branch is now ${name}.`,
  historyEditPaused: (oid: string) => `The history edit paused at ${oid}. Resolve the conflict before continuing.`,
  patchApplied: (count: number) => `${plural(count, 'path', 'paths')} applied`,
  patchConflicted: (count: number) => `${plural(count, 'path', 'paths')} conflicted`,
  patchSkipped: (count: number) => `${plural(count, 'path', 'paths')} skipped`,
} as const

type PromptCopyKey = keyof typeof BRANCH_ACTION_COPY.prompts
type PromptCopyDrift = Exclude<BranchActionPromptKind, PromptCopyKey> | Exclude<PromptCopyKey, BranchActionPromptKind>
const promptCopyIsExhaustive: PromptCopyDrift extends never ? true : never = true
void promptCopyIsExhaustive
