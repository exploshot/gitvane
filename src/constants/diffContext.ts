import type { DiffLine } from '@/types/generated/bindings'

export type DiffContextDirection = 'up' | 'down'

export interface DiffContextGap {
  id: number
  oldStart: number
  newStart: number
  count: number
  head: readonly DiffLine[]
  tail: readonly DiffLine[]
  loading: boolean
  error: string | null
  allowUp: boolean
  allowDown: boolean
}

export function expandedContextLines(gaps: readonly DiffContextGap[]): readonly DiffLine[] {
  return gaps.flatMap(gap => [...gap.head, ...gap.tail])
}

export const DIFF_CONTEXT = {
  linesPerRequest: 20,
  maximumResponseBytes: 262_144,
} as const

export const DIFF_CONTEXT_COPY = {
  above: 'Show context above',
  below: 'Show context below',
  loading: 'Loading context…',
  unchanged: 'unchanged lines',
  allShown: 'All context shown',
  less: 'Show less context',
  unavailable: 'Additional context is unavailable for this comparison.',
  invalid: 'The context response does not match the requested source lines.',
  invalidSnapshot: 'The context snapshot does not match the displayed hunks.',
  failed: 'Could not load context. Try again.',
} as const
