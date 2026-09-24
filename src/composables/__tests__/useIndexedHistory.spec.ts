import { useHistoryProgressStore } from '@/stores/historyProgress'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { computed, effectScope, nextTick, ref } from 'vue'

import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { INDEX_CACHE_LIMIT, INDEX_LAYOUT_POLL_MS, INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT, logicalScroll, physicalScroll, pruneIndexCache, useIndexedHistory, useIndexedScrollAnchor } from '@/composables/useIndexedHistory'
import type { CommitNode, GraphSeedFilter } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getCommitRange: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
beforeEach(() => { setActivePinia(createPinia()); vi.useFakeTimers(); vi.resetAllMocks() })
afterEach(() => { vi.useRealTimers() })

it('maps the complete million-row scroll track through CSS-safe physical coordinates', () => {
  const count = 1_000_000
  const viewport = 560
  const target = 500_000 * INDEX_ROW_HEIGHT
  expect(count * INDEX_ROW_HEIGHT).toBeGreaterThan(INDEX_TRACK_LIMIT)
  const physical = physicalScroll(target, count, viewport)
  expect(physical).toBeLessThan(INDEX_TRACK_LIMIT)
  expect(logicalScroll(physical, count, viewport)).toBeCloseTo(target)
  expect(logicalScroll(INDEX_TRACK_LIMIT - viewport, count, viewport)).toBe(count * INDEX_ROW_HEIGHT - viewport)
})

it('evicts distant cached rows and preserves the visible prefetch neighborhood', () => {
  const cache = new Map<number, CommitNode>()
  for (let index = 0; index < 7000; index += 1) cache.set(index, childCommit)
  expect(cache.size).toBeGreaterThan(INDEX_CACHE_LIMIT)
  pruneIndexCache(cache, 6000)
  expect(cache.size).toBe(1060)
  for (let index = 5500; index < 6500; index += 1) expect(cache.has(index)).toBe(true)
  expect(cache.has(0)).toBe(false)
})

describe('indexed requests', () => {
  it('refreshes settled pinned rows when later indexed commits resolve edges', async () => {
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'growing-pin', indexedCount: 1, totalCount: 2, isComplete: false } })
    commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { snapshot: 'growing-pin', indexedCount: 2, totalCount: 2, isComplete: false } })
    const edge = { parentSha: childCommit.sha, parentLane: 0, parentRow: 1 }
    commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: {
      snapshot, start, indexedCount: count, isComplete: false, layoutPending: false,
      nodes: Array.from({ length: count }, () => childCommit),
      layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: count > 1 && row === 0 ? [edge] : [] })),
    } }))
    const scope = effectScope()
    const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null), ref(childCommit.sha)))!
    await vi.advanceTimersByTimeAsync(32)
    expect(history.layoutPending.value).toBe(false)
    expect(history.layout.value.get(0)?.edges).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(300)
    expect(history.layout.value.get(0)?.edges).toEqual([edge])
    expect(history.layoutPending.value).toBe(false)
    scope.stop()
  })
  it('refetches covered pinned rows when their later edges become final', async () => {
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'edges', indexedCount: 1, totalCount: 1, isComplete: true } })
    const edge = { parentSha: childCommit.sha, parentLane: 0, parentRow: 1 }
    commands.getCommitRange.mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'edges', start: 0, indexedCount: 1, isComplete: true, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }], layoutPending: true } })
      .mockResolvedValue({ status: 'ok', data: { snapshot: 'edges', start: 0, indexedCount: 1, isComplete: true, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [edge] }], layoutPending: false } })
    const scope = effectScope()
    const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null), ref(childCommit.sha)))!
    await vi.advanceTimersByTimeAsync(32)
    expect(history.nodes.value.size).toBe(1)
    expect(history.layout.value.get(0)?.edges).toHaveLength(0)
    expect(history.layoutPending.value).toBe(true)
    await vi.advanceTimersByTimeAsync(INDEX_LAYOUT_POLL_MS + 32)
    expect(commands.getCommitRange).toHaveBeenCalledTimes(2)
    expect(history.layout.value.get(0)?.edges).toEqual([edge])
    expect(history.layoutPending.value).toBe(false)
    scope.stop()
  })
  it('shows pending layout as loading and promptly polls without an error', async () => {
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'pending', indexedCount: 1, totalCount: 1, isComplete: true } })
    commands.getCommitRange.mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'pending', start: 0, indexedCount: 1, isComplete: true, nodes: [], layout: [], layoutPending: true } })
      .mockResolvedValue({ status: 'ok', data: { snapshot: 'pending', start: 0, indexedCount: 1, isComplete: true, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }], layoutPending: false } })
    const scope = effectScope()
    const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null), ref(childCommit.sha)))!
    await vi.advanceTimersByTimeAsync(32)
    expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
    expect(history.layoutPending.value).toBe(true)
    expect(history.error.value).toBeNull()
    expect(history.nodes.value.size).toBe(0)
    await vi.advanceTimersByTimeAsync(INDEX_LAYOUT_POLL_MS + 32)
    expect(commands.getCommitRange).toHaveBeenCalledTimes(2)
    expect(history.layoutPending.value).toBe(false)
    expect(history.nodes.value.size).toBe(1)
    expect(history.error.value).toBeNull()
    scope.stop()
  })
  it('coalesces a full-track scrub and prioritizes visible rows before bounded prefetch', async () => {
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'one', indexedCount: 1_000_000, totalCount: null, isComplete: true } })
    commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 1_000_000, isComplete: true, nodes: Array.from({ length: count }, () => childCommit), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
    const scope = effectScope()
    const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab-one'), ref<GraphSeedFilter | null>(null)))!
    await nextTick()
    history.request(1000, 60); history.request(300000, 60); history.request(500000, 60)
    await vi.advanceTimersByTimeAsync(80)
    expect(commands.getCommitRange).toHaveBeenCalledTimes(3)
    expect(commands.getCommitRange).toHaveBeenNthCalledWith(1, '/repo', 'one', 500000, 60, null)
    expect(commands.getCommitRange).toHaveBeenNthCalledWith(2, '/repo', 'one', 499500, 500, null)
    expect(commands.getCommitRange).toHaveBeenNthCalledWith(3, '/repo', 'one', 500060, 500, null)
    expect(history.nodes.value.has(500000)).toBe(true)
    expect(history.nodes.value.size).toBeLessThanOrEqual(INDEX_CACHE_LIMIT)
    scope.stop()
  })

  it('drops a prior tab range response after context changes', async () => {
    let resolveOld: (value: unknown) => void = () => { throw new Error('range did not start') }
    const old = new Promise(resolve => { resolveOld = resolve })
    commands.getCommitIndexStatus.mockImplementation(async (path) => ({ status: 'ok', data: { snapshot: path, indexedCount: 100, totalCount: null, isComplete: true } }))
    commands.getCommitRange.mockImplementation((path, snapshot, start, count) => path === '/old' ? old : Promise.resolve({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 100, isComplete: true, nodes: Array.from({ length: count }, () => ({ ...childCommit, summary: 'new context' })), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
    const scope = effectScope()
    const path = ref('/old')
    const history = scope.run(() => useIndexedHistory(path, ref('tab'), ref<GraphSeedFilter | null>(null)))!
    await vi.advanceTimersByTimeAsync(32)
    expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
    path.value = '/new'
    await vi.advanceTimersByTimeAsync(32)
    resolveOld({ status: 'ok', data: { snapshot: '/old', start: 0, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
    await nextTick(); await nextTick()
    expect(history.snapshot.value).toBe('/new')
    expect(history.nodes.value.get(0)?.summary).toBe('new context')
    scope.stop()
  })
})


it('evicts an old viewport even before the hard cache limit is reached', () => {
  const cache = new Map<number, CommitNode>()
  for (let index = 0; index < 1024; index += 1) cache.set(index, childCommit)
  for (let index = 499500; index < 500524; index += 1) cache.set(index, childCommit)
  expect(cache.size).toBe(2048)
  pruneIndexCache(cache, 500000, 60)
  expect(cache.size).toBe(1024)
  expect(cache.has(500000)).toBe(true)
  expect(cache.has(0)).toBe(false)
})


it('automatically recovers a transient index refusal with nonempty range data', async () => {
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'previous history index is stopping; retry shortly' } })
    .mockResolvedValue({ status: 'ok', data: { snapshot: 'recovered', indexedCount: 1, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'recovered', start: 0, indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(350)
  expect(commands.getCommitIndexStatus).toHaveBeenNthCalledWith(1, '/repo', null, false)
  expect(commands.getCommitIndexStatus).toHaveBeenNthCalledWith(2, '/repo', null, false)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
  expect(history.error.value).toBeNull()
  expect(history.nodes.value.size).toBe(1)
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  scope.stop()
})

it('backs off failed indexing and automatically recovers without a button', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'Index still unavailable' } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(10000)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(4)
  expect(history.error.value).toBe('Index still unavailable')
  await vi.advanceTimersByTimeAsync(10000)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(4)
  await vi.advanceTimersByTimeAsync(15000)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(5)
  expect(commands.getCommitIndexStatus).toHaveBeenLastCalledWith('/repo', null, true)
  scope.stop()
})


it('only explicitly retries a failed backend index after automatic polling and context restart', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'Index failed' } })
  const scope = effectScope()
  const context = ref('tab-one')
  const history = scope.run(() => useIndexedHistory(ref('/repo'), context, ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(10000)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(4)
  context.value = 'tab-two'
  await vi.advanceTimersByTimeAsync(10000)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(8)
  for (const call of commands.getCommitIndexStatus.mock.calls) expect(call).toEqual(['/repo', null, false])
  expect(history.error.value).toBe('Index failed')
  commands.getCommitIndexStatus
    .mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'retried', indexedCount: 1, totalCount: null, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { snapshot: 'retried', indexedCount: 1, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'retried', start: 0, indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  history.retry()
  await vi.advanceTimersByTimeAsync(350)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(9)
  expect(commands.getCommitIndexStatus).toHaveBeenNthCalledWith(9, '/repo', null, true)
  expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(1)
  expect(commands.getCommitIndexProgress).toHaveBeenCalledWith('/repo', 'retried')
  expect(history.error.value).toBeNull()
  expect(history.nodes.value.size).toBe(1)
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  scope.stop()
})


it('preserves the visible logical position through live indexing batches without changing thumb scrubs', async () => {
  commands.getCommitIndexStatus
    .mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'growing', indexedCount: 200000, totalCount: null, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'growing', indexedCount: 210000, totalCount: null, isComplete: false } })
    .mockResolvedValue({ status: 'ok', data: { snapshot: 'growing', indexedCount: 220000, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 220000, isComplete: true, nodes: Array.from({ length: count }, () => childCommit), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
  const scope = effectScope()
  const scroll = ref(0)
  const viewport = ref(560)
  const element = document.createElement('div')
  const history = scope.run(() => {
    const value = useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null))
    useIndexedScrollAnchor(value.indexedCount, viewport, scroll, ref<HTMLElement | null>(element))
    return value
  })!
  await vi.advanceTimersByTimeAsync(32)
  expect(history.nodes.value.size).toBeGreaterThan(0)
  const anchor = 150000 * INDEX_ROW_HEIGHT + 7
  scroll.value = physicalScroll(anchor, history.indexedCount.value, viewport.value)
  element.scrollTop = scroll.value
  history.request(150000, 60)
  await vi.advanceTimersByTimeAsync(300)
  expect(history.indexedCount.value).toBe(210000)
  expect(logicalScroll(scroll.value, history.indexedCount.value, viewport.value)).toBeCloseTo(anchor)
  expect(element.scrollTop).toBe(scroll.value)
  expect(history.nodes.value.has(150000)).toBe(true)
  await vi.advanceTimersByTimeAsync(300)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(2)
  expect(commands.getCommitIndexProgress).toHaveBeenLastCalledWith('/repo', 'growing')
  expect(history.indexedCount.value).toBe(220000)
  expect(history.isComplete.value).toBe(true)
  expect(logicalScroll(scroll.value, history.indexedCount.value, viewport.value)).toBeCloseTo(anchor)
  const scrub = 180000 * INDEX_ROW_HEIGHT
  scroll.value = physicalScroll(scrub, history.indexedCount.value, viewport.value)
  await nextTick()
  expect(logicalScroll(scroll.value, history.indexedCount.value, viewport.value)).toBeCloseTo(scrub)
  scope.stop()
})

it('fills visible rows from partial chunks before prefetch without requesting fulfilled prefixes', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'partial', indexedCount: 50, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 50, isComplete: true, nodes: Array.from({ length: Math.min(2, count) }, () => childCommit), layout: Array.from({ length: Math.min(2, count) }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  history.request(20, 6)
  await vi.advanceTimersByTimeAsync(1000)
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(1, '/repo', 'partial', 20, 6, null)
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(2, '/repo', 'partial', 22, 4, null)
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(3, '/repo', 'partial', 24, 2, null)
  expect(history.nodes.value.size).toBe(50)
  expect(history.error.value).toBeNull()
  const starts = commands.getCommitRange.mock.calls.map(call => call[2])
  expect(new Set(starts).size).toBe(starts.length)
  expect(starts.length).toBe(25)
  await vi.advanceTimersByTimeAsync(1000)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(25)
  scope.stop()
})

it('prioritizes a new viewport after an older partial response completes', async () => {
  let resolveOld: (value: unknown) => void = () => { throw new Error('old range not started') }
  const old = new Promise(resolve => { resolveOld = resolve })
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'same', indexedCount: 10000, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockImplementationOnce(() => old)
    .mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 10000, isComplete: true, nodes: Array.from({ length: count }, () => childCommit), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  history.request(5000, 6)
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  resolveOld({ status: 'ok', data: { snapshot: 'same', start: 0, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  await vi.advanceTimersByTimeAsync(80)
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(2, '/repo', 'same', 5000, 6, null)
  expect(history.nodes.value.has(5000)).toBe(true)
  expect(history.nodes.value.has(0)).toBe(false)
  expect(history.nodes.value.size).toBeLessThanOrEqual(INDEX_CACHE_LIMIT)
  scope.stop()
})

it('refuses an empty partial response without spinning requestAnimationFrame retries', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'empty', indexedCount: 10, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'empty', start: 0, nodes: [], layout: [] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(1000)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  expect(history.error.value).not.toBeNull()
  expect(history.nodes.value.size).toBe(0)
  scope.stop()
})


it('publishes existing poll progress and releases only its own repository context', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'progress', indexedCount: 25, totalCount: 100, isComplete: false } })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: { snapshot, start, indexedCount: 25, isComplete: false, layoutPending: false, nodes: Array.from({ length: count }, () => childCommit), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
  const scope = effectScope()
  const path = ref('/first')
  scope.run(() => useIndexedHistory(path, ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(80)
  const progress = useHistoryProgressStore()
  expect(progress.repositories['/first']?.indexedCount).toBe(25)
  expect(progress.repositories['/first']?.totalCount).toBe(100)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  path.value = '/second'
  await vi.advanceTimersByTimeAsync(80)
  expect(progress.repositories['/first']).toBeUndefined()
  expect(progress.repositories['/second']?.indexedCount).toBe(25)
  const replacement = Symbol('new scope')
  progress.claim('/second', replacement)
  progress.update('/second', replacement, 50, 100, false)
  scope.stop()
  expect(progress.repositories['/second']?.indexedCount).toBe(50)
  progress.release('/second', replacement)
  expect(Object.keys(progress.repositories)).toHaveLength(0)
})

it('does not replace its snapshot from a mismatched progress response', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'original', indexedCount: 0, totalCount: null, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { snapshot: 'other', indexedCount: 100, totalCount: null, isComplete: true } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(350)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(commands.getCommitIndexProgress).toHaveBeenCalledWith('/repo', 'original')
  expect(history.snapshot.value).toBe('original')
  expect(history.indexedCount.value).toBe(0)
  expect(history.error.value).toBe('Invalid history index status')
  scope.stop()
})

it('retains an unindexed viewport and hydrates it automatically as ingestion reaches it', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'growing', indexedCount: 10, totalCount: 10000, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { snapshot: 'growing', indexedCount: 5010, totalCount: 10000, isComplete: false } })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: 5010, isComplete: false, layoutPending: false, nodes: Array.from({ length: count }, (_, offset) => ({ ...childCommit, sha: (start + offset).toString(16).padStart(40, '0') })),
    layout: Array.from({ length: count }, (_, row) => ({ sha: (start + row).toString(16).padStart(40, '0'), row, lane: 0, edges: [] })),
  } }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(80)
  expect(history.nodes.value.size).toBe(10)
  expect(history.totalCount.value).toBe(10000)
  history.request(5000, 60)
  await vi.advanceTimersByTimeAsync(80)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  expect(history.nodes.value.has(5000)).toBe(false)
  expect(history.error.value).toBeNull()
  await vi.advanceTimersByTimeAsync(220)
  expect(commands.getCommitIndexProgress).toHaveBeenCalledWith('/repo', 'growing')
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(2, '/repo', 'growing', 5000, 10, null)
  expect(history.nodes.value.get(5000)?.sha).toBe((5000).toString(16).padStart(40, '0'))
  expect(history.nodes.value.size).toBeGreaterThan(0)
  expect(history.nodes.value.size).toBeLessThanOrEqual(INDEX_CACHE_LIMIT)
  expect(history.error.value).toBeNull()
  const calls = commands.getCommitRange.mock.calls
  expect(calls.length).toBeGreaterThan(1)
  expect(calls.every(([, , start, count]) => count > 0 && count <= 1024 && start + count <= 5010)).toBe(true)
  scope.stop()
})

it.each([undefined, -1, 1.5, Number.MAX_SAFE_INTEGER + 1, '100', 9])('rejects invalid declared total %s without exposing a false extent', async totalCount => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'bad-total', indexedCount: 10, totalCount, isComplete: false } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(80)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(history.error.value).toBe('Invalid history index status')
  expect(history.totalCount.value).toBeNull()
  expect(history.indexedCount.value).toBe(0)
  expect(commands.getCommitRange).not.toHaveBeenCalled()
  scope.stop()
})

it('rejects a completed population mismatch and resets the prior total on context change', async () => {
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'first', indexedCount: 0, totalCount: 10000, isComplete: false } })
    .mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'second', indexedCount: 10, totalCount: 20, isComplete: true } })
  const scope = effectScope()
  const context = ref('first')
  const history = scope.run(() => useIndexedHistory(ref('/repo'), context, ref<GraphSeedFilter | null>(null)))!
  await nextTick()
  expect(history.totalCount.value).toBe(10000)
  context.value = 'second'
  await nextTick(); await nextTick()
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
  expect(history.totalCount.value).toBeNull()
  expect(history.snapshot.value).toBeNull()
  expect(history.error.value).toBe('Invalid history index status')
  scope.stop()
})

it('accepts an exact empty population without inventing history rows', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'empty', indexedCount: 0, totalCount: 0, isComplete: true } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(80)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(history.totalCount.value).toBe(0)
  expect(history.isComplete.value).toBe(true)
  expect(history.error.value).toBeNull()
  expect(commands.getCommitRange).not.toHaveBeenCalled()
  scope.stop()
})

it('preserves a logical anchor when the exact total becomes known and ingestion continues', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'discovered', indexedCount: 200000, totalCount: null, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'discovered', indexedCount: 210000, totalCount: 1000000, isComplete: false } })
    .mockResolvedValue({ status: 'ok', data: { snapshot: 'discovered', indexedCount: 220000, totalCount: 1000000, isComplete: false } })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: { snapshot, start, indexedCount: 220000, isComplete: false, layoutPending: false, nodes: Array.from({ length: count }, () => childCommit), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
  const scope = effectScope()
  const scroll = ref(0), viewport = ref(560)
  const element = document.createElement('div')
  const state = scope.run(() => {
    const history = useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null))
    const count = computed(() => (history.totalCount.value ?? history.indexedCount.value) + 2)
    useIndexedScrollAnchor(count, viewport, scroll, ref<HTMLElement | null>(element))
    return { history, count }
  })!
  await vi.advanceTimersByTimeAsync(80)
  expect(state.history.nodes.value.size).toBeGreaterThan(0)
  const anchor = 150000 * INDEX_ROW_HEIGHT + 7
  scroll.value = physicalScroll(anchor, state.count.value, viewport.value)
  await vi.advanceTimersByTimeAsync(300)
  expect(state.history.totalCount.value).toBe(1000000)
  expect(state.count.value).toBe(1000002)
  expect(logicalScroll(scroll.value, state.count.value, viewport.value)).toBeCloseTo(anchor)
  const stable = scroll.value
  await vi.advanceTimersByTimeAsync(300)
  expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(2)
  expect(state.history.indexedCount.value).toBe(220000)
  expect(scroll.value).toBe(stable)
  expect(element.scrollTop).toBe(stable)
  scope.stop()
})
