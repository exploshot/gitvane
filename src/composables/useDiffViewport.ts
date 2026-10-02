import { onBeforeUnmount, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

import { DIFF_VIEWPORT } from '@/constants/diffViewport'
import { resolveDiffSide, resolveLineNumber } from '@/composables/useAnchorContext'
import type { DiffContextGap } from '@/constants/diffContext'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffHunk, DiffLine, ReviewAnchor } from '@/types/generated/bindings'

export interface DiffSpan {
  start: number
  count: number
  hunk: DiffHunk
  kind: 'header' | 'unified' | 'split' | 'gap'
  gap?: DiffContextGap
  sourceLines?: readonly DiffLine[]
  oldStart: number | null
  nextStart: number | null
  oldCount: number
  nextCount: number
  oldLineRange: readonly [number, number] | null
  newLineRange: readonly [number, number] | null
  oldLineLimit: number
  newLineLimit: number
}

type UnindexedDiffSpan = Omit<DiffSpan, 'oldLineRange' | 'newLineRange' | 'oldLineLimit' | 'newLineLimit'>

export interface VisibleDiffRow {
  index: number
  hunk: DiffHunk
  kind: DiffSpan['kind']
  gap?: DiffContextGap
  line: DiffLine | null
  old: DiffLine | null
  next: DiffLine | null
  oldIndex: number | null
  nextIndex: number | null
}

function* gapSpans(gap: DiffContextGap | undefined, hunk: DiffHunk, mode: DiffMode, start: number): Generator<UnindexedDiffSpan> {
  if (gap === undefined) return
  const kind = mode === 'unified' ? 'unified' : 'split'
  if (gap.head.length > 0) {
    yield { start, count: gap.head.length, hunk, kind, sourceLines: gap.head, oldStart: 0, nextStart: 0, oldCount: gap.head.length, nextCount: gap.head.length }
    start += gap.head.length
  }
  if (gap.count > 0 || gap.head.length + gap.tail.length > 0) {
    yield { start, count: DIFF_VIEWPORT.headerRows, hunk, kind: 'gap', gap, oldStart: null, nextStart: null, oldCount: 0, nextCount: 0 }
    start += DIFF_VIEWPORT.headerRows
  }
  if (gap.tail.length > 0) yield { start, count: gap.tail.length, hunk, kind, sourceLines: gap.tail, oldStart: 0, nextStart: 0, oldCount: gap.tail.length, nextCount: gap.tail.length }
}

function* rawDiffSpans(hunks: readonly DiffHunk[], mode: DiffMode, gaps: readonly DiffContextGap[] = []): Generator<UnindexedDiffSpan | null> {
  let start = 0
  const gapsById = new Map(gaps.map(gap => [gap.id, gap]))
  for (const [index, hunk] of hunks.entries()) {
    for (const span of gapSpans(gapsById.get(index), hunk, mode, start)) {
      yield span
      start = span.start + span.count
    }
    yield { start, count: DIFF_VIEWPORT.headerRows, hunk, kind: 'header', oldStart: null, nextStart: null, oldCount: 0, nextCount: 0 }
    start += DIFF_VIEWPORT.headerRows
    if (mode === 'unified') {
      yield { start, count: hunk.lines.length, hunk, kind: 'unified', oldStart: 0, nextStart: null, oldCount: hunk.lines.length, nextCount: 0 }
      start += hunk.lines.length
      continue
    }
    let cursor = 0
    while (cursor < hunk.lines.length) {
      const first = cursor
      if (hunk.lines[cursor]!.origin === 'context') {
        while (cursor < hunk.lines.length && hunk.lines[cursor]!.origin === 'context') { cursor += 1; yield null }
        const count = cursor - first
        yield { start, count, hunk, kind: 'split', oldStart: first, nextStart: first, oldCount: count, nextCount: count }
        start += count
      } else {
        while (cursor < hunk.lines.length && hunk.lines[cursor]!.origin === 'deletion') { cursor += 1; yield null }
        const nextStart = cursor
        while (cursor < hunk.lines.length && hunk.lines[cursor]!.origin === 'addition') { cursor += 1; yield null }
        const oldCount = nextStart - first
        const nextCount = cursor - nextStart
        const count = Math.max(oldCount, nextCount)
        yield { start, count, hunk, kind: 'split', oldStart: first, nextStart, oldCount, nextCount }
        start += count
      }
    }
  }
  const lastHunk = hunks.at(-1)
  if (lastHunk !== undefined) yield* gapSpans(gapsById.get(hunks.length), lastHunk, mode, start)
}

function lineRange(first: DiffLine | undefined, last: DiffLine | undefined, side: ReviewAnchor['side']): readonly [number, number] | null {
  if (first === undefined || last === undefined || resolveDiffSide(first) !== side || resolveDiffSide(last) !== side) return null
  const start = resolveLineNumber(first)
  const end = resolveLineNumber(last)
  return start === null || end === null ? null : [start, end]
}

function spanLineRange(span: UnindexedDiffSpan, side: ReviewAnchor['side']): readonly [number, number] | null {
  if (span.kind === 'header' || span.kind === 'gap') return null
  if (span.kind === 'unified' && span.sourceLines === undefined) {
    const start = side === 'new' ? span.hunk.newStart : span.hunk.oldStart
    const count = side === 'new' ? span.hunk.newLines : span.hunk.oldLines
    return count > 0 ? [start, start + count - 1] : null
  }
  const lines = span.sourceLines ?? span.hunk.lines
  const start = side === 'new' ? span.nextStart : span.oldStart
  const count = side === 'new' ? span.nextCount : span.oldCount
  if (start === null || count === 0) return null
  return lineRange(lines[start], lines[start + count - 1], side)
}

export function* diffSpans(hunks: readonly DiffHunk[], mode: DiffMode, gaps: readonly DiffContextGap[] = []): Generator<DiffSpan | null> {
  let oldLineLimit = Number.NEGATIVE_INFINITY
  let newLineLimit = Number.NEGATIVE_INFINITY
  for (const span of rawDiffSpans(hunks, mode, gaps)) {
    if (span === null) {
      yield null
      continue
    }
    const oldLineRange = spanLineRange(span, 'old')
    const newLineRange = spanLineRange(span, 'new')
    if (oldLineRange !== null) oldLineLimit = Math.max(oldLineLimit, oldLineRange[1])
    if (newLineRange !== null) newLineLimit = Math.max(newLineLimit, newLineRange[1])
    yield { ...span, oldLineRange, newLineRange, oldLineLimit, newLineLimit }
  }
}

function splitDiffRow(
  lines: readonly DiffLine[], oldStart: number | null, oldCount: number,
  nextStart: number | null, nextCount: number, offset: number,
): { old: DiffLine | null; next: DiffLine | null } {
  const old = oldStart !== null && offset < oldCount ? lines[oldStart + offset]! : null
  const next = nextStart !== null && offset < nextCount ? lines[nextStart + offset]! : null
  return { old, next }
}

export function visibleDiffRows(spans: readonly DiffSpan[], first: number, last: number): VisibleDiffRow[] {
  let low = 0
  let high = spans.length
  while (low < high) {
    const middle = Math.floor((low + high) / 2)
    const span = spans[middle]!
    if (span.start + span.count <= first) low = middle + 1
    else high = middle
  }
  const result: VisibleDiffRow[] = []
  for (let position = low; position < spans.length; position += 1) {
    const span = spans[position]!
    if (span.start >= last) break
    if (span.kind === 'header' || span.kind === 'gap') {
      result.push({ index: span.start, hunk: span.hunk, kind: span.kind, gap: span.gap, line: null, old: null, next: null, oldIndex: null, nextIndex: null })
      continue
    }
    const end = Math.min(span.count, last - span.start)
    for (let offset = Math.max(0, first - span.start); offset < end; offset += 1) {
      const { old, next } = splitDiffRow(span.sourceLines ?? span.hunk.lines,
        span.oldStart, span.oldCount, span.nextStart, span.nextCount, offset)
      const oldIndex = old !== null && span.sourceLines === undefined && span.oldStart !== null ? span.oldStart + offset : null
      const nextIndex = next !== null && span.sourceLines === undefined && span.nextStart !== null ? span.nextStart + offset : null
      result.push({ index: span.start + offset, hunk: span.hunk, kind: span.kind, line: span.kind === 'unified' ? old : null, old, next, oldIndex, nextIndex })
    }
  }
  return result
}

export function findDiffAnchorIndex(spans: readonly DiffSpan[], anchor: Pick<ReviewAnchor, 'side' | 'lineStart' | 'lineEnd'>): number | null {
  function matches(line: DiffLine | null): boolean {
    if (line === null || resolveDiffSide(line) !== anchor.side) return false
    const number = resolveLineNumber(line)
    return number !== null && number >= anchor.lineStart && number <= anchor.lineEnd
  }
  let low = 0
  let high = spans.length
  while (low < high) {
    const middle = Math.floor((low + high) / 2)
    const limit = anchor.side === 'new' ? spans[middle]!.newLineLimit : spans[middle]!.oldLineLimit
    if (limit < anchor.lineStart) low = middle + 1
    else high = middle
  }
  for (let position = low; position < spans.length; position += 1) {
    const span = spans[position]!
    const range = anchor.side === 'new' ? span.newLineRange : span.oldLineRange
    if (range === null || range[1] < anchor.lineStart) continue
    if (range[0] > anchor.lineEnd) break
    const lines = span.sourceLines ?? span.hunk.lines
    for (let offset = 0; offset < span.count; offset += 1) {
      const { old, next } = splitDiffRow(lines,
        span.oldStart, span.oldCount, span.nextStart, span.nextCount, offset)
      if (matches(old) || matches(next)) return span.start + offset
    }
  }
  return null
}

export function useDiffViewport(hunks: Readonly<Ref<readonly DiffHunk[]>>, mode: Readonly<Ref<DiffMode>>, contextKey: Readonly<Ref<string>>, gaps: Readonly<Ref<readonly DiffContextGap[]>> = shallowRef([])) {
  const spans = shallowRef<DiffSpan[]>([])
  const preparing = shallowRef(false)
  const rowCount = shallowRef(0)
  let generation = 0
  watch([hunks, mode, contextKey, gaps], ([, nextMode, nextKey], previous) => {
    const current = ++generation
    spans.value = []
    if (previous !== undefined && (previous[1] !== nextMode || previous[2] !== nextKey)) rowCount.value = 0
    preparing.value = true
    const iterator = diffSpans(hunks.value, mode.value, gaps.value)
    const nextSpans: DiffSpan[] = []
    async function build(): Promise<void> {
      while (current === generation) {
        for (let step = 0; step < DIFF_VIEWPORT.indexBatchSize; step += 1) {
          const next = iterator.next()
          if (next.done) {
            const last = nextSpans.at(-1)
            rowCount.value = last === undefined ? 0 : last.start + last.count
            spans.value = nextSpans
            preparing.value = false
            return
          }
          if (next.value !== null && next.value.count > 0) nextSpans.push(next.value)
        }
        await new Promise<void>((resolve) => setTimeout(resolve, DIFF_VIEWPORT.yieldDelay))
      }
    }
    void build()
  }, { immediate: true })
  onBeforeUnmount(() => { generation += 1 })
  return { spans, preparing, rowCount }
}
