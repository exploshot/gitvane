import type { StatusTone } from '@/constants/shell'
import type { MultiplanCiStatus, MultiplanPrStatus } from '@/types/generated/bindings'

export const MULTIPLAN_GRAPH = {
  minScale: 0.6,
  maxScale: 2,
  initialScale: 1,
  zoomStep: 0.15,
  wheelZoomFactor: 0.0015,
  viewportPadding: 16,
  maxHeightViewportRatio: 0.7,
  minHeight: 160,
  primaryPointerButton: 0,
  centerRatio: 0.5,
  percentage: 100,
} as const

export const MULTIPLAN_GRAPH_MARKER = {
  viewBox: '0 0 8 8',
  refX: 8,
  refY: 4,
  size: 6,
  bandRadius: 8,
  stackPath: 'M 0 0 L 8 4 L 0 8 Z',
  productionPath: 'M 0 4 L 4 0 L 8 4 L 4 8 Z',
} as const

export const MULTIPLAN_GRAPH_COPY = {
  label: 'Multiplan dependencies',
  empty: 'No dependencies yet',
  cycle: 'Blocking cycle',
  stack: 'Stack',
  production: 'Production',
  relates: 'Relates',
  criticalPath: 'Critical path',
  zoomIn: 'Zoom in',
  zoomOut: 'Zoom out',
  fit: 'Fit to view',
  plus: '+',
  minus: '−',
  arrow: '→',
  unknownMinutes: (count: number) => `${count} unknown`,
  minutes: (minutes: number) => `${minutes} min`,
  zoom: (scale: number) => `${Math.round(scale * MULTIPLAN_GRAPH.percentage)}%`,
  questions: (count: number) => `${count} open questions`,
  unavailable: (repository: string | null, reason: string) => repository === null ? reason : `${repository}: ${reason}`,
  invalidGraph: 'The multiplan dependency graph is invalid.',
} as const

export const MULTIPLAN_GRAPH_STATUS = {
  'not-started': { label: 'Not started', tone: 'neutral' },
  'waits-you': { label: 'Needs answer', tone: 'warning' },
  'needs-fix': { label: 'Needs fix', tone: 'danger' },
  'ready-merge': { label: 'Ready', tone: 'success' },
  'in-progress': { label: 'Running', tone: 'info' },
  merged: { label: 'Merged', tone: 'success' },
} as const satisfies Record<MultiplanPrStatus, { label: string; tone: StatusTone }>

export const MULTIPLAN_GRAPH_CI = {
  green: { label: 'CI passed', glyph: '✓', tone: 'success' },
  red: { label: 'CI failed', glyph: '×', tone: 'danger' },
  running: { label: 'CI running', glyph: '◌', tone: 'info' },
  flaky: { label: 'CI flaky', glyph: '!', tone: 'warning' },
  unknown: { label: 'CI unknown', glyph: '?', tone: 'neutral' },
} as const satisfies Record<MultiplanCiStatus, { label: string; glyph: string; tone: StatusTone }>
