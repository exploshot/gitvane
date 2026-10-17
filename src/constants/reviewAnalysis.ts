import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import type { IconName, StatusTone } from '@/constants/shell'
import type {
  FileHotspot,
  IpcReviewRepositoryRefusal,
  ReviewRepositoryPhase,
  ReviewRepositoryProgress,
  ReviewAnalysisStage,
  ReviewChangeKind,
  ReviewDensity,
  ReviewFileLineCoverage,
  ReviewLineUnavailableReason,
  ReviewNoTextualChangeReason,
  ReviewPriority,
} from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export type ReviewKindGroup = 'code' | 'support' | 'noise'

export const REVIEW_KIND_TONES: Record<ReviewKindGroup, StatusTone> = {
  code: 'accent', support: 'info', noise: 'neutral',
}

export const REVIEW_PRIORITY_TONES: Record<ReviewPriority, StatusTone> = {
  primary: 'accent', secondary: 'info', skim: 'neutral',
}

export const REVIEW_UNKNOWN_COUNT = '—'
export const REVIEW_FAILURE_TOAST_PREFIX = 'review-analysis:'
export const REVIEW_PROVIDER_ERROR_CODE = 'provider'
export const REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS = 180_000
export const REVIEW_HEAD_RESTART_LIMIT = 2
export const REVIEW_FIRST_PAGE_ORDINAL = 0
export const REVIEW_SECOND_PAGE_ORDINAL = 1
export const REVIEW_READ_BUSY_MAX_ATTEMPTS = 3
export const REVIEW_READ_BUSY_BACKOFF_MS = 100
export const REVIEW_READ_BUSY_RETRY_MULTIPLIER = 2
export const REVIEW_HOTSPOT_WINDOW_SECONDS = 90 * 24 * 60 * 60
export const REVIEW_HOTSPOT_INDEX_POLL_MS = 300
export const OWNERSHIP_SYNTAX_UNKNOWN_REASON = 'ownership syntax unknown'
export type OwnershipWatchReason = 'budget' | 'unavailable'

export const REVIEW_ANALYSIS_COPY = {
  title: 'Review plan',
  density: 'Review density',
  intent: 'Review intent',
  confidence: 'Analysis confidence',
  stacks: 'Review route',
  files: 'Files to inspect',
  hotspotsRepositoryUnavailable: 'The local repository is unavailable for file hotspots.',
  hotspotsUnavailable: 'File hotspots are unavailable.',
  ownersTitle: 'CODEOWNERS coverage gaps',
  ownersNoGaps: 'Every hotspot file has a matching owner rule.',
  ownersAbsent: 'No CODEOWNERS file was found.',
  ownersUnavailable: 'CODEOWNERS coverage is unavailable.',
  ownersNotLive: (reason: string) => `Coverage is not live: ${reason}`,
  ownersWatchReason: {
    budget: 'the native watcher directory or scan budget was exceeded.',
    unavailable: 'native change notifications are unavailable.',
  } satisfies Record<OwnershipWatchReason, string>,
  ownersDirectoryFiles: (count: number) => `${pluralize(count, 'uncovered hotspot file')}`,
  ownersFileDetail: (commitCount: number) => `${pluralize(commitCount, 'commit')}`,
  hotspotBadge: (file: FileHotspot) => `Hotspot · ${file.commitCount} commits`,
  hotspotDetail: (file: FileHotspot) =>
    `${file.commitCount} commits · +${file.insertions} −${file.deletions} · last touched ${new Date(file.lastTouch * MILLISECONDS_PER_SECOND).toLocaleDateString()}`,
  noPlanTitle: 'No review plan yet',
  noPlanBody: 'Run an analysis to arrange this pull request into a focused review route.',
  analyze: 'Analyze pull request',
  reanalyze: 'Re-analyze pull request',
  retry: 'Retry analysis',
  linkLocalRepository: 'Link a local repository',
  analyzing: 'Preparing review plan…',
  progressFiles: (done: number, total: number) => `${done} / ${pluralize(total, 'file')}`,
  progressStacks: (done: number, total: number) => `${done} / ${pluralize(total, 'stack')}`,
  progressPersisted: (done: number) => `${pluralize(done, 'stack')} saved`,
  progressPartition: 'Grouping changed files…',
  progressDetail: 'Building review stacks…',
  progressPublishing: 'Saving review stacks…',
  progressFinalizing: 'Finalizing review analysis…',
  headRestarted: 'Restarted for new head',
  headRestartLimit: 'The pull request kept changing while the review plan was being prepared.',
  loading: 'Loading review plan…',
  invalidPayload: 'Review data could not be read.',
  loadFailed: 'Review plan could not be loaded.',
  storageFailed: 'The review plan could not be saved. Retry the analysis.',
  connectionFailed: 'The review plan could not reach the service. Retry the analysis.',
  busyFailed: 'The review plan is busy. Retry in a moment.',
  providerFailed: 'The pull request provider could not prepare the review plan.',
  progressLost: 'The review request stopped responding. Retry the review plan.',
  rankingUnavailable: 'Ranking details are unavailable.',
  exactDiffLabel: 'Exact review diff',
  exactDiffUnavailable: 'The exact review diff is unavailable.',
  exactDiffPlaceholder: 'Choose a changed range to load its exact diff.',
  anchorScopeMismatch: 'This range belongs to an earlier revision of the pull request.',
  anchorDiffMissing: 'The provider returned no diff for this file.',
  anchorTargetMismatch: 'The returned diff does not match the analyzed revision.',
  unavailableTitle: 'Review plan unavailable',
  unavailableBody: 'Retry the analysis when you are ready.',
  filesUnavailable: 'Line evidence is unavailable for this file.',
  noTextualChanges: 'This file has no textual changes to inspect.',
  stackRail: 'Review stacks',
  clearStack: 'Show every stack',
  allFoldedTitle: 'Everything here is folded',
  allFoldedBody: 'Raise the review density or unfold a group to bring these nodes back.',
  moreAnchors: (count: number) => `+${count} more`,
  stackOrdinal: (index: number) => String(index + 1).padStart(2, '0'),
  stackCounts: (fileCount: number, changedLineCount: number | null) => changedLineCount === null
    ? `${pluralize(fileCount, 'file')} · ${REVIEW_UNKNOWN_COUNT} lines`
    : `${pluralize(fileCount, 'file')} · ${pluralize(changedLineCount, 'line')}`,
  selectStack: (title: string) => `Show only ${title}`,
  foldCardSummary: (sections: number, lines: number) =>
    `${pluralize(sections, 'section')} · ${pluralize(lines, 'changed line')}`,
  unfoldGroup: (priority: string, kind: string) => `Unfold ${priority} ${kind}`,
  densityAnnouncement: (label: string, visible: number, folded: number) => `${label} · ${pluralize(visible, 'node')} · ${folded} folded`,
  renamedFrom: (path: string) => `from ${path}`,
  nodeCardLabel: (path: string, title: string, explanation: string) => `Review section for ${path}: ${title}. ${explanation}`,
  toggleFile: (path: string, expanded: boolean) => `${expanded ? 'Collapse' : 'Expand'} ${path}`,
  toggleSection: (title: string, expanded: boolean) => `${expanded ? 'Collapse' : 'Expand'} ${title}`,
  selectAnchor: (start: number, end: number) => start === end ? `Go to line ${start}` : `Go to lines ${start} through ${end}`,
  sectionAnchors: (count: number) => pluralize(count, 'changed range'),
} as const

export const REVIEW_MODES = ['files', 'constellation'] as const

export type ReviewMode = (typeof REVIEW_MODES)[number]

export const REVIEW_MODE_COPY: Record<ReviewMode, string> = {
  files: 'Files',
  constellation: 'Constellation',
}

export const REVIEW_CONSTELLATION_COPY = {
  canvas: 'Review constellation',
  toolbar: 'Constellation controls',
  stackPicker: 'Review stack',
  everyStack: 'Every stack',
  treeView: 'Tree',
  sourceView: 'Source',
  viewToggle: (path: string) => `Choose how ${path} is shown`,
  stepCounter: (step: number, total: number) => `Card ${step} of ${total}`,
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
  pageLoad: 'Load this stack',
  pageRetry: 'Retry this stack',
  pageUnavailable: 'This stack could not be loaded.',
  pageTaskDetail: (ordinal: number, total: number, phase: string) => `Stack ${ordinal + 1} of ${total} · ${phase}`,
  movedTo: (title: string, step: number, total: number) => `Moved to ${title}, step ${step} of ${total}`,
  foldPreview: (title: string) => `First: ${title}`,
  foldSeparator: ' · ',
  relationOverflow: (count: number) => `${pluralize(count, 'relation edge')} hidden past the display limit`,
  relationDropped: (count: number) => `${pluralize(count, 'relation')} dropped for a missing node`,
} as const

export const REVIEW_CANVAS_ARIA = {
  zoomIn: 'Zoom in',
  zoomOut: 'Zoom out',
  zoomToFit: 'Fit to view',
  zoomPercent: (percent: number) => `Zoom ${percent}%`,
  minimap: 'Constellation overview',
  minimapToggle: 'Toggle overview map',
  positionPill: (card: number, cardTotal: number, stack: number, stackTotal: number) =>
    `Card ${card} of ${cardTotal} · Stack ${stack} of ${stackTotal}`,
  tree: 'Review constellation',
} as const

export const REVIEW_SHORTCUT_SHEET_COPY = {
  title: 'Keyboard shortcuts',
  openLabel: 'Show keyboard shortcuts',
  closeLabel: 'Close keyboard shortcuts',
} as const

export const REVIEW_WORKSPACE_GRID = {
  withPlan: 'minmax(var(--gc-review-diff-min-width), 1fr) var(--gc-review-plan-width)',
  withoutPlan: 'minmax(var(--gc-review-diff-min-width), 1fr)',
} as const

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
  headMoved: 'This pull request is still receiving commits. Retry in a moment.',
  candidateBaseUnavailable: 'The provider could not supply a merge base for this pull request.',
  gitlabDiffBaseUnavailable: 'GitLab did not return a diff base for this merge request.',
  duplicatePath: 'The provider listed the same file twice in one changed-file page.',
  localRepositoryRequired: 'Link a local repository to analyze this pull request because the provider file list is incomplete.',
  localComparisonUnavailable: 'The linked repository does not contain both commits for this pull request. Fetch its commits and retry.',
  inventoryProtocolBytesExceeded: 'The provider changed-file response exceeded the capture byte budget.',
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

export const REVIEW_DISCLOSURE_ICONS = { expanded: 'chevronDown', collapsed: 'chevronRight' } as const satisfies Record<string, IconName>

export const REVIEW_ANALYSIS_ICONS = { noPlan: 'search', allFolded: 'file', diffPlaceholder: 'file' } as const satisfies Record<string, IconName>

export const REVIEW_PAGE_WINDOW_RADIUS = 1
export const REVIEW_PAGE_PROGRESS_TOTAL = 1
export const REVIEW_PRECOMPUTE_POLL_MS = 500
export const REVIEW_PROGRESS_PHASES: readonly ReviewRepositoryPhase[] = [
  'resolving', 'preparingRepository', 'analyzing', 'complete',
]
export const REVIEW_PROGRESS_MAX = 1
export const REVIEW_PROGRESS_STAGE_WEIGHTS = {
  resolving: 0.1,
  preparingRepository: 0.2,
  files: 0.3,
  stacks: 0.2,
  persistedStacks: 0.15,
  complete: 0.05,
} as const
export const REVIEW_PROGRESS_STAGE_FRACTION: Record<ReviewRepositoryPhase, number> = {
  resolving: 0,
  preparingRepository: REVIEW_PROGRESS_STAGE_WEIGHTS.resolving,
  analyzing: REVIEW_PROGRESS_STAGE_WEIGHTS.resolving + REVIEW_PROGRESS_STAGE_WEIGHTS.preparingRepository,
  complete: 1,
}

function reviewProgressPart(done: number | null | undefined, total: number | null | undefined): number {
  return total !== null && total !== undefined && total > 0 && done !== null && done !== undefined
    ? Math.min(REVIEW_PROGRESS_MAX, done / total)
    : 0
}

export function reviewProgressFraction(progress: ReviewRepositoryProgress | null, phase: ReviewRepositoryPhase | null): number {
  if (phase === null) return 0
  const stage = REVIEW_PROGRESS_STAGE_FRACTION[phase]
  if (phase !== 'analyzing' || progress === null) return stage
  return stage
    + REVIEW_PROGRESS_STAGE_WEIGHTS.files * reviewProgressPart(progress.filesDone, progress.filesTotal)
    + REVIEW_PROGRESS_STAGE_WEIGHTS.stacks * reviewProgressPart(progress.stacksDone, progress.stacksTotal)
    + REVIEW_PROGRESS_STAGE_WEIGHTS.persistedStacks * reviewProgressPart(progress.stacksPersisted, progress.stacksTotal)
}

export function reviewTaskProgress(progress: ReviewRepositoryProgress | null, phase: ReviewRepositoryPhase | null): number | null {
  if (phase === null || phase === 'resolving' || phase === 'preparingRepository') return null
  if (phase === 'complete') return REVIEW_PROGRESS_MAX
  if (progress === null || progress.stage == null) return null
  if (progress.stage === 'processingFiles' && (progress.filesDone == null || progress.filesDone === 0
    || progress.filesTotal == null || progress.filesTotal <= 0)) return null
  if (progress.stage === 'buildingStacks' && (progress.stacksDone == null || progress.stacksDone === 0
    || progress.stacksTotal == null || progress.stacksTotal <= 0)) return null
  if (progress.stage === 'saving' && (progress.stacksPersisted == null || progress.stacksPersisted === 0
    || progress.stacksTotal == null || progress.stacksTotal <= 0)) return null
  if (progress.stage === 'grouping') return null
  return reviewProgressFraction(progress, phase)
}
export const REVIEW_STACK_ROW_HEIGHT_PX = 88
export const REVIEW_STACK_WINDOW_OVERSCAN = 4
export const REVIEW_STACK_WINDOW_THRESHOLD = 40
export const REVIEW_STACK_LIST_MAX_HEIGHT_PX = 600
export const REVIEW_VIRTUAL_LIST_MAX_VIEWPORT_HEIGHT = '50dvh'
export const REVIEW_ROUTE_FILE_ROW_HEIGHT_PX = 144
export const REVIEW_ROUTE_FILE_WINDOW_OVERSCAN = 8
export const REVIEW_ROUTE_FILE_WINDOW_THRESHOLD = 100
export const REVIEW_ROUTE_FILE_LIST_MAX_HEIGHT_PX = 600
export const REVIEW_NODE_EXPANSION_BATCH_LIMIT = 4096
export const REVIEW_STACK_FILE_ROW_HEIGHT_PX = 76
export const REVIEW_STACK_PATH_SEPARATOR = '/'
export const REVIEW_STACK_FILE_WINDOW_OVERSCAN = 5
export const REVIEW_STACK_FILE_WINDOW_THRESHOLD = 80
export const REVIEW_STACK_FILE_LIST_MAX_HEIGHT_PX = 300

export const REVIEW_TREE_INDENT_PX = 12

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

export const REVIEW_DENSITY_COPY = {
  label: 'Detail',
  groupLabel: 'How much of the change to show',
  shownFolded: (shown: number, folded: number) => `${shown} shown · ${folded} folded`,
} as const

export const REVIEW_DENSITY_OPTIONS: readonly { value: ReviewDensity; label: string; hint: string }[] = [
  { value: '0.1x', label: 'Skim', hint: 'Primary-priority files and sections only.' },
  { value: '1x', label: 'Standard', hint: 'Folds noise: config, docs, generated, formatting, imports.' },
  { value: '10x', label: 'Everything', hint: '' },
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

export const REVIEW_CANVAS_NODE_COPY = {
  diffEmpty: 'This section has no diff lines to show.',
  diffUnavailable: 'Select this node to retry its diff.',
  diffLoading: 'Loading diff…',
  crossToStack: (title: string) => `Continue into ${title}`,
  anchorPosition: (index: number, total: number) => `Anchor ${index} of ${total}`,
} as const

export const REVIEW_CANVAS_ICONS = {
  zoomIn: 'zoomIn',
  zoomOut: 'zoomOut',
  fit: 'scanSearch',
  minimap: 'layers',
  comment: 'messageSquarePlus',
} as const satisfies Record<string, IconName>

export const REVIEW_REPOSITORY_PHASE_COPY: Record<ReviewRepositoryPhase, string> = {
  resolving: 'Resolving repository',
  preparingRepository: 'Preparing repository',
  analyzing: REVIEW_ANALYSIS_COPY.analyzing,
  complete: REVIEW_ANALYSIS_COPY.loading,
}

export const REVIEW_ANALYSIS_STAGE_COPY: Record<ReviewAnalysisStage, string> = {
  processingFiles: 'Processing changed files…',
  grouping: REVIEW_ANALYSIS_COPY.progressPartition,
  buildingStacks: REVIEW_ANALYSIS_COPY.progressDetail,
  saving: REVIEW_ANALYSIS_COPY.progressPublishing,
}

export function reviewProgressLabel(
  phase: ReviewRepositoryPhase | null,
  progress: ReviewRepositoryProgress | null,
  analyzing: boolean,
): string {
  if (phase === null) return analyzing ? REVIEW_ANALYSIS_COPY.analyzing : REVIEW_ANALYSIS_COPY.loading
  if (phase === 'analyzing' && progress?.stage === 'saving'
    && progress.stacksTotal != null && progress.stacksTotal > 0
    && progress.stacksPersisted === progress.stacksTotal) {
    return REVIEW_ANALYSIS_COPY.progressFinalizing
  }
  if (phase === 'analyzing' && progress?.stage != null) return REVIEW_ANALYSIS_STAGE_COPY[progress.stage]
  return REVIEW_REPOSITORY_PHASE_COPY[phase]
}

export function reviewProgressTaskDetail(
  phase: ReviewRepositoryPhase | null,
  progress: ReviewRepositoryProgress | null,
  analyzing: boolean,
  headRestartCount = 0,
): string {
  const parts = headRestartCount > 0 ? [REVIEW_ANALYSIS_COPY.headRestarted, reviewProgressLabel(phase, progress, analyzing)]
    : [reviewProgressLabel(phase, progress, analyzing)]
  if (progress?.filesTotal != null) parts.push(REVIEW_ANALYSIS_COPY.progressFiles(progress.filesDone ?? 0, progress.filesTotal))
  if (progress?.stacksTotal != null) parts.push(REVIEW_ANALYSIS_COPY.progressStacks(progress.stacksDone ?? 0, progress.stacksTotal))
  if (progress?.stacksPersisted != null) parts.push(REVIEW_ANALYSIS_COPY.progressPersisted(progress.stacksPersisted))
  return parts.join(' · ')
}

export const REVIEW_REPOSITORY_REFUSAL_COPY: Record<IpcReviewRepositoryRefusal['kind'], string> = {
  invalidHost: 'The repository host could not be validated.',
  invalidRemoteId: 'The repository identity could not be validated.',
  invalidLocator: 'The repository address could not be validated.',
  originMismatch: 'The repository belongs to another server.',
  unsafeTransport: 'The repository transport is unavailable.',
  unsafeDirectory: 'The review repository directory is unsafe.',
  identityMismatch: 'The review repository identity changed.',
  credentialUnavailable: 'Repository credentials are unavailable.',
  offline: 'The repository cannot be prepared while offline.',
  fetchRefused: 'The server refused repository preparation.',
  missingCommit: 'The exact review commits are unavailable.',
  deadlineExceeded: 'Repository preparation timed out.',
  interrupted: 'Repository preparation was interrupted.',
  corruptRepository: 'The review repository could not be verified.',
  preparationPanicked: 'Repository preparation failed internally.',
  storageUnavailable: 'Review repository storage is unavailable.',
  overBudget: 'Repository preparation exceeded its resource budget.',
}

export const REVIEW_REPOSITORY_RECOVERY_COPY = 'Link a local repository to continue.'

export const REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY =
  'Close other active reviews and retry so unused sandboxes can be removed, or link a local repository.'
