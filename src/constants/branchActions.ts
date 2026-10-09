import { HISTORY_PROMPT_COPY } from '@/constants/historyActions'
import { pluralize } from '@/utils/pluralize'

export const BRANCH_ACTION_PROMPT_KINDS = ['upstream', 'rename', 'reword', 'tag', 'annotatedTag', 'patch'] as const
export type BranchActionPromptKind = typeof BRANCH_ACTION_PROMPT_KINDS[number]

export interface BranchActionPrompt {
  kind: BranchActionPromptKind
  text: string
  annotation: string
}

export const BRANCH_ACTION_COPY = {
  unavailable: {
    noRemoteBranches: 'No remote-tracking branches are loaded. Fetch from the repository command bar first.',
    localBranchOnly: 'Select a local branch to set its upstream.',
    busy: 'Wait for the current branch action to finish.',
  },
  prompts: {
    upstream: {
      title: 'Set Upstream', field: 'Remote-tracking reference', annotationField: null,
      multiline: false, submit: 'Set Upstream',
    },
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
  chooseUpstream: 'Choose a remote-tracking reference',
  invalidUpstream: 'The selected remote-tracking reference is no longer available.',
  upstreamConfirmation: (branch: string, target: string) => `Set ${branch} to track ${target}?`,
  upstreamSet: (branch: string, target: string) => `${branch} now tracks ${target}.`,
  renamed: (name: string) => `The branch is now ${name}.`,
  removeLinkedBranch: 'Delete branch and linked worktree',
  deleteLocalBranchSucceeded: (branch: string) => `Deleted local branch ${branch}.`,
  deleteLocalBranchChanged: 'The branch changed since the confirmation opened. Open the menu again.',
  removeLinkedBranchTitle: 'Delete branch and linked worktree?',
  removeLinkedBranchBody: (branch: string, path: string) => `Delete ${branch} and its linked worktree at ${path}?`,
  removeLinkedBranchConfirm: 'Delete branch and worktree',
  removeLinkedBranchUnavailable: 'This branch cannot be safely removed from its linked worktree.',
  removeLinkedBranchSucceeded: (branch: string) => `Deleted ${branch} and its linked worktree.`,
  restoreBranch: 'Undo branch deletion',
  restoreBranchSucceeded: (branch: string) => `Restored ${branch}. The worktree remains removed.`,
  patchApplied: (count: number) => `${pluralize(count, 'path')} applied`,
  patchConflicted: (count: number) => `${pluralize(count, 'path')} conflicted`,
  patchSkipped: (count: number) => `${pluralize(count, 'path')} skipped`,
} as const

type PromptCopyKey = keyof typeof BRANCH_ACTION_COPY.prompts
type PromptCopyDrift = Exclude<BranchActionPromptKind, PromptCopyKey> | Exclude<PromptCopyKey, BranchActionPromptKind>
const promptCopyIsExhaustive: PromptCopyDrift extends never ? true : never = true
void promptCopyIsExhaustive
