import type { IconName } from '@/constants/shell'
import type {
  ReviewChangeKind,
  ReviewDensity,
  ReviewFileLineCoverage,
  ReviewLineUnavailableReason,
  ReviewNoTextualChangeReason,
  ReviewPriority,
} from '@/types/generated/bindings'

export type ReviewKindGroup = 'code' | 'support' | 'noise'

export const REVIEW_UNKNOWN_COUNT = '—'

function counted(count: number, singular: string, plural: string): string {
  return `${count} ${count === 1 ? singular : plural}`
}

export const REVIEW_ANALYSIS_COPY = {
  title: 'Review plan',
  density: 'Review density',
  intent: 'Review intent',
  confidence: 'Analysis confidence',
  stacks: 'Review route',
  files: 'Files to inspect',
  noPlanTitle: 'No review plan yet',
  noPlanBody: 'Run an analysis to arrange this pull request into a focused review route.',
  analyze: 'Analyze pull request',
  reanalyze: 'Re-analyze pull request',
  retry: 'Retry analysis',
  analyzing: 'Preparing review plan…',
  loading: 'Loading review plan…',
  invalidPayload: 'Review data could not be read.',
  loadFailed: 'Review plan could not be loaded.',
  stale: 'The pull request changed before the review plan was ready.',
  rankingUnavailable: 'Ranking details are unavailable.',
  exactDiffLabel: 'Exact review diff',
  exactDiffUnavailable: 'The exact review diff is unavailable.',
  exactDiffPlaceholder: 'Choose a changed range to load its exact diff.',
  anchorScopeMismatch: 'This range belongs to an earlier revision of the pull request.',
  anchorDiffMissing: 'The provider returned no diff for this file.',
  anchorTargetMismatch: 'The returned diff does not match the analyzed revision.',
  unavailableTitle: 'Review plan unavailable',
  filesUnavailable: 'Line evidence is unavailable for this file.',
  noTextualChanges: 'This file has no textual changes to inspect.',
  stackRail: 'Review stacks',
  allStacksTitle: 'Every stack is shown',
  clearStack: 'Show every stack',
  allFoldedTitle: 'Everything here is folded',
  allFoldedBody: 'Raise the review density or unfold a group to bring these nodes back.',
  moreAnchors: (count: number) => `+${count} more`,
  stackOrdinal: (index: number) => String(index + 1).padStart(2, '0'),
  stackCounts: (fileCount: number, changedLineCount: number | null) => changedLineCount === null
    ? `${counted(fileCount, 'file', 'files')} · ${REVIEW_UNKNOWN_COUNT} lines`
    : `${counted(fileCount, 'file', 'files')} · ${counted(changedLineCount, 'line', 'lines')}`,
  selectStack: (title: string) => `Show only ${title}`,
  foldSummary: (branches: number, sections: number, lines: number) => [
    counted(branches, 'branch', 'branches'),
    counted(sections, 'section', 'sections'),
    counted(lines, 'changed line', 'changed lines'),
  ].join(' · '),
  unfoldGroup: (priority: string, kind: string) => `Unfold ${priority} ${kind}`,
  densityAnnouncement: (label: string, visible: number, folded: number) => `${label} · ${counted(visible, 'node', 'nodes')} · ${folded} folded`,
  renamedFrom: (path: string) => `from ${path}`,
  nodeCardLabel: (path: string, title: string, explanation: string) => `Review section for ${path}: ${title}. ${explanation}`,
  toggleFile: (path: string, expanded: boolean) => `${expanded ? 'Collapse' : 'Expand'} ${path}`,
  toggleSection: (title: string, expanded: boolean) => `${expanded ? 'Collapse' : 'Expand'} ${title}`,
  selectAnchor: (start: number, end: number) => start === end ? `Go to line ${start}` : `Go to lines ${start} through ${end}`,
  sectionAnchors: (count: number) => count === 1 ? '1 changed range' : `${count} changed ranges`,
} as const

export const REVIEW_MODES = ['files', 'constellation'] as const

export type ReviewMode = (typeof REVIEW_MODES)[number]

export const REVIEW_MODE_COPY: Record<ReviewMode, string> = {
  files: 'Files',
  constellation: 'Constellation',
}

export const REVIEW_MODE_TABS_COPY = {
  label: 'Review mode',
  offer: 'Plan ready',
  working: 'Preparing',
  select: (label: string) => `Show ${label}`,
} as const

export const REVIEW_CONSTELLATION_COPY = {
  canvas: 'Review constellation',
  toolbar: 'Constellation controls',
  stackPicker: 'Review stack',
  everyStack: 'Every stack',
  treeView: 'Tree',
  sourceView: 'Source',
  viewToggle: (path: string) => `Choose how ${path} is shown`,
  stepCounter: (step: number, total: number) => `${step} / ${total}`,
  stepLabel: 'Review step',
  nextStep: 'Next step',
  previousStep: 'Previous step',
  nextFile: 'Next file',
  previousFile: 'Previous file',
  atLastStep: 'This is the last step.',
  atFirstStep: 'This is the first step.',
  atLastFile: 'This is the last file.',
  atFirstFile: 'This is the first file.',
  noSteps: 'This plan has no reviewable step yet.',
  movedTo: (title: string, step: number, total: number) => `Moved to ${title}, step ${step} of ${total}`,
  foldPreview: (title: string) => `First: ${title}`,
} as const

export const REVIEW_CANVAS_FILE_WIDTH_PX = 264
export const REVIEW_CANVAS_FILE_HEIGHT_PX = 60
export const REVIEW_CANVAS_CARD_WIDTH_PX = 288
export const REVIEW_CANVAS_CARD_HEIGHT_PX = 152
export const REVIEW_CANVAS_FOLD_WIDTH_PX = 240
export const REVIEW_CANVAS_FOLD_HEIGHT_PX = 104
export const REVIEW_CANVAS_COLUMN_GAP_PX = 28
export const REVIEW_CANVAS_ROW_GAP_PX = 64
export const REVIEW_CANVAS_PADDING_PX = 32
export const REVIEW_CANVAS_EDGE_CURVATURE = 0.5
export const REVIEW_CANVAS_ARROW_GAP_PX = 9
export const REVIEW_CANVAS_WINDOW_THRESHOLD = 60
export const REVIEW_CANVAS_WINDOW_MARGIN_PX = 480

export const REVIEW_SCORE_FRACTION_DIGITS = 1
export const REVIEW_SCORE_BAR_MAXIMUM_PERCENT = 100

export const REVIEW_SCORE_POPOVER_WIDTH_PX = 238
export const REVIEW_SCORE_POPOVER_GAP_PX = 4
export const REVIEW_SCORE_POPOVER_MARGIN_PX = 8

export const REVIEW_SCORE_COPY = {
  label: 'Rank score',
  breakdown: 'Why this rank',
  unranked: 'Unranked',
  unrankedDetail: 'Rows keep their provider order because the ranking could not be computed.',
  unavailableValue: '—',
  signalRow: (signal: string, raw: string, weight: string, contribution: string): string =>
    `${signal} · ${raw} · ${weight} → ${contribution}`,
} as const

export function reviewScoreText(value: number): string {
  return value.toFixed(REVIEW_SCORE_FRACTION_DIGITS)
}

export function reviewScoreBarPercent(contribution: number, largest: number): number {
  if (largest <= 0) return 0
  return Math.min(REVIEW_SCORE_BAR_MAXIMUM_PERCENT, Math.abs(contribution) / largest * REVIEW_SCORE_BAR_MAXIMUM_PERCENT)
}

export const REVIEW_CAPTURE_REFUSAL_KIND = 'reviewCapture'

export const REVIEW_CAPTURE_REFUSAL_FIELDS = { kind: 'kind', reason: 'reason' } as const

export const REVIEW_CAPTURE_COPY = {
  connectionAccountChanged: 'This connection now signs in as a different account, so the saved review no longer belongs to it.',
  providerKindMismatch: 'The saved review was captured from a different provider than this connection.',
  accountScopeMismatch: 'The saved review belongs to another provider account.',
  repositoryMismatch: 'The saved review belongs to a different repository than this tab.',
  changeRequestMismatch: 'The saved review belongs to a different pull request.',
  numberMismatch: 'The saved review carries a different pull request number.',
  numberOutOfRange: 'This pull request number is outside the range the provider can address.',
  beforeFenceRepositoryMismatch: 'The repository changed identity before the capture started.',
  afterFenceRepositoryMismatch: 'The repository changed identity while the capture was running.',
  fenceChangedDuringCapture: 'The pull request changed while it was being captured.',
  headMoved: 'New commits landed on this pull request after the review plan was captured.',
  candidateBaseUnavailable: 'The provider could not supply a merge base for this pull request.',
  gitlabDiffBaseUnavailable: 'GitLab did not return a diff base for this merge request.',
  duplicatePath: 'The provider listed the same file twice in one changed-file page.',
  inventoryPageCapExceeded: 'The provider paged past the limit this capture will walk.',
  inventoryFileLimitExceeded: 'This pull request changes more files than one capture can hold.',
  inventoryProviderTruncated: 'The provider truncated its changed-file list.',
  inventoryCursorRepeated: 'The provider repeated a page cursor, so paging could not finish.',
  inventoryCountMismatch: 'The provider reported a changed-file count that its pages do not match.',
} as const

export type ReviewCaptureRefusal = keyof typeof REVIEW_CAPTURE_COPY

export const REVIEW_CAPTURE_SYNC_REFUSALS: readonly ReviewCaptureRefusal[] = Object.freeze([
  'headMoved',
  'fenceChangedDuringCapture',
  'changeRequestMismatch',
  'numberMismatch',
  'repositoryMismatch',
  'beforeFenceRepositoryMismatch',
  'afterFenceRepositoryMismatch',
])

export const REVIEW_RECOVERY_COPY = {
  syncAndRetry: 'Sync and retry',
  syncing: 'Syncing pull request…',
} as const

export const REVIEW_INBOX_SIGNAL_COPY = {
  reviewRequestedFromMe: 'Review requested',
  mentionedMe: 'Mentioned',
  ciUrgency: 'Checks',
  draft: 'Draft',
  ageDays: 'Age',
  diffSizeBucket: 'Change size',
  configuredTeammateAuthor: 'Teammate author',
} as const

export const REVIEW_DISCLOSURE_GLYPHS = { expanded: '⌄', collapsed: '›' } as const

export const REVIEW_ANALYSIS_ICONS = { noPlan: 'search', allFolded: 'file', diffPlaceholder: 'file' } as const satisfies Record<string, IconName>

export const REVIEW_SKELETON_LINES = { panel: 5, diff: 12 } as const

export const REVIEW_TREE_INDENT_PX = 12

export const REVIEW_STACK_ROW_HEIGHT_PX = 56
export const REVIEW_STACK_OVERSCAN_ROWS = 4
export const REVIEW_STACK_VISIBLE_ROWS = 4
export const REVIEW_NODE_PREVIEW_LINES = 3

const REVIEW_LINE_UNAVAILABLE_DETAILS: Record<ReviewLineUnavailableReason, string> = {
  providerOmitted: 'The provider omitted its patch.',
  providerCollapsed: 'The provider collapsed its patch.',
  providerTooLarge: 'The provider marked its patch too large.',
  aggregateBudget: 'The review collection reached its patch budget.',
}

const REVIEW_NO_TEXTUAL_CHANGE_DETAILS: Record<ReviewNoTextualChangeReason, string> = {
  binary: 'This is a binary change.',
  renameOnly: 'This change only renames the file.',
  modeOnly: 'This change only changes file mode.',
  empty: 'The textual diff is empty.',
}

export const REVIEW_DENSITY_OPTIONS: readonly { value: ReviewDensity; label: string; detail: string }[] = [
  { value: '0.1x', label: '0.1×', detail: 'Essentials' },
  { value: '1x', label: '1×', detail: 'Balanced' },
  { value: '10x', label: '10×', detail: 'Detailed' },
]

export const REVIEW_PRIORITY_ORDER: readonly ReviewPriority[] = ['primary', 'secondary', 'skim']

export const REVIEW_PRIORITY_LABELS: Record<ReviewPriority, string> = {
  primary: 'Primary',
  secondary: 'Secondary',
  skim: 'Skim',
}

export const REVIEW_CHANGE_KIND_LABELS: Record<ReviewChangeKind, string> = {
  runtime: 'Runtime',
  test: 'Test',
  storybook: 'Storybook',
  snapshot: 'Snapshot',
  type: 'Type',
  docs: 'Documentation',
  config: 'Configuration',
  dependency: 'Dependency',
  generated: 'Generated',
  formatting: 'Formatting',
  imports: 'Imports',
}

export const REVIEW_CHANGE_KIND_GROUPS: Record<ReviewChangeKind, ReviewKindGroup> = {
  runtime: 'code',
  type: 'code',
  test: 'support',
  storybook: 'support',
  docs: 'support',
  config: 'support',
  dependency: 'support',
  snapshot: 'noise',
  generated: 'noise',
  formatting: 'noise',
  imports: 'noise',
}

export const REVIEW_FOLDED_CHANGE_KINDS: readonly ReviewChangeKind[] = Object.freeze(
  (Object.keys(REVIEW_CHANGE_KIND_GROUPS) as ReviewChangeKind[]).filter((kind) => REVIEW_CHANGE_KIND_GROUPS[kind] === 'noise'),
)

export function reviewLineCoverageLabel(coverage: ReviewFileLineCoverage): string | null {
  if (coverage.kind === 'complete') return null
  return coverage.kind === 'unavailable'
    ? `${REVIEW_ANALYSIS_COPY.filesUnavailable} ${REVIEW_LINE_UNAVAILABLE_DETAILS[coverage.reason]}`
    : `${REVIEW_ANALYSIS_COPY.noTextualChanges} ${REVIEW_NO_TEXTUAL_CHANGE_DETAILS[coverage.reason]}`
}
