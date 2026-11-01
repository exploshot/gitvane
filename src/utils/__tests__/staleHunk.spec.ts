import { describe, expect, it, vi } from 'vitest'

import { diffFile, mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { STALE_HUNK_COPY, STALE_HUNK_ERROR_CODE, STALE_HUNK_REASON } from '@/constants/staging'
import { applyWithStaleRefresh, resolveRefreshedHunk } from '@/utils/staleHunk'
import type { RefreshedHunk, StaleHunkSource } from '@/utils/staleHunk'
import type { DiffFile, DiffHunk } from '@/types/generated/bindings'

const PATH = 'after.ts'
const SHIFTED_START = 40
const source: StaleHunkSource = {
  path: PATH, hunk: mixedHunk, selection: { id: 'old-id', lines: { kind: 'wholeHunk' } },
}

function hunkWith(id: string | null, overrides: Partial<DiffHunk> = {}): DiffHunk {
  return { ...mixedHunk, selection: id === null ? null : { id, lines: { kind: 'wholeHunk' } }, ...overrides }
}

function fileWith(...hunks: DiffHunk[]): DiffFile {
  return { ...diffFile, hunks }
}

describe('resolveRefreshedHunk', () => {
  it('refuses a matching change when its old-file position shifts', () => {
    const shifted = hunkWith('new-id', { oldStart: SHIFTED_START, newStart: SHIFTED_START })
    expect(resolveRefreshedHunk([fileWith(shifted)], source)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged,
    })
  })

  it('finds the same change after the workdir position shifts', () => {
    const shifted = hunkWith('new-id', { newStart: SHIFTED_START })
    expect(resolveRefreshedHunk([fileWith(shifted)], source)).toEqual({
      kind: 'resolved', selection: { id: 'new-id', lines: { kind: 'wholeHunk' } },
    })
  })

  it('remaps selected line indexes by changed-line ordinal when context differs', () => {
    const leadingContext = { ...mixedHunk.lines[0]! }
    const next = hunkWith('new-id', { lines: [leadingContext, leadingContext, ...mixedHunk.lines.slice(1)] })
    const lineSource: StaleHunkSource = { ...source, selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [2] } } }
    expect(resolveRefreshedHunk([fileWith(next)], lineSource)).toEqual({
      kind: 'resolved', selection: { id: 'new-id', lines: { kind: 'lines', lineIndices: [3] } },
    })
  })

  it('refuses a selected line when its change block gains another line', () => {
    const added = { ...mixedHunk.lines[2]!, content: 'another change\n', rawContent: [110] }
    const next = hunkWith('new-id', { lines: [...mixedHunk.lines.slice(0, 2), added, ...mixedHunk.lines.slice(2)] })
    const lineSource: StaleHunkSource = { ...source, selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [2] } } }
    expect(resolveRefreshedHunk([fileWith(next)], lineSource)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged,
    })
  })

  it('preserves a selected line when a separate change block is added', () => {
    const added = { ...mixedHunk.lines[2]!, content: 'another change\n', rawContent: [110] }
    const next = hunkWith('new-id', { lines: [...mixedHunk.lines, added] })
    const lineSource: StaleHunkSource = { ...source, selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [2] } } }
    expect(resolveRefreshedHunk([fileWith(next)], lineSource)).toEqual({
      kind: 'resolved', selection: { id: 'new-id', lines: { kind: 'lines', lineIndices: [2] } },
    })
  })

  it('refuses an edited selected addition replaced by equal text at the same anchor', async () => {
    const selected = { ...mixedHunk.lines[2]!, content: 'A\n', rawContent: [65, 10] }
    const rewritten = { ...selected, content: 'C\n', rawContent: [67, 10] }
    const previous = hunkWith('old-id', { lines: [...mixedHunk.lines.slice(0, 2), selected, mixedHunk.lines[3]!] })
    const next = hunkWith('new-id', { lines: [...previous.lines.slice(0, 2), rewritten,
      { ...selected, newLineno: 10 }, previous.lines[3]!] })
    const lineSource: StaleHunkSource = { ...source, hunk: previous,
      selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [2] } } }
    const refreshed = resolveRefreshedHunk([fileWith(next)], lineSource)
    expect(refreshed).toEqual({ kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged })
    const apply = vi.fn().mockResolvedValue({ status: 'error', error: { code: STALE_HUNK_ERROR_CODE, message: 'stale' } })
    const result = await applyWithStaleRefresh(lineSource, apply, async () => refreshed)
    expect(apply).toHaveBeenCalledTimes(1)
    expect(result).toEqual({ status: 'error', error: { code: STALE_HUNK_ERROR_CODE,
      message: STALE_HUNK_COPY[STALE_HUNK_REASON.hunkChanged](PATH) } })
  })

  it('refuses a whole hunk whose changes move to another old-file anchor', () => {
    const next = hunkWith('new-id', { lines: [mixedHunk.lines[0]!, mixedHunk.lines[3]!,
      { ...mixedHunk.lines[1]!, oldLineno: 11 }, { ...mixedHunk.lines[2]!, newLineno: 11 }] })
    expect(resolveRefreshedHunk([fileWith(next)], source)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged,
    })
  })

  it('reports an ambiguous selected line when it appears twice in the refreshed hunk', () => {
    const next = hunkWith('new-id', { lines: [...mixedHunk.lines.slice(0, 3), mixedHunk.lines[2]!, mixedHunk.lines[3]!] })
    const lineSource: StaleHunkSource = { ...source, selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [2] } } }
    expect(resolveRefreshedHunk([fileWith(next)], lineSource)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.ambiguous,
    })
  })

  it('refuses a duplicate addition when the selected occurrence was edited', () => {
    const repeated = mixedHunk.lines[2]!
    const previous = hunkWith('old-id', { lines: [...mixedHunk.lines.slice(0, 3), repeated, mixedHunk.lines[3]!] })
    const rewritten = { ...repeated, content: 'rewritten\n', rawContent: [119] }
    const next = hunkWith('new-id', { lines: [...previous.lines.slice(0, 3), rewritten, previous.lines[4]!] })
    const lineSource: StaleHunkSource = { ...source, hunk: previous,
      selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [3] } } }
    expect(resolveRefreshedHunk([fileWith(next)], lineSource)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.ambiguous,
    })
  })

  it('refuses to choose between unchanged duplicate additions', () => {
    const repeated = mixedHunk.lines[2]!
    const previous = hunkWith('old-id', { lines: [...mixedHunk.lines.slice(0, 3), repeated, mixedHunk.lines[3]!] })
    const next = hunkWith('new-id', { lines: [mixedHunk.lines[0]!, ...previous.lines] })
    const lineSource: StaleHunkSource = { ...source, hunk: previous,
      selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [3] } } }
    expect(resolveRefreshedHunk([fileWith(next)], lineSource)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.ambiguous,
    })
  })

  it('refuses equal duplicate counts after an occurrence is edited and replaced', () => {
    const repeated = mixedHunk.lines[2]!
    const previous = hunkWith('old-id', { lines: [...mixedHunk.lines.slice(0, 3), repeated, mixedHunk.lines[3]!] })
    const rewritten = { ...repeated, content: 'rewritten\n', rawContent: [119] }
    const next = hunkWith('new-id', { lines: [...previous.lines.slice(0, 3), rewritten, repeated, previous.lines[4]!] })
    const lineSource: StaleHunkSource = { ...source, hunk: previous,
      selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [3] } } }
    expect(resolveRefreshedHunk([fileWith(next)], lineSource)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.ambiguous,
    })
  })

  it('refuses an identical selected line in another hunk after the source line changes', () => {
    const edited = hunkWith('edited-id', { lines: mixedHunk.lines.map(line => line.origin === 'addition'
      ? { ...line, content: 'rewritten\n', rawContent: [119] } : line) })
    const unrelated = hunkWith('unrelated-id', { oldStart: SHIFTED_START, newStart: SHIFTED_START })
    const lineSource: StaleHunkSource = { ...source, selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [2] } } }
    expect(resolveRefreshedHunk([fileWith(edited, unrelated)], lineSource)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged,
    })
  })

  it('refuses a matching line at a different old-file anchor in the same hunk', () => {
    const rewritten = { ...mixedHunk.lines[2]!, content: 'rewritten\n', rawContent: [119] }
    const relocated = { ...mixedHunk.lines[2]!, newLineno: 11 }
    const next = hunkWith('new-id', { lines: [...mixedHunk.lines.slice(0, 2), rewritten,
      mixedHunk.lines[3]!, relocated] })
    const lineSource: StaleHunkSource = { ...source, selection: { id: 'old-id', lines: { kind: 'lines', lineIndices: [2] } } }
    expect(resolveRefreshedHunk([fileWith(next)], lineSource)).toEqual({
      kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged,
    })
  })

  it('reports the file as gone when the refreshed diff lacks it', () => {
    expect(resolveRefreshedHunk([], source)).toEqual({ kind: 'unresolved', reason: STALE_HUNK_REASON.fileGone })
  })

  it('reports an edited hunk as changed', () => {
    const edited = hunkWith('new-id', { lines: mixedHunk.lines.map(line => line.origin === 'deletion' ? { ...line, content: 'other\n' } : line) })
    expect(resolveRefreshedHunk([fileWith(edited)], source)).toEqual({ kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged })
  })

  it('refuses to guess between identical hunks', () => {
    expect(resolveRefreshedHunk([fileWith(hunkWith('a'), hunkWith('b'))], source))
      .toEqual({ kind: 'unresolved', reason: STALE_HUNK_REASON.ambiguous })
  })

  it('reports a matching hunk without a selection', () => {
    expect(resolveRefreshedHunk([fileWith(hunkWith(null))], source))
      .toEqual({ kind: 'unresolved', reason: STALE_HUNK_REASON.unselectable })
  })
})

describe('applyWithStaleRefresh', () => {
  const stale = { status: 'error', error: { code: STALE_HUNK_ERROR_CODE, message: 'stale' } } as const
  const resolved: RefreshedHunk = { kind: 'resolved', selection: { id: 'new-id', lines: { kind: 'wholeHunk' } } }

  it('applies once and never refreshes when the first attempt succeeds', async () => {
    const apply = vi.fn().mockResolvedValue({ status: 'ok', data: null })
    const refresh = vi.fn()
    await applyWithStaleRefresh(source, apply, refresh)
    expect(apply).toHaveBeenCalledTimes(1)
    expect(refresh).not.toHaveBeenCalled()
  })

  it('refreshes after a stale refusal and retries once with the new selection', async () => {
    const apply = vi.fn().mockResolvedValueOnce(stale).mockResolvedValueOnce({ status: 'ok', data: null })
    const result = await applyWithStaleRefresh(source, apply, async () => resolved)
    expect(result).toEqual({ status: 'ok', data: null })
    expect(apply).toHaveBeenNthCalledWith(2, resolved.kind === 'resolved' ? resolved.selection : null)
  })

  it('returns the specific unresolved reason without a second attempt', async () => {
    const apply = vi.fn().mockResolvedValue(stale)
    const result = await applyWithStaleRefresh(source, apply,
      async () => ({ kind: 'unresolved', reason: STALE_HUNK_REASON.fileGone }))
    expect(apply).toHaveBeenCalledTimes(1)
    expect(result).toEqual({ status: 'error', error: { code: STALE_HUNK_ERROR_CODE,
      message: STALE_HUNK_COPY[STALE_HUNK_REASON.fileGone](PATH) } })
  })

  it('stops after one retry when the new selection is also stale', async () => {
    const apply = vi.fn().mockResolvedValue(stale)
    const result = await applyWithStaleRefresh(source, apply, async () => resolved)
    expect(apply).toHaveBeenCalledTimes(2)
    expect(result).toEqual({ status: 'error', error: { code: STALE_HUNK_ERROR_CODE,
      message: STALE_HUNK_COPY[STALE_HUNK_REASON.persistent](PATH) } })
  })

  it('returns a busy refresh to the staging lease retry', async () => {
    const apply = vi.fn().mockResolvedValue(stale)
    const busy = { code: 'repository_scope_busy', message: 'Repository busy' } as const
    const result = await applyWithStaleRefresh(source, apply, async () => ({ kind: 'busy', error: busy }))
    expect(apply).toHaveBeenCalledTimes(1)
    expect(result).toEqual({ status: 'error', error: busy })
  })
})
