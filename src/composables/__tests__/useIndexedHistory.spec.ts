import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'

import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { INDEX_CACHE_LIMIT, INDEX_LAYOUT_POLL_MS, INDEX_POLL_MS, INDEX_RECOVERY_MS, INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT, logicalScroll, physicalScroll, pruneIndexCache, useIndexedHistory } from '@/composables/useIndexedHistory'
import { INDEX_BUSY_ERROR_CODE, INDEX_COPY, INDEX_FAILURE_MAX_ATTEMPTS, INDEX_RETRY_MULTIPLIER, INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS, INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS, REF_CHANGE_RECAPTURE } from '@/constants/indexedHistory'
import { IPC_BUSY_ERROR_CODES } from '@/constants/ipcContract'
import { isTransientBusy, refChangeRecaptureDelayMs } from '@/utils/ipcError'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import type { CommitNode, GraphSeedFilter } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getCommitRange: vi.fn() }))
const DEEP_ANCHOR_ROW = 150_000
const ANCHOR_ROW_OFFSET = 7
const INITIAL_VIEWPORT_HEIGHT = 560
const RESIZED_VIEWPORT_HEIGHT = 640
const INITIAL_INDEXED_COUNT = 200_000
const EXPANDED_INDEXED_COUNT = 210_000
const INITIAL_DISPLAY_COUNT = 200_002
const EXACT_DISPLAY_COUNT = 1_000_002
const NON_LITERAL_BUSY_CODE = 'history_index_retry'
vi.mock('@/types/generated/bindings', () => ({ commands }))
beforeEach(() => { setActivePinia(createPinia()); vi.useFakeTimers(); vi.resetAllMocks() })
afterEach(() => { vi.useRealTimers() })

it.each(['repository_not_in_session', 'index'])('publishes indexing failures by typed code: %s', async code => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'indexing', indexedCount: 0, totalCount: 1, isComplete: false,
  } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'error', error: { code, message: 'Index failed' } })
  const scope = effectScope()
  scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))
  await vi.advanceTimersByTimeAsync(350)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]?.failure?.code).toBe(code)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  scope.stop()
})

it('keeps both indexing messages when a later status poll changes its code and message', async () => {
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'First failure' } })
    .mockResolvedValue({ status: 'error', error: { code: 'index', message: 'Second failure' } })
  const scope = effectScope()
  scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))
  await vi.advanceTimersByTimeAsync(32)
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures).toHaveLength(1)
  const messageId = messages.items[0]!.id
  const failureId = tasks.failures[0]!.id

  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS + 32)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
  expect(messages.items).toMatchObject([
    { id: messageId, count: 1, text: 'First failure', failure: { code: 'git' } },
    { count: 1, text: 'Second failure', failure: { code: 'index' } },
  ])
  expect(tasks.failures).toMatchObject([{ id: failureId, message: 'Second failure' }])
  scope.stop()
})

it('keeps the earlier genuine status failure while busy workers remain in Background', async () => {
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'First failure' } })
    .mockResolvedValue({ status: 'error', error: { code: INDEX_BUSY_ERROR_CODE, message: 'workers busy' } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(0)
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures).toHaveLength(1)
  const messageId = messages.items[0]!.id
  const failureId = tasks.failures[0]!.id
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS * INDEX_RETRY_MULTIPLIER ** (INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS - 1))
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS + 1)
  expect(messages.items).toMatchObject([
    { id: messageId, count: 1, text: 'First failure', failure: { code: 'git' } },
  ])
  expect(tasks.failures).toMatchObject([{ id: failureId, message: 'First failure' }])
  expect(tasks.queued).toMatchObject([{ kind: 'indexing', repoPath: '/repo' }])
  expect(history.error.value).toBe('First failure')
  scope.stop()
})

it('keeps a thrown status retry pending in Background after the fast retry limit', async () => {
  commands.getCommitIndexStatus.mockRejectedValue({ code: NON_LITERAL_BUSY_CODE, message: 'Index retry pending' })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS
    * (INDEX_RETRY_MULTIPLIER ** (INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS - 1) - 1) + INDEX_RECOVERY_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS + 1)
  expect(history.error.value).toBeNull()
  expect(history.ipcError.value).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'indexing', repoPath: '/repo' }])
  scope.stop()
})

it.each([INDEX_BUSY_ERROR_CODE, 'job_cancelled', 'job_superseded',
  TRANSIENT_ERROR_CODE.repositoryMetadataChanged, TRANSIENT_ERROR_CODE.repositoryIdentityChanged] as const)(
  'keeps a %s startup response in Background without publishing an error', code => {
    const scope = effectScope()
    const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
    history.reportStartupFailure({ code, message: 'Index is pending' })
    expect(history.error.value).toBeNull()
    expect(history.ipcError.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useBackgroundTasksStore().tasks).toMatchObject([{ kind: 'indexing', repoPath: '/repo', phase: 'queued' }])
    scope.stop()
  },
)

it('retains an indexing failure through repository navigation and unmount until its message is dismissed', async () => {
  commands.getCommitIndexStatus.mockImplementation(async (repo: string) => repo === '/first'
    ? { status: 'ok', data: { refs: [], snapshot: 'indexing', indexedCount: 0, totalCount: 1, isComplete: false } }
    : new Promise(() => {}))
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'error', error: { code: 'index', message: 'Index failed' } })
  const path = ref('/first')
  const scope = effectScope()
  scope.run(() => useIndexedHistory(path, ref('tab'), ref<GraphSeedFilter | null>(null)))
  await vi.advanceTimersByTimeAsync(350)
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  const entry = messages.items.find(item => item.failure?.kind === 'indexing' && item.failure.repository === '/first')
  expect(entry).toBeDefined()
  expect(tasks.failures.filter(item => item.repoPath === '/first')).toHaveLength(1)

  path.value = '/second'
  await nextTick()
  scope.stop()
  expect(messages.items.find(item => item.id === entry?.id)).toBeDefined()
  expect(tasks.failures.filter(item => item.repoPath === '/first')).toHaveLength(1)
  messages.dismiss(entry!.id)
  expect(tasks.failures.filter(item => item.repoPath === '/first')).toHaveLength(0)
})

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

it('preserves a deep visible row when indexing expands the physical scroll track', () => {
  const anchor = DEEP_ANCHOR_ROW * INDEX_ROW_HEIGHT + ANCHOR_ROW_OFFSET
  const physical = physicalScroll(anchor, INITIAL_INDEXED_COUNT, INITIAL_VIEWPORT_HEIGHT)
  const adjusted = physicalScroll(logicalScroll(physical, INITIAL_INDEXED_COUNT, INITIAL_VIEWPORT_HEIGHT), EXPANDED_INDEXED_COUNT, INITIAL_VIEWPORT_HEIGHT)
  expect(logicalScroll(adjusted, EXPANDED_INDEXED_COUNT, INITIAL_VIEWPORT_HEIGHT)).toBeCloseTo(anchor)
  expect(adjusted).not.toBe(physical)
})

it('preserves a deep row when the exact total becomes known and the viewport changes', () => {
  const anchor = DEEP_ANCHOR_ROW * INDEX_ROW_HEIGHT + ANCHOR_ROW_OFFSET
  const physical = physicalScroll(anchor, INITIAL_DISPLAY_COUNT, INITIAL_VIEWPORT_HEIGHT)
  const adjusted = physicalScroll(logicalScroll(physical, INITIAL_DISPLAY_COUNT, INITIAL_VIEWPORT_HEIGHT), EXACT_DISPLAY_COUNT, RESIZED_VIEWPORT_HEIGHT)
  expect(logicalScroll(adjusted, EXACT_DISPLAY_COUNT, RESIZED_VIEWPORT_HEIGHT)).toBeCloseTo(anchor)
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
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'growing-pin', indexedCount: 1, totalCount: 2, isComplete: false } })
    commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'growing-pin', indexedCount: 2, totalCount: 2, isComplete: false } })
    const edge = { parentSha: childCommit.sha, parentLane: 0, parentRow: 1 }
    commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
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
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'edges', indexedCount: 1, totalCount: 1, isComplete: true } })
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
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'pending', indexedCount: 1, totalCount: 1, isComplete: true } })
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
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'one', indexedCount: 1_000_000, totalCount: null, isComplete: true } })
    commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 1_000_000, isComplete: true, nodes: Array.from({ length: count }, () => childCommit), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
    const scope = effectScope()
    const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab-one'), ref<GraphSeedFilter | null>(null)))!
    await nextTick()
    history.request(1000, 60); history.request(300000, 60); history.request(500000, 60)
    await vi.advanceTimersByTimeAsync(80)
    expect(commands.getCommitRange).toHaveBeenCalledTimes(3)
    expect(commands.getCommitRange).toHaveBeenNthCalledWith(1, '/repo', { snapshot: 'one', start: 500000, count: 60, pinnedSha: null })
    expect(commands.getCommitRange).toHaveBeenNthCalledWith(2, '/repo', { snapshot: 'one', start: 499500, count: 500, pinnedSha: null })
    expect(commands.getCommitRange).toHaveBeenNthCalledWith(3, '/repo', { snapshot: 'one', start: 500060, count: 500, pinnedSha: null })
    expect(history.nodes.value.has(500000)).toBe(true)
    expect(history.nodes.value.size).toBeLessThanOrEqual(INDEX_CACHE_LIMIT)
    scope.stop()
  })

  it('drops a prior tab range response after context changes', async () => {
    let resolveOld: (value: unknown) => void = () => { throw new Error('range did not start') }
    const old = new Promise(resolve => { resolveOld = resolve })
    commands.getCommitIndexStatus.mockImplementation(async (path) => ({ status: 'ok', data: { refs: [], snapshot: path, indexedCount: 100, totalCount: null, isComplete: true } }))
    commands.getCommitRange.mockImplementation((path, { snapshot, start, count }) => path === '/old' ? old : Promise.resolve({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 100, isComplete: true, nodes: Array.from({ length: count }, () => ({ ...childCommit, summary: 'new context' })), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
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
    .mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'recovered', indexedCount: 1, totalCount: null, isComplete: true } })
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

it('waits for busy index workers in the background and loads history without a message', async () => {
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: {
    code: INDEX_BUSY_ERROR_CODE, message: 'workers busy',
  } }).mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'ready',
    indexedCount: 1, totalCount: 1, isComplete: true } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'ready', start: 0,
    indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  expect(useBackgroundTasksStore().tasks).toMatchObject([{ kind: 'indexing', phase: 'queued' }])
  await vi.advanceTimersByTimeAsync(350)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  expect(history.error.value).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  scope.stop()
})

it.each([
  [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'result'],
  [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'rejection'],
  [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'result'],
  [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'rejection'],
] as const)('recaptures changed history status after a %s %s without a failure', async (code, delivery) => {
  const changed = { code, message: 'Repository changed' }
  if (delivery === 'result') commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: changed })
  else commands.getCommitIndexStatus.mockRejectedValueOnce(changed)
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'ready', indexedCount: 1, totalCount: 1, isComplete: true,
  } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'ready', start: 0,
    indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS + INDEX_LAYOUT_POLL_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenNthCalledWith(2, '/repo', null, true)
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  expect(history.error.value).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  scope.stop()
})

it.each(['result', 'rejection'] as const)(
  'recaptures a failed index worker after a %s progress read without an event', async delivery => {
    const changed = { code: TRANSIENT_ERROR_CODE.repositoryMetadataChanged, message: 'References changed' }
    commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: {
      refs: [], snapshot: 'before', indexedCount: 0, totalCount: null, isComplete: false,
    } }).mockResolvedValue({ status: 'ok', data: {
      refs: [], snapshot: 'after', indexedCount: 1, totalCount: 1, isComplete: true,
    } })
    if (delivery === 'result') commands.getCommitIndexProgress.mockResolvedValue({ status: 'error', error: changed })
    else commands.getCommitIndexProgress.mockRejectedValue(changed)
    commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'after', start: 0,
      indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit],
      layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
    const scope = effectScope()
    const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
    await vi.advanceTimersByTimeAsync(INDEX_POLL_MS + refChangeRecaptureDelayMs(1) + INDEX_LAYOUT_POLL_MS)
    expect(commands.getCommitIndexStatus).toHaveBeenNthCalledWith(2, '/repo', null, true)
    expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
    expect(history.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    scope.stop()
  },
)

it.each([
  [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'result'],
  [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'rejection'],
  [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'result'],
  [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'rejection'],
] as const)('recaptures changed history range after a %s %s without a failure', async (code, delivery) => {
  const changed = { code, message: 'Repository changed' }
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: {
    refs: [], snapshot: 'before', indexedCount: 1, totalCount: 1, isComplete: true,
  } }).mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'after', indexedCount: 1, totalCount: 1, isComplete: true,
  } })
  if (delivery === 'result') commands.getCommitRange.mockResolvedValueOnce({ status: 'error', error: changed })
  else commands.getCommitRange.mockRejectedValueOnce(changed)
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'after', start: 0,
    indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS + INDEX_LAYOUT_POLL_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenNthCalledWith(2, '/repo', null, true)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(2)
  expect(history.snapshot.value).toBe('after')
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  expect(history.error.value).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  scope.stop()
})

it('resets the recapture bound after each successful nonempty partial history read', async () => {
  const changed = { code: TRANSIENT_ERROR_CODE.repositoryMetadataChanged, message: 'References changed' }
  commands.getCommitIndexStatus.mockImplementation(async () => ({ status: 'ok', data: {
    refs: [], snapshot: `capture-${commands.getCommitIndexStatus.mock.calls.length}`,
    indexedCount: 1, totalCount: null, isComplete: false,
  } }))
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'error', error: changed })
  commands.getCommitRange.mockImplementation(async (_repo, { snapshot, start }) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: 1, isComplete: false, layoutPending: false,
    nodes: [childCommit], layout: [{ sha: childCommit.sha, row: start, lane: 0, edges: [] }],
  } }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(32)
  expect(REF_CHANGE_RECAPTURE.maxAttempts).toBeGreaterThan(1)
  expect(history.nodes.value.size).toBe(1)
  for (let attempt = 1; attempt <= REF_CHANGE_RECAPTURE.maxAttempts; attempt += 1) {
    await vi.advanceTimersByTimeAsync(INDEX_POLL_MS + refChangeRecaptureDelayMs(1) + 32)
    expect(history.snapshot.value).toBe(`capture-${attempt + 1}`)
    expect(history.nodes.value.size).toBe(1)
    expect(history.error.value).toBeNull()
  }
  expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts + 1)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts + 1)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  scope.stop()
})

const REF_CHANGE_RECAPTURE_WINDOW_MS = Array.from({ length: REF_CHANGE_RECAPTURE.maxAttempts - 1 },
  (_, attempt) => refChangeRecaptureDelayMs(attempt + 1)).reduce((total, delay) => total + delay, 0)
  + INDEX_RECOVERY_MS * REF_CHANGE_RECAPTURE.maxAttempts

function expectExhaustedRecapture(code: string, history: { error: { value: string | null } }): void {
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(history.error.value).toBe(INDEX_COPY.recaptureExhausted)
  expect(tasks.tasks.filter(task => task.kind === 'indexing' && task.outcome === null)).toHaveLength(0)
  expect(tasks.failures).toHaveLength(1)
  expect(tasks.failures[0]).toMatchObject({ kind: 'indexing', repoPath: '/repo', message: INDEX_COPY.recaptureExhausted })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ text: INDEX_COPY.recaptureExhausted, failure: { code } })
}

it.each([
  [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'result'],
  [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'rejection'],
  [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'result'],
  [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'rejection'],
] as const)('stops recapturing a persistently changed status after a %s %s at the bound', async (code, delivery) => {
  const changed = { code, message: 'Repository changed' }
  if (delivery === 'result') commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: changed })
  else commands.getCommitIndexStatus.mockRejectedValue(changed)
  expect(REF_CHANGE_RECAPTURE.maxAttempts).toBeGreaterThan(1)
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(REF_CHANGE_RECAPTURE_WINDOW_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
  expectExhaustedRecapture(code, history)
  await vi.advanceTimersByTimeAsync(REF_CHANGE_RECAPTURE_WINDOW_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
  expectExhaustedRecapture(code, history)

  history.retry()
  await vi.advanceTimersByTimeAsync(0)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts + 1)
  scope.stop()
})

it.each(['result', 'rejection'] as const)(
  'bounds repeated %s worker failures after empty successful status responses', async delivery => {
    const changed = { code: TRANSIENT_ERROR_CODE.repositoryMetadataChanged, message: 'References changed' }
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
      refs: [], snapshot: 'moving', indexedCount: 0, totalCount: null, isComplete: false,
    } })
    if (delivery === 'result') commands.getCommitIndexProgress.mockResolvedValue({ status: 'error', error: changed })
    else commands.getCommitIndexProgress.mockRejectedValue(changed)
    const scope = effectScope()
    const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
    await vi.advanceTimersByTimeAsync(REF_CHANGE_RECAPTURE_WINDOW_MS)
    expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
    expect(commands.getCommitIndexStatus).toHaveBeenNthCalledWith(2, '/repo', null, true)
    expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
    expectExhaustedRecapture(changed.code, history)
    await vi.advanceTimersByTimeAsync(REF_CHANGE_RECAPTURE_WINDOW_MS)
    expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
    expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
    scope.stop()
  },
)

it('bounds automatic progress-event recaptures across empty status responses', async () => {
  const code = TRANSIENT_ERROR_CODE.historyIndexReferencesChanged
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'moving', indexedCount: 0, totalCount: null, isComplete: false,
  } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'moving', indexedCount: 0, totalCount: null, isComplete: false,
  } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(0)
  const messages = useMessagesStore()
  for (let attempt = 1; attempt <= REF_CHANGE_RECAPTURE.maxAttempts; attempt += 1) {
    messages.retryIndexedHistory('/repo', code)
    await vi.advanceTimersByTimeAsync(refChangeRecaptureDelayMs(attempt))
    if (attempt < REF_CHANGE_RECAPTURE.maxAttempts) {
      messages.retryIndexedHistory('/repo', NON_LITERAL_BUSY_CODE)
      await vi.advanceTimersByTimeAsync(0)
    }
  }
  const expectedStatusReads = REF_CHANGE_RECAPTURE.maxAttempts * 2 - 1
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(expectedStatusReads)
  expectExhaustedRecapture(code, history)
  messages.retryIndexedHistory('/repo', code)
  await vi.advanceTimersByTimeAsync(REF_CHANGE_RECAPTURE_WINDOW_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(expectedStatusReads)
  scope.stop()
})

it.each([
  [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'result'],
  [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'rejection'],
  [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'result'],
  [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'rejection'],
] as const)('stops recapturing a persistently changed range after a %s %s at the bound', async (code, delivery) => {
  const changed = { code, message: 'Repository changed' }
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'moving', indexedCount: 1, totalCount: 1, isComplete: true,
  } })
  if (delivery === 'result') commands.getCommitRange.mockResolvedValue({ status: 'error', error: changed })
  else commands.getCommitRange.mockRejectedValue(changed)
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(REF_CHANGE_RECAPTURE_WINDOW_MS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
  expect(history.nodes.value.size).toBe(0)
  expectExhaustedRecapture(code, history)
  await vi.advanceTimersByTimeAsync(REF_CHANGE_RECAPTURE_WINDOW_MS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
  expectExhaustedRecapture(code, history)
  scope.stop()
})

it('retries a busy commit range without reporting an error', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'ready',
    indexedCount: 1, totalCount: 1, isComplete: true } })
  commands.getCommitRange.mockResolvedValueOnce({ status: 'error', error: {
    code: INDEX_BUSY_ERROR_CODE, message: 'workers busy',
  } }).mockResolvedValue({ status: 'ok', data: { snapshot: 'ready', start: 0,
    indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(350)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(2)
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  expect(history.error.value).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  scope.stop()
})

it.each(['status', 'range'] as const)('retries a shared-predicate busy %s without publishing a failure', async read => {
  expect(IPC_BUSY_ERROR_CODES.size).toBeGreaterThan(1)
  expect(isTransientBusy({ code: NON_LITERAL_BUSY_CODE })).toBe(true)
  const ready = { status: 'ok', data: { refs: [], snapshot: 'ready', indexedCount: 1,
    totalCount: 1, isComplete: true } }
  const loaded = { status: 'ok', data: { snapshot: 'ready', start: 0, indexedCount: 1,
    isComplete: true, layoutPending: false, nodes: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } }
  const transient = { status: 'error', error: { code: NON_LITERAL_BUSY_CODE, message: 'Index retry pending' } }
  commands.getCommitIndexStatus.mockResolvedValue(ready)
  commands.getCommitRange.mockResolvedValue(loaded)
  if (read === 'status') commands.getCommitIndexStatus.mockResolvedValueOnce(transient)
  else commands.getCommitRange.mockResolvedValueOnce(transient)
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(0)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS + INDEX_LAYOUT_POLL_MS)
  expect(read === 'status' ? commands.getCommitIndexStatus : commands.getCommitRange).toHaveBeenCalledTimes(2)
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  scope.stop()
})

it.each([INDEX_BUSY_ERROR_CODE, 'history_index_retry'])('keeps retrying %s index workers until history becomes available', async code => {
  const busy = { status: 'error', error: { code, message: 'workers busy' } }
  for (let attempt = 0; attempt < INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS; attempt += 1) {
    commands.getCommitIndexStatus.mockResolvedValueOnce(busy)
  }
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'ready', indexedCount: 0, totalCount: 0, isComplete: true,
  } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS
    * (INDEX_RETRY_MULTIPLIER ** (INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS - 2) - 1))
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS - 1)
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS
    * INDEX_RETRY_MULTIPLIER ** (INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS - 2))
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS)
  expect(history.error.value).toBeNull()
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'indexing', repoPath: '/repo' }])
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS + 1)
  expect(history.snapshot.value).toBe('ready')
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  scope.stop()
})

it.each(['result', 'rejection'])('keeps cancelled status %s reads in Background until recovery', async source => {
  const cancelled = { code: 'job_cancelled', message: 'Status request was cancelled' }
  for (let attempt = 0; attempt < INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS; attempt += 1) {
    if (source === 'result') commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: cancelled })
    else commands.getCommitIndexStatus.mockRejectedValueOnce(cancelled)
  }
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'ready', indexedCount: 0, totalCount: 0, isComplete: true,
  } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * (INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS - 2))
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS - 1)
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS)
  expect(history.error.value).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useBackgroundTasksStore().tasks).toMatchObject([{ kind: 'indexing', phase: 'queued' }])
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS + 1)
  expect(history.error.value).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  scope.stop()
})

it('restarts a new view after repeated cancelled status reads', async () => {
  const cancelled = { status: 'error', error: { code: 'job_cancelled', message: 'Status request was cancelled' } }
  for (let attempt = 0; attempt < INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS; attempt += 1) {
    commands.getCommitIndexStatus.mockResolvedValueOnce(cancelled)
  }
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'ready', indexedCount: 0, totalCount: 0, isComplete: true,
  } })
  const context = ref('first-tab')
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), context, ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * (INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS - 1))
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS)
  expect(useMessagesStore().items).toHaveLength(0)
  context.value = 'next-tab'
  await nextTick()
  await vi.advanceTimersByTimeAsync(0)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS + 1)
  expect(history.snapshot.value).toBe('ready')
  expect(useMessagesStore().items).toHaveLength(0)
  scope.stop()
})

it('keeps retrying busy ranges until history rows become available', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'ready',
    indexedCount: 1, totalCount: 1, isComplete: true } })
  const busy = { status: 'error', error: { code: INDEX_BUSY_ERROR_CODE, message: 'workers busy' } }
  for (let attempt = 0; attempt < INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS; attempt += 1) {
    commands.getCommitRange.mockResolvedValueOnce(busy)
  }
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'ready', start: 0,
    indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS
    * (INDEX_RETRY_MULTIPLIER ** (INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS - 2) - 1) + INDEX_POLL_MS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS - 1)
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS
    * INDEX_RETRY_MULTIPLIER ** (INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS - 2))
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS)
  expect(history.error.value).toBeNull()
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'indexing', repoPath: '/repo' }])
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS + 1)
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  scope.stop()
})

it.each(['status', 'range'] as const)('keeps a thrown %s retry pending in Background', async read => {
  const retry = { code: NON_LITERAL_BUSY_CODE, message: 'Index retry pending' }
  if (read === 'status') commands.getCommitIndexStatus.mockRejectedValue(retry)
  else {
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
      refs: [], snapshot: 'ready', indexedCount: 1, totalCount: 1, isComplete: true,
    } })
    commands.getCommitRange.mockRejectedValue(retry)
  }
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  const attempts = read === 'status' ? INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS : INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS
    * (INDEX_RETRY_MULTIPLIER ** (attempts - 1) - 1) + INDEX_RECOVERY_MS + INDEX_POLL_MS)
  expect(read === 'status' ? commands.getCommitIndexStatus : commands.getCommitRange)
    .toHaveBeenCalledTimes(attempts + 1)
  expect(history.error.value).toBeNull()
  expect(history.ipcError.value).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'indexing', repoPath: '/repo' }])
  scope.stop()
})

it.each(['returned', 'thrown'])('keeps a %s cancelled range in Background until recovery', async delivery => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'ready',
    indexedCount: 1, totalCount: 1, isComplete: true } })
  const cancelledAt: number[] = []
  for (let attempt = 0; attempt < INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS; attempt += 1) {
    const reason = { code: 'job_cancelled', message: 'index worker stopped' }
    commands.getCommitRange.mockImplementationOnce(() => {
      cancelledAt.push(Date.now())
      return delivery === 'returned'
        ? Promise.resolve({ status: 'error', error: reason })
        : Promise.reject(reason)
    })
  }
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'ready', start: 0,
    indexedCount: 1, isComplete: true, layoutPending: false, nodes: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS
    * (INDEX_RETRY_MULTIPLIER ** (INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS - 1) - 1) + INDEX_POLL_MS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS)
  expect(cancelledAt).toHaveLength(INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS)
  expect(history.error.value).toBeNull()
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useBackgroundTasksStore().tasks).toMatchObject([{ kind: 'indexing', phase: 'queued' }])
  const messages = useMessagesStore()
  expect(messages.items).toHaveLength(0)
  const recoveryWait = cancelledAt[INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS - 1]! + INDEX_RECOVERY_MS - Date.now()
  expect(recoveryWait).toBeGreaterThan(1)
  await vi.advanceTimersByTimeAsync(recoveryWait - 1)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS)
  await vi.advanceTimersByTimeAsync(1)
  await vi.advanceTimersToNextTimerAsync()
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS + 1)
  expect(history.error.value).toBeNull()
  expect(history.nodes.value.get(0)?.sha).toBe(childCommit.sha)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(messages.items).toHaveLength(0)
  scope.stop()
})

it('stops retrying a genuine status failure after the recovery limit', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: {
    code: 'git', message: 'History index failed',
  } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  expect(useMessagesStore().items).toMatchObject([{ text: 'History index failed',
    action: { label: INDEX_COPY.retry } }])
  expect(useMessagesStore().items).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * 2)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  expect(history.error.value).toBe('History index failed')
  scope.stop()
})

it.each([INDEX_BUSY_ERROR_CODE, 'job_cancelled'])('keeps genuine status failures through a %s response', async code => {
  const failure = { status: 'error', error: { code: 'git', message: 'History index failed' } }
  commands.getCommitIndexStatus.mockResolvedValueOnce(failure)
  for (let attempt = 1; attempt < INDEX_FAILURE_MAX_ATTEMPTS - 1; attempt += 1) {
    commands.getCommitIndexStatus.mockResolvedValueOnce(failure)
  }
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: { code, message: 'Transient status' } })
  commands.getCommitIndexStatus.mockResolvedValue(failure)
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * (INDEX_FAILURE_MAX_ATTEMPTS + 2))
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS + 1)
  expect(history.error.value).toBe('History index failed')
  expect(useMessagesStore().items).toMatchObject([{ text: 'History index failed', action: { label: INDEX_COPY.retry } }])
  expect(useMessagesStore().items).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * 2)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS + 1)
  scope.stop()
})

it('stops retrying a genuine range failure and publishes one retry action', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'ready',
    indexedCount: 1, totalCount: 1, isComplete: true } })
  commands.getCommitRange.mockResolvedValue({ status: 'error', error: {
    code: 'git', message: 'History rows failed',
  } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  expect(useMessagesStore().items).toMatchObject([{ text: 'History rows failed',
    action: { label: INDEX_COPY.retry } }])
  expect(useMessagesStore().items).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * 2)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  expect(history.error.value).toBe('History rows failed')
  scope.stop()
})

it('bounds invalid range responses and publishes one indexing failure', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'invalid',
    indexedCount: 1, totalCount: 1, isComplete: true } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'invalid', start: 0,
    layoutPending: false, nodes: [], layout: [] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  for (let attempt = 1; attempt < INDEX_FAILURE_MAX_ATTEMPTS - 1; attempt += 1) {
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS + 32)
  }
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS - 1)
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS + 32)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  expect(history.error.value).toBe(INDEX_COPY.invalidRange)
  expect(useMessagesStore().items).toMatchObject([{ text: INDEX_COPY.invalidRange,
    failure: { kind: 'indexing', repository: '/repo' } }])
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * 2)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  scope.stop()
})

it('keeps an exhausted range failure through a successful status poll', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'polling',
    indexedCount: 1, totalCount: 2, isComplete: false } })
  let finishProgress!: (value: unknown) => void
  commands.getCommitIndexProgress.mockImplementation(() => new Promise(resolve => { finishProgress = resolve }))
  commands.getCommitRange.mockResolvedValue({ status: 'error', error: {
    code: 'git', message: 'History rows failed',
  } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS + 32)
  expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(1)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)

  finishProgress({ status: 'ok', data: { refs: [], snapshot: 'polling',
    indexedCount: 1, totalCount: 1, isComplete: true } })
  await Promise.resolve()
  await Promise.resolve()

  expect(history.error.value).toBe('History rows failed')
  expect(useMessagesStore().items).toMatchObject([{ text: 'History rows failed',
    action: { label: INDEX_COPY.retry } }])
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  scope.stop()
})

it('clears the range failure message and background failure after that range recovers', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'recovery',
    indexedCount: 2, totalCount: 2, isComplete: true } })
  for (let attempt = 0; attempt < INDEX_FAILURE_MAX_ATTEMPTS; attempt += 1) {
    commands.getCommitRange.mockResolvedValueOnce({ status: 'error', error: {
      code: 'git', message: 'History rows failed',
    } })
  }
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false,
    nodes: Array.from({ length: count }, (_, offset) => ({ ...childCommit, sha: String(start + offset).padStart(40, '0') })),
    layout: Array.from({ length: count }, (_, offset) => ({ sha: String(start + offset).padStart(40, '0'), row: start + offset, lane: 0, edges: [] })),
  } }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  await useMessagesStore().act(useMessagesStore().items[0]!.id)
  await vi.advanceTimersByTimeAsync(80)
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(INDEX_FAILURE_MAX_ATTEMPTS + 1, '/repo', {
    snapshot: 'recovery', start: 0, count: 2, pinnedSha: null,
  })
  expect(history.error.value).toBeNull()
  expect(history.nodes.value.size).toBe(2)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  scope.stop()
})

it('retains a failed range identity until layout is ready for the whole range', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'layout-recovery',
    indexedCount: 2, totalCount: 2, isComplete: true } })
  for (let attempt = 0; attempt < INDEX_FAILURE_MAX_ATTEMPTS; attempt += 1) {
    commands.getCommitRange.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Range failed' } })
  }
  commands.getCommitRange.mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'layout-recovery', start: 0,
    layoutPending: true, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
    .mockResolvedValueOnce({ status: 'ok', data: { snapshot: 'layout-recovery', start: 0,
      layoutPending: false, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  let finishCoverage!: (value: unknown) => void
  commands.getCommitRange.mockReturnValueOnce(new Promise(resolve => { finishCoverage = resolve }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(tasks.failures).toHaveLength(1)
  expect(messages.items).toHaveLength(1)
  const failureId = tasks.failures[0]!.id
  const messageId = messages.items[0]!.id

  tasks.retry(failureId)
  await vi.advanceTimersByTimeAsync(32)
  expect(history.layoutPending.value).toBe(true)
  expect(tasks.failures).toMatchObject([{ id: failureId }])
  expect(messages.items).toMatchObject([{ id: messageId, text: 'Range failed' }])

  await vi.advanceTimersByTimeAsync(INDEX_LAYOUT_POLL_MS + 32)
  expect(history.layoutPending.value).toBe(false)
  expect(history.nodes.value.has(1)).toBe(false)
  expect(tasks.failures).toMatchObject([{ id: failureId }])
  expect(messages.items).toMatchObject([{ id: messageId, text: 'Range failed' }])

  const second = { ...childCommit, sha: 'a'.repeat(40) }
  finishCoverage({ status: 'ok', data: { snapshot: 'layout-recovery', start: 0,
    layoutPending: false, nodes: [childCommit, second], layout: [
      { sha: childCommit.sha, row: 0, lane: 0, edges: [] },
      { sha: second.sha, row: 1, lane: 0, edges: [] },
    ] } })
  await vi.advanceTimersByTimeAsync(32)
  expect(tasks.failures).toHaveLength(0)
  expect(messages.items).toHaveLength(0)
  scope.stop()
})

it('resolves a failed range from both surfaces when its snapshot is replaced', async () => {
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'old-range',
    indexedCount: 1, totalCount: 2, isComplete: false } })
    .mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'new-range',
      indexedCount: 1, totalCount: 1, isComplete: true } })
  commands.getCommitIndexProgress.mockReturnValue(new Promise(() => {}))
  commands.getCommitRange.mockImplementation(async (_repo, { snapshot }) => snapshot === 'old-range'
    ? { status: 'error', error: { code: 'git', message: 'Old range failed' } }
    : { status: 'ok', data: { snapshot, start: 0, layoutPending: false, nodes: [childCommit],
      layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(tasks.failures).toHaveLength(1)
  expect(messages.items).toHaveLength(1)
  const failedId = tasks.failures[0]!.id

  history.retry()
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
  expect(history.snapshot.value).toBe('new-range')
  expect(tasks.failures.find(item => item.id === failedId)).toBeUndefined()
  expect(messages.items.filter(item => item.text === 'Old range failed')).toHaveLength(0)
  scope.stop()
})

it('retains a failed range through snapshot replacement until replacement layout is ready', async () => {
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'old-range',
    indexedCount: 1, totalCount: 1, isComplete: true } })
    .mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'new-range',
      indexedCount: 1, totalCount: 1, isComplete: true } })
  let releaseRange!: (value: unknown) => void
  commands.getCommitRange.mockImplementation((_repo, { snapshot }) => snapshot === 'old-range'
    ? Promise.resolve({ status: 'error', error: { code: 'git', message: 'Old range failed' } })
    : new Promise(resolve => { releaseRange = resolve }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(tasks.failures).toHaveLength(1)
  expect(messages.items).toHaveLength(1)
  const failureId = tasks.failures[0]!.id
  const messageId = messages.items[0]!.id

  history.retry()
  await vi.advanceTimersByTimeAsync(32)
  expect(history.snapshot.value).toBe('new-range')
  expect(history.nodes.value.size).toBe(0)
  expect(tasks.failures).toMatchObject([{ id: failureId }])
  expect(messages.items).toMatchObject([{ id: messageId }])

  releaseRange({ status: 'ok', data: { snapshot: 'new-range', start: 0,
    layoutPending: true, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  await vi.advanceTimersByTimeAsync(32)
  expect(tasks.failures).toMatchObject([{ id: failureId }])
  expect(messages.items).toMatchObject([{ id: messageId }])
  await vi.advanceTimersByTimeAsync(INDEX_LAYOUT_POLL_MS + 32)
  releaseRange({ status: 'ok', data: { snapshot: 'new-range', start: 0,
    layoutPending: false, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  await vi.advanceTimersByTimeAsync(32)
  expect(history.nodes.value.size).toBe(1)
  expect(tasks.failures).toHaveLength(0)
  expect(messages.items).toHaveLength(0)
  scope.stop()
})

it('resolves a retained range after navigation, unmount and remount of the same repository', async () => {
  let repoStatuses = 0
  commands.getCommitIndexStatus.mockImplementation(async (repo: string) => repo === '/repo'
    ? { status: 'ok', data: { refs: [], snapshot: ++repoStatuses === 1 ? 'old-range' : 'new-range',
      indexedCount: 1, totalCount: 1, isComplete: true } }
    : new Promise(() => {}))
  let releaseRange!: (value: unknown) => void
  commands.getCommitRange.mockImplementation((_repo, { snapshot }) => snapshot === 'old-range'
    ? Promise.resolve({ status: 'error', error: { code: 'git', message: 'Old range failed' } })
    : new Promise(resolve => { releaseRange = resolve }))
  const path = ref('/repo')
  const firstScope = effectScope()
  firstScope.run(() => useIndexedHistory(path, ref('first-tab'), ref<GraphSeedFilter | null>(null)))
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(tasks.failures).toHaveLength(1)
  expect(messages.items).toHaveLength(1)
  const failureId = tasks.failures[0]!.id
  const messageId = messages.items[0]!.id

  path.value = '/other'
  await nextTick()
  firstScope.stop()
  expect(tasks.failures).toMatchObject([{ id: failureId }])
  expect(messages.items).toMatchObject([{ id: messageId }])

  const secondScope = effectScope()
  secondScope.run(() => useIndexedHistory(ref('/repo'), ref('second-tab'), ref<GraphSeedFilter | null>(null)))
  await vi.advanceTimersByTimeAsync(32)
  expect(tasks.failures).toMatchObject([{ id: failureId }])
  expect(messages.items).toMatchObject([{ id: messageId, action: { label: INDEX_COPY.retry } }])
  expect(messages.items[0]?.action?.disabled?.()).toBe(false)

  releaseRange({ status: 'ok', data: { snapshot: 'new-range', start: 0,
    layoutPending: false, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  await vi.advanceTimersByTimeAsync(32)
  expect(tasks.failures).toHaveLength(0)
  expect(messages.items).toHaveLength(0)
  secondScope.stop()
})

it('keeps range A failed when range B succeeds', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'separate-ranges',
    indexedCount: 2, totalCount: 2, isComplete: true } })
  let recoverB = false
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start }) => start === 0 || !recoverB
    ? { status: 'error', error: { code: 'git', message: start === 0 ? 'Range A failed' : 'Range B failed' } }
    : { status: 'ok', data: {
      snapshot, start, layoutPending: false, nodes: [{ ...childCommit, sha: String(start).padStart(40, '0') }],
      layout: [{ sha: String(start).padStart(40, '0'), row: start, lane: 0, edges: [] }],
    } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  const rangeAIdentity = useMessagesStore().items[0]?.identity.subject
  const rangeAFailureId = useBackgroundTasksStore().failures[0]?.id
  history.request(1, 1)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(INDEX_FAILURE_MAX_ATTEMPTS + 1, '/repo', {
    snapshot: 'separate-ranges', start: 1, count: 1, pinnedSha: null,
  })
  const failures = useMessagesStore().items.filter(item => item.failure?.kind === 'indexing')
  expect(failures).toHaveLength(2)
  expect(new Set(failures.map(item => item.identity.subject)).size).toBe(2)
  expect(useBackgroundTasksStore().failures).toHaveLength(2)
  recoverB = true
  const rangeB = failures.find(item => item.text === 'Range B failed')
  if (rangeB === undefined) throw new Error('Range B failure is missing')
  await useMessagesStore().act(rangeB.id)
  await vi.advanceTimersByTimeAsync(80)
  expect(history.nodes.value.has(0)).toBe(false)
  expect(history.nodes.value.has(1)).toBe(true)
  expect(history.error.value).toBe('Range A failed')
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]?.identity.subject).toBe(rangeAIdentity)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  expect(useBackgroundTasksStore().failures[0]?.id).toBe(rangeAFailureId)
  scope.stop()
})

it('retains a failed range through a larger successful request until that exact range succeeds', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'growing-range',
    indexedCount: 2, totalCount: 2, isComplete: true } })
  let retryExact = false
  let finishExact!: (value: unknown) => void
  commands.getCommitRange.mockImplementation((_repo, { snapshot, start, count }) => {
    if (count === 1 && !retryExact) return Promise.resolve({ status: 'error', error: { code: 'git', message: 'Small range failed' } })
    if (count === 1) return new Promise(resolve => { finishExact = resolve })
    return Promise.resolve({ status: 'ok', data: { snapshot, start, layoutPending: false,
      nodes: Array.from({ length: count }, (_, offset) => ({ ...childCommit, sha: String(start + offset).padStart(40, '0') })),
      layout: Array.from({ length: count }, (_, offset) => ({ sha: String(start + offset).padStart(40, '0'), row: start + offset, lane: 0, edges: [] })),
    } })
  })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  history.request(0, 1)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(tasks.failures).toHaveLength(1)
  expect(messages.items).toHaveLength(1)
  const failureId = tasks.failures[0]!.id
  const messageId = messages.items[0]!.id

  history.request(0, 2)
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitRange).toHaveBeenLastCalledWith('/repo', {
    snapshot: 'growing-range', start: 0, count: 2, pinnedSha: null,
  })
  expect(history.nodes.value.size).toBe(2)
  expect(tasks.failures).toMatchObject([{ id: failureId }])
  expect(messages.items).toMatchObject([{ id: messageId, text: 'Small range failed' }])

  retryExact = true
  await messages.act(messageId)
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitRange).toHaveBeenLastCalledWith('/repo', {
    snapshot: 'growing-range', start: 0, count: 1, pinnedSha: null,
  })
  expect(tasks.failures).toMatchObject([{ id: failureId }])
  expect(messages.items).toMatchObject([{ id: messageId }])
  finishExact({ status: 'ok', data: { snapshot: 'growing-range', start: 0, layoutPending: false,
    nodes: [{ ...childCommit, sha: '0'.repeat(40) }],
    layout: [{ sha: '0'.repeat(40), row: 0, lane: 0, edges: [] }],
  } })
  await vi.advanceTimersByTimeAsync(32)
  expect(tasks.failures).toHaveLength(0)
  expect(messages.items).toHaveLength(0)
  scope.stop()
})

it('re-surfaces a repeated range failure with a new message and the same Background jobs ID', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'retry-failure',
    indexedCount: 1, totalCount: 1, isComplete: true } })
  commands.getCommitRange.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Range unavailable' } })
  const scope = effectScope()
  scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  const tasks = useBackgroundTasksStore()
  expect(tasks.failures).toHaveLength(1)
  expect(useMessagesStore().items).toHaveLength(1)
  const firstId = tasks.failures[0]!.id
  const messageId = useMessagesStore().items[0]!.id
  tasks.retry(firstId)
  expect(tasks.failures.map(failure => failure.id)).toEqual([firstId])
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_FAILURE_MAX_ATTEMPTS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS * 2)
  expect(tasks.failures).toHaveLength(1)
  expect(tasks.failures[0]?.id).toBe(firstId)
  expect(useMessagesStore().items).toHaveLength(2)
  expect(useMessagesStore().items[0]?.id).toBe(messageId)
  expect(useMessagesStore().items[1]?.id).not.toBe(messageId)
  expect(useMessagesStore().items.map(item => item.count)).toEqual([1, 1])
  expect(useMessagesStore().items.map(item => item.text)).toEqual(['Range unavailable', 'Range unavailable'])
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
    .mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'retried', indexedCount: 1, totalCount: null, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'retried', indexedCount: 1, totalCount: null, isComplete: true } })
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

it('fills visible rows from partial chunks before prefetch without requesting fulfilled prefixes', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'partial', indexedCount: 50, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 50, isComplete: true, nodes: Array.from({ length: Math.min(2, count) }, () => childCommit), layout: Array.from({ length: Math.min(2, count) }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  history.request(20, 6)
  await vi.advanceTimersByTimeAsync(1000)
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(1, '/repo', { snapshot: 'partial', start: 20, count: 6, pinnedSha: null })
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(2, '/repo', { snapshot: 'partial', start: 22, count: 4, pinnedSha: null })
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(3, '/repo', { snapshot: 'partial', start: 24, count: 2, pinnedSha: null })
  expect(history.nodes.value.size).toBe(50)
  expect(history.error.value).toBeNull()
  const starts = commands.getCommitRange.mock.calls.map(call => call[1].start)
  expect(new Set(starts).size).toBe(starts.length)
  expect(starts.length).toBe(25)
  await vi.advanceTimersByTimeAsync(1000)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(25)
  scope.stop()
})

it('prioritizes a new viewport after an older partial response completes', async () => {
  let resolveOld: (value: unknown) => void = () => { throw new Error('old range not started') }
  const old = new Promise(resolve => { resolveOld = resolve })
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'same', indexedCount: 10000, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockImplementationOnce(() => old)
    .mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: { snapshot, start, layoutPending: false, indexedCount: 10000, isComplete: true, nodes: Array.from({ length: count }, () => childCommit), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  history.request(5000, 6)
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  resolveOld({ status: 'ok', data: { snapshot: 'same', start: 0, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  await vi.advanceTimersByTimeAsync(80)
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(2, '/repo', { snapshot: 'same', start: 5000, count: 6, pinnedSha: null })
  expect(history.nodes.value.has(5000)).toBe(true)
  expect(history.nodes.value.has(0)).toBe(false)
  expect(history.nodes.value.size).toBeLessThanOrEqual(INDEX_CACHE_LIMIT)
  scope.stop()
})

it('refuses an empty partial response without spinning requestAnimationFrame retries', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'empty', indexedCount: 10, totalCount: null, isComplete: true } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'empty', start: 0, nodes: [], layout: [] } })
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(1000)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  expect(history.error.value).not.toBeNull()
  expect(history.nodes.value.size).toBe(0)
  scope.stop()
})


it('publishes poll progress as an indexing task and releases only its own repository context', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'progress', indexedCount: 25, totalCount: 100, isComplete: false } })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: { snapshot, start, indexedCount: 25, isComplete: false, layoutPending: false, nodes: Array.from({ length: count }, () => childCommit), layout: Array.from({ length: count }, (_, row) => ({ sha: childCommit.sha, row, lane: 0, edges: [] })) } }))
  const scope = effectScope()
  const path = ref('/first')
  scope.run(() => useIndexedHistory(path, ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(80)
  const tasks = useBackgroundTasksStore()
  const indexing = () => tasks.tasks.filter(task => task.kind === 'indexing')
  expect(indexing()).toHaveLength(1)
  expect(indexing()[0]?.repoPath).toBe('/first')
  expect(indexing()[0]?.progress).toEqual({ completed: 25, total: 100 })
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  path.value = '/second'
  await vi.advanceTimersByTimeAsync(80)
  expect(indexing()).toHaveLength(1)
  expect(indexing()[0]?.repoPath).toBe('/second')
  expect(indexing()[0]?.progress).toEqual({ completed: 25, total: 100 })
  const replacement = tasks.begin({ kind: 'indexing', repoPath: '/second' })
  tasks.report(replacement, 50, 100)
  scope.stop()
  expect(indexing()).toHaveLength(1)
  expect(indexing()[0]?.progress).toEqual({ completed: 50, total: 100 })
  tasks.settle(replacement)
  expect(tasks.tasks).toHaveLength(0)
})

it('does not create a background job for a one-commit update', async () => {
  commands.getCommitIndexStatus
    .mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'before', indexedCount: 300, totalCount: 300, isComplete: true } })
    .mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'after', indexedCount: 0, totalCount: 301, isComplete: false } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'before', start: 0, indexedCount: 300, isComplete: true, layoutPending: false, nodes: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const scope = effectScope()
  const context = ref('before')
  scope.run(() => useIndexedHistory(ref('/repo'), context, ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(80)
  expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'indexing')).toHaveLength(0)
  context.value = 'after'
  await vi.advanceTimersByTimeAsync(80)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
  expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'indexing')).toHaveLength(0)
  scope.stop()
})

it('does not replace its snapshot from a mismatched progress response', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'original', indexedCount: 0, totalCount: null, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'other', indexedCount: 100, totalCount: null, isComplete: true } })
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
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'growing', indexedCount: 10, totalCount: 10000, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'growing', indexedCount: 5010, totalCount: 10000, isComplete: false } })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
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
  expect(commands.getCommitRange).toHaveBeenNthCalledWith(2, '/repo', { snapshot: 'growing', start: 5000, count: 10, pinnedSha: null })
  expect(history.nodes.value.get(5000)?.sha).toBe((5000).toString(16).padStart(40, '0'))
  expect(history.nodes.value.size).toBeGreaterThan(0)
  expect(history.nodes.value.size).toBeLessThanOrEqual(INDEX_CACHE_LIMIT)
  expect(history.error.value).toBeNull()
  const calls = commands.getCommitRange.mock.calls
  expect(calls.length).toBeGreaterThan(1)
  expect(calls.every(([, { start, count }]) => count > 0 && count <= 1024 && start + count <= 5010)).toBe(true)
  scope.stop()
})

it.each([undefined, -1, 1.5, Number.MAX_SAFE_INTEGER + 1, '100', 9])('rejects invalid declared total %s without exposing a false extent', async totalCount => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'bad-total', indexedCount: 10, totalCount, isComplete: false } })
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
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'first', indexedCount: 0, totalCount: 10000, isComplete: false } })
    .mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'second', indexedCount: 10, totalCount: 20, isComplete: true } })
  const scope = effectScope()
  const context = ref('first')
  const history = scope.run(() => useIndexedHistory(ref('/repo'), context, ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(INDEX_LAYOUT_POLL_MS)
  expect(history.totalCount.value).toBe(10000)
  context.value = 'second'
  await vi.waitFor(() => expect(history.error.value).toBe(INDEX_COPY.invalidStatus))
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
  expect(history.totalCount.value).toBeNull()
  expect(history.snapshot.value).toBeNull()
  expect(history.error.value).toBe(INDEX_COPY.invalidStatus)
  scope.stop()
})

it('accepts an exact empty population without inventing history rows', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'empty', indexedCount: 0, totalCount: 0, isComplete: true } })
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
