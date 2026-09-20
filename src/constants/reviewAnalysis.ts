import type {
  ReviewChangeKind,
  ReviewDensity,
  ReviewFileLineCoverage,
  ReviewLineUnavailableReason,
  ReviewNoTextualChangeReason,
  ReviewPriority,
} from '@/types/generated/bindings'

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
  analyzing: 'Preparing review plan…',
  loading: 'Loading review plan…',
  invalidPayload: 'Review data could not be read.',
  loadFailed: 'Review plan could not be loaded.',
  stale: 'The pull request changed before the review plan was ready.',
  rankingUnavailable: 'Ranking details are unavailable.',
  exactDiffUnavailable: 'The exact review diff is unavailable.',
  unavailableTitle: 'Review plan unavailable',
  filesUnavailable: 'Line evidence is unavailable for this file.',
  noTextualChanges: 'This file has no textual changes to inspect.',
  toggleFile: (path: string, expanded: boolean) => `${expanded ? 'Collapse' : 'Expand'} ${path}`,
  toggleSection: (title: string, expanded: boolean) => `${expanded ? 'Collapse' : 'Expand'} ${title}`,
  selectAnchor: (start: number, end: number) => start === end ? `Go to line ${start}` : `Go to lines ${start} through ${end}`,
  sectionAnchors: (count: number) => count === 1 ? '1 changed range' : `${count} changed ranges`,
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

export function reviewLineCoverageLabel(coverage: ReviewFileLineCoverage): string | null {
  if (coverage.kind === 'complete') return null
  return coverage.kind === 'unavailable'
    ? `${REVIEW_ANALYSIS_COPY.filesUnavailable} ${REVIEW_LINE_UNAVAILABLE_DETAILS[coverage.reason]}`
    : `${REVIEW_ANALYSIS_COPY.noTextualChanges} ${REVIEW_NO_TEXTUAL_CHANGE_DETAILS[coverage.reason]}`
}
