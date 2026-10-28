import { REVIEW_RELATION_KIND_WEIGHTS } from '@/constants/reviewOrder'
import type { DiffFile, ReviewDensity, ReviewFile, ReviewRelationKind, ReviewSection } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const REVIEW_CANVAS_FILE_WIDTH_PX = 264
export const REVIEW_CANVAS_FILE_HEIGHT_PX = 88
export const REVIEW_CANVAS_CARD_WIDTH_PX = 288
export const REVIEW_CANVAS_CARD_HEIGHT_PX = 104
export const REVIEW_CANVAS_CARD_PREVIEW_BASE_HEIGHT_PX = 220
export const REVIEW_CANVAS_CARD_TEXT_LINE_HEIGHT_PX = 18
export const REVIEW_CANVAS_CARD_TEXT_CHARS_PER_LINE = 36
export const REVIEW_CANVAS_CARD_TEXT_LINE_LIMIT = 2
export const REVIEW_CANVAS_CARD_TEXT_CHARS_BY_DENSITY: Readonly<Record<ReviewDensity, number>> = {
  '0.1x': REVIEW_CANVAS_CARD_TEXT_CHARS_PER_LINE,
  '1x': 28,
  '10x': 44,
}
export const REVIEW_CANVAS_FOLD_WIDTH_PX = 288
export const REVIEW_CANVAS_FOLD_HEIGHT_PX = 72
export const REVIEW_CANVAS_COLUMN_GAP_PX = 28
export const REVIEW_CANVAS_ROW_GAP_PX = 64
export const REVIEW_CANVAS_PADDING_PX = 32
export const REVIEW_CANVAS_LAYOUT_ASPECT_RATIO = 1.5
export const REVIEW_CANVAS_MIN_COLUMN_HEIGHT_PX = 960
export const REVIEW_CANVAS_ARROW_GAP_PX = 9
export const REVIEW_CANVAS_WINDOW_THRESHOLD = 60
export const REVIEW_CANVAS_WINDOW_MARGIN_PX = 480

export const REVIEW_CANVAS_ZOOM_MIN = 0.2
export const REVIEW_CANVAS_MIN_READABLE_ZOOM = 0.5
export const REVIEW_CANVAS_ZOOM_MAX = 2
export const REVIEW_CANVAS_ZOOM_STEP = 1.2
export const REVIEW_CANVAS_FIT_PADDING_PX = 48
export const REVIEW_CANVAS_FOCUS_INSETS = { left: 48, right: 48, top: 80, bottom: 64 } as const
export const REVIEW_CANVAS_SIMPLIFY_ZOOM = 1
export const REVIEW_CANVAS_TILE_FONT_PX = 14
export const REVIEW_CANVAS_TILE_LABEL_MIN_WIDTH_PX = 72
export const REVIEW_CANVAS_TILE_LABEL_MIN_HEIGHT_PX = 38
export const REVIEW_CANVAS_EDGE_DETAIL_ZOOM = 0.5
export const REVIEW_CANVAS_EDGE_LABEL_CHAR_WIDTH_PX = 8
export const REVIEW_CANVAS_EDGE_LABEL_PADDING_PX = 8
export const REVIEW_CANVAS_EDGE_LABEL_HEIGHT_PX = 20
export const REVIEW_CANVAS_EDGE_LABEL_BASELINE_OFFSET_PX = 6
export const REVIEW_CANVAS_CULL_MARGIN_PX = 480
export const REVIEW_CANVAS_MAX_RENDERED_NODES = 400
export const REVIEW_CANVAS_MAX_RENDERED_EDGES = 400
export const REVIEW_CANVAS_EDGE_BOUNDS_MIN_PX = 1
export const REVIEW_CANVAS_PAN_WHEEL_FACTOR = 1
export const REVIEW_CANVAS_CENTER_MOTION_MS = 220
export const REVIEW_CANVAS_DRAG_THRESHOLD_PX = 4

export const REVIEW_CANVAS_MINIMAP = { minNodes: 1 } as const

export const REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX = 640
export const REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX = 480
export const REVIEW_CANVAS_EXPANDED_DIFF_ROW_HEIGHT_PX = 24
export const REVIEW_CANVAS_EXPANDED_DIFF_PADDING_PX = 32
export const REVIEW_CANVAS_EXPANDED_EMPTY_HEIGHT_PX = 64

export const REVIEW_CANVAS_SCROLLABLE_SELECTOR = '.diff-viewport, .review-canvas-preview, .review-canvas-expanded, .review-constellation-file-preview'

export const REVIEW_CANVAS_CARD_SELECTOR = '[data-review-canvas-node]'

export const REVIEW_CANVAS_SCROLL_EDGE_TOLERANCE_PX = 1

export const REVIEW_CANVAS_PAN_BLOCKED_SELECTOR = [
  'a[href]',
  'button',
  'input',
  'select',
  'textarea',
  '[role="button"]',
  '[role="link"]',
  '[role="menuitem"]',
  '[role="checkbox"]',
  '[role="radio"]',
  '[role="slider"]',
  '[role="switch"]',
  '[contenteditable="true"]',
  '[contenteditable=""]',
  REVIEW_CANVAS_SCROLLABLE_SELECTOR,
  '.diff-line',
  '[data-review-canvas-no-pan]',
  '[data-canvas-no-pan]',
].join(', ')

export const REVIEW_CANVAS_MAX_RELATION_EDGES = 400

export const REVIEW_CANVAS_MAX_RENDERED_RELATION_EDGES = 64

export const REVIEW_CANVAS_RELATION_EDGE_MIN_OPACITY = 0.25

export const REVIEW_CANVAS_RELATION_EDGE_OPACITY_VAR = '--gc-review-relation-edge-opacity'

export const REVIEW_CANVAS_RELATION_EDGE_DASH: Readonly<Record<ReviewRelationKind, string>> = {
  symbolDefUse: 'none',
  moduleImport: '6 3',
  testSubject: '2 3',
  generatedFrom: '10 4',
  configConsumer: '4 4 1 4',
  siblingPath: '1 4',
}

export function reviewRelationKindOpacity(kind: ReviewRelationKind): number {
  const weight = REVIEW_RELATION_KIND_WEIGHTS[kind]
  const maxWeight = Math.max(...Object.values(REVIEW_RELATION_KIND_WEIGHTS))
  return REVIEW_CANVAS_RELATION_EDGE_MIN_OPACITY
    + (weight / maxWeight) * (1 - REVIEW_CANVAS_RELATION_EDGE_MIN_OPACITY)
}

export const REVIEW_CANVAS_CARD_HEIGHT_BY_DENSITY: Readonly<Record<ReviewDensity, number>> = {
  '0.1x': 68,
  '1x': REVIEW_CANVAS_CARD_HEIGHT_PX,
  '10x': REVIEW_CANVAS_CARD_PREVIEW_BASE_HEIGHT_PX,
}
export function reviewCanvasCardHeight(section: Pick<ReviewSection, 'title' | 'explanation'>, density: ReviewDensity): number {
  const base = REVIEW_CANVAS_CARD_HEIGHT_BY_DENSITY[density]
  if (density === '0.1x') return base
  const charsPerLine = REVIEW_CANVAS_CARD_TEXT_CHARS_BY_DENSITY[density]
  const lines = [section.title, section.explanation].reduce((total, value) =>
    total + value.split(/\r?\n/).reduce((count, part) => count + Math.max(1, Math.ceil(part.length / charsPerLine)), 0) - 1, 0)
  return base + lines * REVIEW_CANVAS_CARD_TEXT_LINE_HEIGHT_PX
}
export function reviewCanvasExpandedCardHeight(section: Pick<ReviewSection, 'title' | 'explanation'>, diff: DiffFile | null): number {
  const headerHeight = reviewCanvasCardHeight(section, '1x')
  const lineCount = diff === null ? REVIEW_CANVAS_CARD_PREVIEW_LINES
    : diff.hunks.reduce((total, hunk) => total + hunk.lines.length, 0)
  const detailHeight = Math.max(REVIEW_CANVAS_EXPANDED_EMPTY_HEIGHT_PX,
    lineCount * REVIEW_CANVAS_EXPANDED_DIFF_ROW_HEIGHT_PX + REVIEW_CANVAS_EXPANDED_DIFF_PADDING_PX)
  return Math.max(headerHeight + REVIEW_CANVAS_EXPANDED_EMPTY_HEIGHT_PX,
    Math.min(REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX, headerHeight + detailHeight))
}
export function reviewCanvasFileHeight(file: Pick<ReviewFile, 'explanation'>): number {
  const lines = Math.min(REVIEW_CANVAS_CARD_TEXT_LINE_LIMIT,
    Math.max(1, Math.ceil(file.explanation.length / REVIEW_CANVAS_CARD_TEXT_CHARS_PER_LINE)))
  return REVIEW_CANVAS_FILE_HEIGHT_PX + (lines - 1) * REVIEW_CANVAS_CARD_TEXT_LINE_HEIGHT_PX
}
export const REVIEW_CANVAS_CARD_PREVIEW_LINES = 4
export const REVIEW_CANVAS_CARD_COPY = {
  pathLine: (path: string, line: number | null) => line === null ? path : `${path}:${line}`,
  step: (step: number) => `Review step ${step}`,
  folded: (count: number) => `${count} folded`,
  unfold: (count: number) => `Unfold ${pluralize(count, 'section')}`,
} as const

export const REVIEW_CANVAS_CARD_WIDTH_BY_DENSITY: Readonly<Record<ReviewDensity, number>> = {
  '0.1x': 180,
  '1x': REVIEW_CANVAS_CARD_WIDTH_PX,
  '10x': 420,
}
