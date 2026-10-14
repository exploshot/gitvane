import type { IconName } from '@/constants/shell'
import { pluralize } from '@/utils/pluralize'

export const REVIEW_MARK_LIMITS = {
  maxItems: 4096,
  maxNodeIdBytes: 256,
  maxHeadOidBytes: 64,
  contentAnchorHexLength: 64,
  contentAnchorPattern: /^[a-f0-9]+$/i,
} as const

export const REVIEW_DETAIL_PANE_STORAGE_PREFIX = 'gc.review.detailPane:'

export const REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX = 480
export const REVIEW_DETAIL_PANE_MIN_WIDTH_PX = 360
export const REVIEW_DETAIL_PANE_MAX_WIDTH_PX = 1600
export const REVIEW_DETAIL_PANE_MAX_FRACTION = 0.6
export const REVIEW_DETAIL_PANE_COLLAPSED_WIDTH_PX = 32

export const REVIEW_DETAIL_PANE_SPLITTER_STEP_PX = 16
export const REVIEW_DETAIL_PANE_SPLITTER_SHIFT_STEP_PX = 64

export const REVIEW_DETAIL_PANE_COPY = {
  why: 'Why this change',
  symbol: 'Symbol',
  reachedFrom: 'Reached from',
  leadsTo: 'Leads to',
  root: 'Entry point of this review tree',
  ranking: 'Ranking',
  role: 'Role',
  order: 'Order',
  relations: 'Relations',
  route: 'Route and relations',
  routeSummary: (parents: number, children: number, relations: number) =>
    `${parents === 0 ? 'Entry point' : 'Reached from 1'} · leads to ${children} · ${pluralize(relations, 'relation')}`,
  files: 'Files in this stack',
  folded: (count: number) => `${count} folded`,
  fileChanges: (added: number, removed: number) => `+${added} / −${removed}`,
  lineRange: (start: number, end: number) => `${start}–${end}`,
  splitterLabel: 'Resize review pane',
  markReviewed: 'Mark reviewed',
  collapse: 'Collapse review pane',
  reopen: 'Reopen review pane',
  maximize: 'Maximize review pane',
  restore: 'Restore review pane',
  close: 'Close review pane',
  collapsedRailLabel: 'Review pane collapsed',
  empty: 'Select a change to review its diff.',
  loading: 'Loading diff…',
  unmarkReviewed: 'Clear reviewed mark',
  reviewedAtOlderHead: 'Needs re-check · reviewed at an older head',
  changedSinceReview: 'Changed since your review',
  newSinceReview: 'Not reviewed on the prior head',
  persistenceFailed: 'Review pane settings could not be saved.',
  reviewProgress: (reviewed: number, total: number) => `${reviewed} of ${total} reviewed`,
  reviewingStack: (title: string) => `Reviewing ${title}`,
  markFailed: 'Could not update reviewed mark.',
  openFullDiff: 'Open full diff',
  retry: 'Retry',
  errorTitle: 'This diff could not be loaded',
  added: 'This file is new in this change.',
  deleted: 'This file is removed by this change.',
  renamed: (oldPath: string, newPath: string) => `Renamed from ${oldPath} to ${newPath}.`,
  renameOnly: 'This file was renamed without a content change.',
  contextUnavailable: (reason: string) => `Surrounding context is unavailable: ${reason}`,
} as const

export const REVIEW_DETAIL_PANE_ICONS = {
  collapse: 'panelRightClose',
  reopen: 'panelRightOpen',
  maximize: 'maximize2',
  restore: 'minimize2',
  close: 'x',
} as const satisfies Record<string, IconName>

export const REVIEW_ROLE_LABELS = {
  contract: 'Contract', core: 'Core', caller: 'Caller', test: 'Test',
  derived: 'Derived', isolated: 'Isolated',
} as const

export const REVIEW_SIGNAL_LABELS = {
  definesChangedSymbol: 'Defines changed symbol', publicSurface: 'Public surface',
  fanOut: 'Fan-out', changeKindRank: 'Change kind', changedLineBucket: 'Changed lines',
  isolatedNode: 'Isolated', testOnly: 'Tests only', formattingOnly: 'Formatting only',
  generatedOrLockfile: 'Generated or lockfile',
} as const

export const REVIEW_RELATION_LABELS = {
  symbolDefUse: 'Symbol use', moduleImport: 'Module import', testSubject: 'Test subject',
  generatedFrom: 'Generated from', configConsumer: 'Configuration consumer', siblingPath: 'Sibling path',
} as const
