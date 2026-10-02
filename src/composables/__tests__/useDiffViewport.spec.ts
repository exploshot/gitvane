import { mount } from '@vue/test-utils'
import { defineComponent, h, nextTick, ref } from 'vue'
import { describe, expect, it } from 'vitest'

import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { diffSpans, findDiffAnchorIndex, useDiffViewport, visibleDiffRows } from '@/composables/useDiffViewport'
import type { DiffSpan } from '@/composables/useDiffViewport'
import { DIFF_VIEWPORT } from '@/constants/diffViewport'
import type { DiffLine } from '@/types/generated/bindings'

function index(mode: 'unified' | 'split', lines = mixedHunk.lines): DiffSpan[] {
  return [...diffSpans([{ ...mixedHunk, lines }], mode)].filter((span): span is DiffSpan => span !== null && span.count > 0)
}

describe('diff viewport indexing', () => {
  it('clears indexed rows immediately when hunks change with the same mode and context', async () => {
    const hunks = ref([mixedHunk])
    const mode = ref<'unified' | 'split'>('unified')
    const contextKey = ref('same-context')
    let viewport: ReturnType<typeof useDiffViewport> | undefined
    const wrapper = mount(defineComponent({
      setup() {
        viewport = useDiffViewport(hunks, mode, contextKey)
        return () => h('div')
      },
    }))
    await nextTick()
    expect(viewport?.spans.value.length).toBeGreaterThan(0)
    const nextHunks = Array.from({ length: DIFF_VIEWPORT.indexBatchSize }, () => ({ ...mixedHunk }))
    expect(nextHunks.length).toBeGreaterThan(0)
    hunks.value = nextHunks
    await nextTick()
    expect(viewport?.preparing.value).toBe(true)
    expect(viewport?.spans.value).toHaveLength(0)
    wrapper.unmount()
  })

  it('pairs an unequal replacement without shifting the next split row', () => {
    const deletion = mixedHunk.lines.find(line => line.origin === 'deletion')!
    const addition = mixedHunk.lines.find(line => line.origin === 'addition')!
    const spans = index('split', [deletion, deletion, addition])
    const rows = visibleDiffRows(spans, DIFF_VIEWPORT.headerRows, DIFF_VIEWPORT.headerRows + 2)
    expect(rows.map(row => [row.old, row.next])).toEqual([[deletion, addition], [deletion, null]])
  })

  it.each(['unified', 'split'] as const)('indexes added context without replacing original hunk selection in %s', mode => {
    const line = { ...mixedHunk.lines[0]!, oldLineno: 7, newLineno: 7, content: 'preceding\n' }
    const gaps = [{ id: 0, oldStart: 1, newStart: 1, count: 6, head: [], tail: [line], loading: false, error: null, allowUp: true, allowDown: false }]
    const spans = [...diffSpans([mixedHunk], mode, gaps)].filter((span): span is DiffSpan => span !== null && span.count > 0)
    const rows = visibleDiffRows(spans, 0, 100)
    expect(rows.length).toBeGreaterThan(mixedHunk.lines.length)
    expect(rows[0]!.kind).toBe('gap')
    expect(rows[1]!.old).toBe(line)
    const header = rows.find(row => row.kind === 'header')!
    expect(header.hunk).toBe(mixedHunk)
    expect(header.hunk.selection).toBe(mixedHunk.selection)
    expect(rows.filter(row => row.kind === mode).length).toBeGreaterThan(1)
  })

  it('indexes unified hunks without reading or flattening their lines', () => {
    const lines = new Proxy(mixedHunk.lines, { get(target, property) {
      if (property !== 'length') throw new Error('Unified indexing must not inspect line contents')
      return target.length
    } })
    const spans = index('unified', lines)
    expect(spans).toHaveLength(2)
    expect(spans[1]!.count).toBe(mixedHunk.lines.length)
    expect(mixedHunk.lines.length).toBeGreaterThan(0)
  })

  it('matches split pairing without allocating one indexed object per line', () => {
    const deletion = mixedHunk.lines.find(line => line.origin === 'deletion')!
    const addition = mixedHunk.lines.find(line => line.origin === 'addition')!
    const lines: DiffLine[] = [...mixedHunk.lines, deletion, deletion, addition, deletion, addition, addition]
    const spans = index('split', lines)
    const actual = visibleDiffRows(spans, 0, lines.length + DIFF_VIEWPORT.headerRows).filter(row => row.kind === 'split')
    expect(actual.length).toBeGreaterThan(0)
    expect(actual.map(row => [row.old, row.next])).toEqual([
      [lines[0], lines[0]],
      [lines[1], lines[2]],
      [lines[3], lines[3]],
      [lines[4], lines[6]],
      [lines[5], null],
      [lines[7], lines[8]],
      [null, lines[9]],
    ])
  })

  it('locates the end of a large hunk by span offsets and returns only requested rows', () => {
    const lines = Array.from({ length: 100_000 }, (_, number) => ({ ...mixedHunk.lines[0]!, oldLineno: number + 1, newLineno: number + 1 }))
    const spans = index('unified', lines)
    const total = lines.length + DIFF_VIEWPORT.headerRows
    const rows = visibleDiffRows(spans, total - 5, total)
    expect(lines.length).toBeGreaterThan(rows.length)
    expect(rows).toHaveLength(5)
    expect(rows.at(-1)!.line).toBe(lines.at(-1))
    expect(rows.at(-1)!.index).toBe(total - 1)
  })

  it('keeps the correct hunk action header when the viewport includes the first source line', () => {
    const spans = index('unified')
    const rows = visibleDiffRows(spans, 0, DIFF_VIEWPORT.headerRows + 1)
    expect(rows).toHaveLength(2)
    expect(rows[0]).toMatchObject({ kind: 'header', index: 0, hunk: mixedHunk })
    expect(rows[1]!.line).toBe(mixedHunk.lines[0])
  })

  it.each(['unified', 'split'] as const)('finds the first matching source row in %s mode', mode => {
    const spans = index(mode)
    for (const [side, lineStart] of [['old', 9], ['new', 9], ['new', 10]] as const) {
      const expected = visibleDiffRows(spans, 0, spans.at(-1)!.start + spans.at(-1)!.count)
        .find(row => [row.line, row.old, row.next].some(line => line !== null
          && (line.newLineno !== null ? 'new' : 'old') === side
          && (line.newLineno ?? line.oldLineno) === lineStart))
      expect(expected).toBeDefined()
      expect(findDiffAnchorIndex(spans, { side, lineStart, lineEnd: lineStart })).toBe(expected!.index)
    }
    expect(findDiffAnchorIndex(spans, { side: 'old', lineStart: 10, lineEnd: 10 })).toBeNull()
  })

  it('finds expanded context before the hunk and keeps the earliest matching row', () => {
    const line = { ...mixedHunk.lines[0]!, oldLineno: 7, newLineno: 7 }
    const gaps = [{ id: 0, oldStart: 1, newStart: 1, count: 6, head: [line], tail: [line], loading: false, error: null, allowUp: true, allowDown: false }]
    const spans = [...diffSpans([mixedHunk], 'split', gaps)].filter((span): span is DiffSpan => span !== null && span.count > 0)
    expect(findDiffAnchorIndex(spans, { side: 'new', lineStart: 7, lineEnd: 8 })).toBe(0)
  })

  it.each(['unified', 'split'] as const)('skips preceding source spans when locating a late anchor in %s mode', mode => {
    const early = { ...mixedHunk, lines: mixedHunk.lines.map(line => ({ ...line, oldLineno: line.oldLineno === null ? null : line.oldLineno - 7, newLineno: line.newLineno === null ? null : line.newLineno - 7 })), oldStart: 1, newStart: 1 }
    const late = { ...mixedHunk, oldStart: 8, newStart: 8 }
    const spans = [...diffSpans([early, late], mode)].filter((span): span is DiffSpan => span !== null && span.count > 0)
    const unreadable = new Proxy(early.lines, { get(target, property) {
      if (property !== 'length') throw new Error('Earlier source lines must not be read')
      return target.length
    } })
    const indexed = spans.map(span => span.hunk === early ? { ...span, hunk: { ...early, lines: unreadable } } : span)
    const target = indexed.filter(span => span.hunk === late && span.kind === mode).at(-1)
    expect(target).toBeDefined()
    expect(findDiffAnchorIndex(indexed, { side: 'new', lineStart: 10, lineEnd: 10 })).toBe(target!.start + target!.count - 1)
  })
})
