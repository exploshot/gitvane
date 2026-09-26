import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, watch } from 'vue'
import type { EffectScope } from 'vue'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { useDiffFileStats } from '@/composables/useDiffFileStats'
import { DIFF_FILE_STATS } from '@/constants/diffFileStats'
import type { DiffFileStats, DiffFileSummary, IpcError, Result } from '@/types/generated/bindings'

const { getDiffFileStats } = vi.hoisted(() => ({ getDiffFileStats: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getDiffFileStats } }))

type Pending = { paths: string[]; resolve: (result: Result<DiffFileStats[], IpcError>) => void; settled: boolean }
let pending: Pending[] = []
let scopes: EffectScope[] = []

beforeEach(() => {
  vi.useFakeTimers()
  pending = []
  scopes = []
  getDiffFileStats.mockReset()
  getDiffFileStats.mockImplementation((_repo: string, _target: unknown, paths: string[]) => new Promise<Result<DiffFileStats[], IpcError>>(resolve => {
    pending.push({ paths, resolve, settled: false })
  }))
})

afterEach(async () => {
  for (const scope of scopes) scope.stop()
  for (const request of pending.filter(entry => !entry.settled)) settle(request)
  await vi.runAllTimersAsync()
  vi.useRealTimers()
})

function scan() {
  const scope = effectScope()
  scopes.push(scope)
  let counts!: ReturnType<typeof useDiffFileStats>
  scope.run(() => { counts = useDiffFileStats() })
  return counts
}
function entries(size: number): DiffFileSummary[] {
  return Array.from({ length: size }, (_, index) => ({ oldPath: null, newPath: `file-${index}.ts`, status: 'added' as const, identity: `blob-${index}` }))
}
function settle(request: Pending, result?: Result<DiffFileStats[], IpcError>): void {
  request.settled = true
  request.resolve(result ?? { status: 'ok', data: request.paths.map(path => ({ kind: 'ready', path, additions: 12, deletions: 3, binary: false, oldBytes: 120, newBytes: 180 })) })
}

describe('progressive diff counts', () => {
  it('counts 851 files in bounded parallel batches and prioritizes visible rows', async () => {
    const counts = scan()
    counts.start('/repo', { kind: 'workdirToIndex' }, entries(851))
    counts.prioritize(['file-850.ts', 'file-849.ts'])
    expect(counts.stats.value).toEqual({})
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(DIFF_FILE_STATS.workers)
    expect(pending[0].paths.slice(0, 2)).toEqual(['file-850.ts', 'file-849.ts'])
    expect(pending.every(request => request.paths.length <= DIFF_FILE_STATS.batchSize)).toBe(true)
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(Object.keys(counts.stats.value)).toHaveLength(DIFF_FILE_STATS.batchSize)
    while (pending.some(request => !request.settled)) {
      const active = pending.filter(request => !request.settled)
      expect(active.length).toBeLessThanOrEqual(DIFF_FILE_STATS.workers)
      for (const request of active) settle(request)
      await vi.advanceTimersByTimeAsync(0)
    }
    expect(Object.keys(counts.stats.value)).toHaveLength(851)
    expect(pending.flatMap(request => request.paths)).toHaveLength(851)
    expect(pending.every(request => request.paths.length <= DIFF_FILE_STATS.batchSize)).toBe(true)
  })

  it('keeps the stats record while successive batches arrive', async () => {
    const counts = scan()
    const observed: number[] = []
    watch(counts.stats, value => observed.push(Object.keys(value).length), { flush: 'sync' })
    counts.start('/repo', { kind: 'workdirToIndex' }, entries(DIFF_FILE_STATS.batchSize + 1))
    await vi.advanceTimersByTimeAsync(0)
    const record = counts.stats.value
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value).toBe(record)
    expect(Object.keys(record)).toHaveLength(DIFF_FILE_STATS.batchSize)
    settle(pending[1])
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value).toBe(record)
    expect(Object.keys(record)).toHaveLength(DIFF_FILE_STATS.batchSize + 1)
    expect(observed).toEqual([0, DIFF_FILE_STATS.batchSize, DIFF_FILE_STATS.batchSize + 1])
  })

  it('keeps stats for a file named __proto__ through refresh', async () => {
    const counts = scan()
    const file: DiffFileSummary = { oldPath: null, newPath: '__proto__', status: 'added', identity: 'proto-content' }
    counts.start('/repo', { kind: 'workdirToIndex' }, [file])
    await vi.advanceTimersByTimeAsync(0)
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(Object.keys(counts.stats.value)).toEqual(['__proto__'])
    expect(Object.hasOwn(counts.stats.value, '__proto__')).toBe(true)
    const previous = counts.stats.value['__proto__']
    counts.invalidate()
    counts.start('/repo', { kind: 'workdirToIndex' }, [file], () => true, true)
    expect(Object.keys(counts.stats.value)).toEqual(['__proto__'])
    expect(counts.stats.value['__proto__']).toBe(previous)
  })

  it('limits all scans together and rejects old generations before scheduling replacement work', async () => {
    const first = scan()
    const second = scan()
    first.start('/first', { kind: 'workdirToIndex' }, entries(100))
    second.start('/second', { kind: 'indexToHead' }, entries(2))
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(2)
    first.stop()
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(getDiffFileStats).toHaveBeenLastCalledWith('/second', { kind: 'indexToHead' }, ['file-0.ts', 'file-1.ts'])
    expect(first.stats.value).toEqual({})
    for (const request of pending.filter(entry => !entry.settled)) settle(request)
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(3)
    expect(first.stats.value).toEqual({})
    expect(Object.keys(second.stats.value)).toHaveLength(2)
  })

  it('pauses new batches for selected detail and retains hydrated counts over an older scan', async () => {
    const counts = scan()
    counts.start('/repo', { kind: 'workdirToIndex' }, [{ ...diffFile, identity: 'selected-content' }])
    counts.pause()
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(0)
    counts.resume()
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(1)
    counts.hydrate(diffFile)
    const hydrated = counts.stats.value['after.ts']
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value['after.ts']).toEqual(hydrated)
    expect(counts.stats.value['after.ts']).not.toMatchObject({ additions: 12, deletions: 3 })
  })

  it('shows unavailable counts for malformed responses and stops a superseded target', async () => {
    const counts = scan()
    let current = true
    counts.start('/repo', { kind: 'workdirToIndex' }, entries(100), () => current)
    await vi.advanceTimersByTimeAsync(0)
    settle(pending[0], { status: 'ok', data: [] })
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value['file-0.ts']).toEqual({ kind: 'unavailable', path: 'file-0.ts', reason: DIFF_FILE_STATS.invalid })
    current = false
    for (const request of pending.filter(entry => !entry.settled)) settle(request)
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value).toEqual({})
    expect(pending).toHaveLength(3)
  })
  it('reuses retained counts during refresh, counts only new paths, and removes vanished paths', async () => {
    const counts = scan()
    counts.start('/repo', { kind: 'workdirToIndex' }, entries(2))
    await vi.advanceTimersByTimeAsync(0)
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    const previous = counts.stats.value
    counts.invalidate()
    expect(counts.stats.value).toBe(previous)
    expect([...counts.updating.value]).toEqual(['file-0.ts', 'file-1.ts'])
    counts.start('/repo', { kind: 'workdirToIndex' }, entries(3).filter(entry => entry.newPath !== 'file-1.ts'), () => true, true)
    expect(counts.stats.value['file-0.ts']).toBe(previous['file-0.ts'])
    expect(counts.stats.value['file-1.ts']).toBeUndefined()
    expect(counts.updating.value.size).toBe(0)
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(2)
    expect(pending[1].paths).toEqual(['file-2.ts'])
    settle(pending[1], { status: 'ok', data: [{ kind: 'ready', path: 'file-2.ts', additions: 7, deletions: 1, binary: false, oldBytes: 70, newBytes: 130 }] })
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value['file-0.ts']).toBe(previous['file-0.ts'])
    expect(counts.stats.value['file-2.ts']).toMatchObject({ additions: 7, deletions: 1 })
    expect(counts.updating.value.size).toBe(0)
  })

  it('does not recount a hydrated path after refresh and still accepts a newer selected body', async () => {
    const counts = scan()
    counts.start('/repo', { kind: 'workdirToIndex' }, [{ ...diffFile, identity: 'selected-content' }])
    await vi.advanceTimersByTimeAsync(0)
    counts.hydrate(diffFile)
    const previous = counts.stats.value['after.ts']
    counts.invalidate()
    counts.start('/repo', { kind: 'workdirToIndex' }, [{ ...diffFile, identity: 'selected-content' }], () => true, true)
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(1)
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value['after.ts']).toBe(previous)
    expect(counts.updating.value.has('after.ts')).toBe(false)
    counts.hydrate({ ...diffFile, binary: true, hunks: [] })
    expect(counts.updating.value.has('after.ts')).toBe(false)
    expect(counts.stats.value['after.ts']).toMatchObject({ binary: true, additions: 0, deletions: 0 })
  })

  it('makes no stats request when every path is preserved on the same target', async () => {
    const counts = scan()
    counts.start('/repo', { kind: 'indexToHead' }, entries(2))
    await vi.advanceTimersByTimeAsync(0)
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    const previous = counts.stats.value
    counts.start('/repo', { kind: 'indexToHead' }, entries(2), () => true, true)
    expect(counts.stats.value).toEqual(previous)
    expect(counts.updating.value.size).toBe(0)
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(1)
  })

  it('retries an unavailable result when the file identity is unchanged', async () => {
    const counts = scan()
    const files = entries(1)
    counts.start('/repo', { kind: 'workdirToIndex' }, files)
    await vi.advanceTimersByTimeAsync(0)
    settle(pending[0], { status: 'ok', data: [{ kind: 'unavailable', path: 'file-0.ts', reason: 'temporary failure' }] })
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value['file-0.ts']).toMatchObject({ kind: 'unavailable' })
    counts.invalidate()
    counts.start('/repo', { kind: 'workdirToIndex' }, files, () => true, true)
    expect(counts.stats.value['file-0.ts']).toBeUndefined()
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(2)
    expect(pending[1].paths).toEqual(['file-0.ts'])
    settle(pending[1])
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value['file-0.ts']).toMatchObject({ kind: 'ready', additions: 12 })
  })

  it('recounts a file whose content changes at the same path', async () => {
    const counts = scan()
    const original = entries(1)
    counts.start('/repo', { kind: 'workdirToIndex' }, original)
    await vi.advanceTimersByTimeAsync(0)
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value['file-0.ts']).toMatchObject({ additions: 12, deletions: 3 })
    counts.invalidate()
    counts.start('/repo', { kind: 'workdirToIndex' }, [{ ...original[0]!, identity: 'edited-blob' }], () => true, true)
    expect(counts.stats.value['file-0.ts']).toBeUndefined()
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(2)
    expect(pending[1].paths).toEqual(['file-0.ts'])
    settle(pending[1], { status: 'ok', data: [{ kind: 'ready', path: 'file-0.ts', additions: 5, deletions: 2, binary: false, oldBytes: 120, newBytes: 200 }] })
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value['file-0.ts']).toMatchObject({ additions: 5, deletions: 2 })
  })

  it('clears counts and discards an old batch when switching between two root commits', async () => {
    const counts = scan()
    const oldTarget = { kind: 'emptyTreeToTree' as const, newSha: 'first-root' }
    const newTarget = { kind: 'emptyTreeToTree' as const, newSha: 'second-root' }
    counts.start('/repo', oldTarget, entries(1))
    await vi.advanceTimersByTimeAsync(0)
    counts.hydrate({ ...diffFile, oldPath: null, newPath: 'file-0.ts' })
    expect(Object.keys(counts.stats.value)).toHaveLength(1)
    counts.start('/repo', newTarget, entries(1), () => true, true)
    expect(counts.stats.value).toEqual({})
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(2)
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(counts.stats.value).toEqual({})
    settle(pending[1])
    await vi.advanceTimersByTimeAsync(0)
    expect(getDiffFileStats).toHaveBeenLastCalledWith('/repo', newTarget, ['file-0.ts'])
    expect(Object.keys(counts.stats.value)).toHaveLength(1)
  })

  it.each([
    { repository: '/other', target: { kind: 'workdirToIndex' as const } },
    { repository: '/repo', target: { kind: 'indexToHead' as const } },
    { repository: '/repo', target: { kind: 'treeToTree' as const, oldSha: 'old', newSha: 'new' } },
  ])('never preserves counts across a different repository or comparison: %j', async ({ repository, target }) => {
    const counts = scan()
    counts.start('/repo', { kind: 'workdirToIndex' }, entries(1))
    await vi.advanceTimersByTimeAsync(0)
    settle(pending[0])
    await vi.advanceTimersByTimeAsync(0)
    expect(Object.keys(counts.stats.value)).toHaveLength(1)
    counts.start(repository, target, entries(1), () => true, true)
    expect(counts.stats.value).toEqual({})
    expect(counts.updating.value.size).toBe(0)
  })

})
