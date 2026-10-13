import type { StatusTone } from '@/constants/shell'
import type { ConflictResolutionChoice } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const CONFLICT_CASES = ['bothModified', 'addAdd', 'modifyDelete', 'deleteModify'] as const
export type ConflictCase = typeof CONFLICT_CASES[number]

export const CONFLICT_SIDES = ['ancestor', 'ours', 'theirs'] as const
export type ConflictSide = typeof CONFLICT_SIDES[number]

export const CONFLICT_CHOICE_KINDS = ['ours', 'theirs', 'merged'] as const satisfies readonly ConflictResolutionChoice['kind'][]
export type ConflictChoiceKind = typeof CONFLICT_CHOICE_KINDS[number]
export type ConflictHunkProvenance = 'ours' | 'theirs' | 'manual' | 'unresolved'

export const NUL_BYTE = 0
export const TEXT_ENCODING = 'utf-8'
export const LINE_BREAK = '\n'
export const FIRST_HUNK_INDEX = 0
export const HUNK_STEP = 1
export const HUNK_LABEL_OFFSET = 1
export const FIRST_LINE_NUMBER = 1
export const EMPTY_COUNT = 0
export const PROGRESS_MIN = 0
export const PROGRESS_MAX = 100
export const CONFLICT_WORD_TOKENS = /\s+|[\p{L}\p{N}_]+|[^\s\p{L}\p{N}_]/gu
export const CONFLICT_WORD_DIFF_TOKEN_BUDGET = 512
export const CONFLICT_WORD_DIFF_DISTANCE_LIMIT = 64
export const CONFLICT_HUNK_WORD_DIFF_WORK_BUDGET = 65_536
export const CONFLICT_LINE_PAIR_CELL_BUDGET = 4096
export const CONFLICT_LINE_PAIR_WORD_LIMIT = 32
export const CONFLICT_LINE_WORDS = /[\p{L}\p{N}_]+/gu

const CONFLICT_PROVENANCE_LABELS = {
  ancestor: 'Base',
  common: 'Common',
  ours: 'Ours',
  theirs: 'Theirs',
  manual: 'Edited',
  unresolved: 'Unresolved hunk',
} as const

export const CONFLICT_COPY = {
  heading: 'Resolve conflicts',
  progress: 'Resolution progress',
  files: 'Conflicted files',
  idle: 'Open a repository to resolve its merge conflicts.',
  loading: 'Loading merge conflicts…',
  errorHeading: 'Unable to load merge conflicts',
  empty: 'No merge conflicts in this repository.',
  readyRebase: 'All conflicts resolved. Continue rebase to finish.',
  readyMerge: 'All conflicts resolved. Complete merge to finish.',
  invalid: 'The merge conflict response is invalid.',
  noRepository: 'Open a repository before resolving conflicts.',
  unknownPath: 'That conflicted path is no longer in the merge. Reload the conflicts.',
  incomplete: 'Every conflicted file needs a resolution before the merge can be applied.',
  binaryMerge: 'A binary conflict has no mergeable text. Choose a side instead.',
  submitFailed: 'Applying the resolutions failed. Your merged edits are kept.',
  loadFailed: 'The merge conflict request failed.',
  retryLoad: 'Retry loading conflicts',
  merging: (theirs: string, ours: string) => `merging ${theirs} into ${ours}`,
  mergingInto: (ours: string) => `merging into ${ours}`,
  sideWithBranch: (side: string, branch: string) => `${side}: ${branch}`,
  rebasing: (source: string, target: string) => `rebasing ${source} onto ${target}`,
  resolvedOf: (resolved: number, total: number) => `${resolved} of ${pluralize(total, 'file')} resolved`,
  remaining: (count: number) => `${pluralize(count, 'conflict')} remaining`,
  hunkPosition: (index: number, total: number) => `Hunk ${index} of ${total}`,
  hunkState: (index: number, provenance: ConflictHunkProvenance) => `Hunk ${index}: ${CONFLICT_PROVENANCE_LABELS[provenance]}`,
  hunkSummary: (count: number, states: string[]) => `${pluralize(count, 'unresolved hunk')}.${states.length === EMPTY_COUNT ? '' : ` ${states.join('. ')}.`}`,
  hunkTarget: (direction: string, index: number, total: number, provenance: ConflictHunkProvenance) =>
    `${direction}: hunk ${index} of ${total}, ${CONFLICT_PROVENANCE_LABELS[provenance]}, ${provenance === 'unresolved' ? 'unresolved' : 'resolved'}`,
  wholeFile: 'Whole file',
  noSelection: 'Select a conflicted file.',
  previousHunk: 'Prev hunk',
  nextHunk: 'Next hunk',
  showAncestor: 'Show base',
  hideAncestor: 'Hide base',
  submit: 'Apply resolutions',
  submitting: 'Applying resolutions…',
  resolved: 'Resolved',
  unresolved: 'Unresolved',
  editable: 'editable',
  resultLabel: 'Result',
  resultEditorLabel: 'Result editor. Line markers: C common, O ours, T theirs, M edited, ! unresolved.',
  resultUnavailable: 'The merged result is unavailable for this conflict. Choose a side instead.',
  lineNumber: 'Line',
  provenance: CONFLICT_PROVENANCE_LABELS,
  markers: {
    ancestor: 'B',
    common: 'C',
    ours: 'O',
    theirs: 'T',
    manual: 'M',
    unresolved: '!',
  },
  ancestorPresent: 'Common ancestor available',
  hunkCount: (count: number) => `${count}`,
  sides: {
    ancestor: 'Base (ancestor)',
    ours: 'Current (ours)',
    theirs: 'Incoming (theirs)',
  } satisfies Record<ConflictSide, string>,
  absent: {
    ancestor: 'No common ancestor — this file was added on both sides.',
    ours: 'Deleted on this side.',
    theirs: 'Deleted on the incoming side.',
  } satisfies Record<ConflictSide, string>,
  binaryPane: 'Binary content — not shown as text.',
  choices: {
    ours: 'Accept ours',
    theirs: 'Accept theirs',
    merged: 'Use merged result',
  } satisfies Record<ConflictChoiceKind, string>,
  cases: {
    bothModified: 'Both modified',
    addAdd: 'Added on both sides',
    modifyDelete: 'Modified here, deleted incoming',
    deleteModify: 'Deleted here, modified incoming',
  } satisfies Record<ConflictCase, string>,
  caseDetails: {
    bothModified: 'Both sides changed this file after the common ancestor.',
    addAdd: 'There is no common ancestor. Each side added this file independently.',
    modifyDelete: 'The incoming side deleted this file while this side kept changing it.',
    deleteModify: 'This side deleted this file while the incoming side kept changing it.',
  } satisfies Record<ConflictCase, string>,
} as const

export const CONFLICT_CASE_TONES = {
  bothModified: 'neutral',
  addAdd: 'neutral',
  modifyDelete: 'danger',
  deleteModify: 'danger',
} as const satisfies Record<ConflictCase, StatusTone>

export const CONFLICT_SIDE_TONES = {
  ancestor: {
    header: 'bg-elev text-tx2',
    accent: 'bg-elev2 text-tx2',
    line: 'bg-elev text-tx',
    marker: 'border-bd2 text-tx2',
  },
  ours: {
    header: 'bg-ours-bg text-conflict-ours',
    accent: 'bg-ours-bg text-conflict-ours',
    line: 'bg-ours-bg text-tx',
    emphasis: 'bg-ours-bg font-semibold underline decoration-blue',
    marker: 'border-blue text-tx',
  },
  theirs: {
    header: 'bg-theirs-bg text-diff-addition',
    accent: 'bg-theirs-bg text-diff-addition',
    line: 'bg-theirs-bg text-tx',
    emphasis: 'bg-theirs-bg font-semibold underline decoration-green',
    marker: 'border-green text-tx',
  },
} as const satisfies Record<ConflictSide, { header: string; accent: string; line: string; marker: string; emphasis?: string }>

export const CONFLICT_RESULT_TONES = {
  common: CONFLICT_SIDE_TONES.ancestor,
  ours: CONFLICT_SIDE_TONES.ours,
  theirs: CONFLICT_SIDE_TONES.theirs,
  manual: { line: 'bg-acbg text-tx', marker: 'border-ac text-tx' },
  unresolved: { line: 'bg-diff-hunk-bg text-tx', marker: 'border-diff-hunk text-tx' },
} as const

export const CONFLICT_LAYOUT = {
  bar: 'h-gc-56',
  sidebar: 'w-gc-238',
  progressTrack: 'h-gc-6 w-gc-120',
  paneHeader: 'h-gc-34',
  gutter: 'w-gc-30',
  provenanceGutter: 'w-gc-20',
  sidePane: 'flex-1',
  resultPane: 'flex-[1.15]',
} as const
