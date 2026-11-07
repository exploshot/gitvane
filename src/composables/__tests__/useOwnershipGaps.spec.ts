import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, ref } from 'vue'

import { getOwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipGaps } from '@/api/ownershipGaps'
import GcOwnershipGaps from '@/components/molecules/GcOwnershipGaps.vue'
import { REMOTE_EVENT_NAME } from '@/composables/remoteRepositoryEvents'
import { useOwnershipGaps } from '@/composables/useOwnershipGaps'
import { REVIEW_ANALYSIS_COPY, REVIEW_HOTSPOT_INDEX_POLL_MS } from '@/constants/reviewAnalysis'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { REPOSITORY_REFRESH, REPOSITORY_WATCH_COPY } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'

const mocks = vi.hoisted(() => ({ listen: vi.fn(), watch: vi.fn(), unwatch: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/event', () => ({ listen: mocks.listen }))
vi.mock('@/types/generated/bindings', () => ({ commands: { watchRepository: mocks.watch, unwatchRepository: mocks.unwatch } }))
vi.mock('@/api/ownershipGaps', () => ({ getOwnershipGaps: vi.fn() }))

const REPO = '/linked-review-repository'
const OTHER_REPO = '/another-review-repository'
const CODEOWNERS = 'CODEOWNERS'
const REMOTE_SESSION = 'session_a_1234567'
const REMOTE_INCARNATION = 'incarnation_12345'
const REMOTE_GRANT = 'grant_12345678901'
const REMOTE_REPO = `remote://${REMOTE_SESSION.length}-${REMOTE_SESSION}-${REMOTE_INCARNATION}/${REMOTE_GRANT}`
const REMOTE_TAB = 'remote-retry'
const WATCH_BUDGET_ERROR = 'validation rejected input: repository exceeds the native watcher directory budget; token polling remains available'
const eventListeners = new Map<string, Set<(event: { payload: unknown }) => void>>()
const wrappers: VueWrapper[] = []
let nextSubscription: number

function available(file: string) {
  return {
    state: 'available' as const, since: 0, codeownersPath: CODEOWNERS,
    files: [{ path: file, commitCount: 2, insertions: 3, deletions: 0 }],
    directories: [{ path: 'src/', uncoveredHotspotFiles: 1 }],
  }
}

function render(path = ref<string | null>(REPO)) {
  const wrapper = mount(defineComponent({
    setup() {
      const ownership = useOwnershipGaps(() => path.value)
      return () => h('div', {
        'data-state': ownership.result.value?.state ?? 'loading',
        'data-repository-available': String(ownership.repositoryAvailable.value),
        'data-freshness': ownership.freshness.value.kind === 'live' ? 'live' : ownership.freshness.value.reason,
      },
        h(GcOwnershipGaps, { result: ownership.result.value, freshness: ownership.freshness.value,
          repositoryAvailable: ownership.repositoryAvailable.value }))
    },
  }))
  wrappers.push(wrapper)
  return { wrapper, path }
}

function expectOwnershipWarning(wrapper: VueWrapper): void {
  expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.ownersUnavailable)
  expect(useMessagesStore().items.filter(item => item.text === REVIEW_ANALYSIS_COPY.ownersUnavailable)).toHaveLength(1)
}

function send(name: string, payload: unknown): void {
  const listeners = eventListeners.get(name)
  if (listeners === undefined || listeners.size === 0) throw new Error(`No listener for ${name}`)
  for (const listener of listeners) listener({ payload })
}

function unmount(wrapper: VueWrapper): void {
  const index = wrappers.indexOf(wrapper)
  if (index >= 0) wrappers.splice(index, 1)
  wrapper.unmount()
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
  eventListeners.clear()
  nextSubscription = 0
  mocks.listen.mockImplementation((name: string, listener: (event: { payload: unknown }) => void) => {
    let listeners = eventListeners.get(name)
    if (listeners === undefined) { listeners = new Set(); eventListeners.set(name, listeners) }
    listeners.add(listener)
    return Promise.resolve(() => { listeners?.delete(listener) })
  })
  mocks.watch.mockImplementation((repoPath: string, generation: number) => Promise.resolve({
    status: 'ok', data: { subscription: ++nextSubscription, repoPath, generation, watchedDirectories: 1 },
  }))
  mocks.unwatch.mockResolvedValue({ status: 'ok', data: null })
  vi.mocked(getOwnershipGaps).mockResolvedValue(available('src/original.ts'))
})
afterEach(() => {
  for (const wrapper of wrappers.splice(0)) wrapper.unmount()
  vi.useRealTimers()
})

describe('linked review repository ownership without a repository tab', () => {
  it('keeps missing CODEOWNERS in the panel without reporting a message', async () => {
    vi.mocked(getOwnershipGaps).mockResolvedValue({ state: 'absent' })
    const { wrapper } = render()
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledOnce()
    expect(wrapper.attributes('data-state')).toBe('absent')
    expect(wrapper.text()).toContain(REVIEW_ANALYSIS_COPY.ownersAbsent)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('reports repeated ownership read failures once', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    vi.mocked(getOwnershipGaps).mockResolvedValue({ state: 'readError', reason: 'read failed' })
    const { wrapper } = render()
    await flushPromises()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-state')).toBe('readError')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it('reloads a same-path CODEOWNERS change and clears coverage when the repository disappears', async () => {
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce(available('src/original.ts'))
      .mockResolvedValueOnce(available('src/changed.ts'))
    const { wrapper } = render()
    await flushPromises()
    expect(mocks.watch).toHaveBeenCalledWith(REPO, 0, expect.stringMatching(/^ownership-/))
    expect(wrapper.text()).toContain('src/original.ts')

    send('repository-invalidated', {
      subscription: 1, repoPath: REPO, generation: 0, sequence: 1, error: null, unavailableReason: null,
    })
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('src/changed.ts')
    expect(wrapper.text()).not.toContain('src/original.ts')

    send('repository-invalidated', {
      subscription: 1, repoPath: REPO, generation: 0, sequence: 2, error: null, unavailableReason: 'missing',
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expectOwnershipWarning(wrapper)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
  })

  it('retries indexBuilding on the linked path when the index-ready event arrives', async () => {
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce({ state: 'indexBuilding' })
      .mockResolvedValueOnce(available('src/indexed.ts'))
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('indexBuilding')
    send('history-index-progress', {
      repoPath: OTHER_REPO, snapshot: 'other', indexedCount: 1, isComplete: true, activityComplete: true, totalCount: 1,
    })
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)
    send('history-index-progress', {
      repoPath: REPO, snapshot: 'ready', indexedCount: 1, isComplete: true, activityComplete: true, totalCount: 1,
    })
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/indexed.ts')
  })

  it('retries snapshotReplaced while a busy index has no completion event', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce({ state: 'snapshotReplaced' })
      .mockResolvedValueOnce(available('src/replaced.ts'))
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('snapshotReplaced')
    await vi.advanceTimersByTimeAsync(REVIEW_HOTSPOT_INDEX_POLL_MS)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('src/replaced.ts')
  })

  it('clears linked coverage when a periodic read finds repository loss without a watch event', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce(available('src/original.ts'))
      .mockResolvedValueOnce({ state: 'repositoryUnavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable })
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs + REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(wrapper.attributes('data-state')).toBe('repositoryUnavailable')
    expectOwnershipWarning(wrapper)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
  })

  it('recovers linked coverage when a missing repository returns at the same path without a watch event', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    let present = false
    mocks.watch.mockResolvedValueOnce({ status: 'error', error: { code: 'repository_not_found', message: 'Gone' } })
    vi.mocked(getOwnershipGaps).mockImplementation(async () => present
      ? available('src/returned.ts')
      : { state: 'repositoryUnavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable })
    const { wrapper, path } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('repositoryUnavailable')
    expectOwnershipWarning(wrapper)
    expect(mocks.watch).toHaveBeenCalledTimes(1)
    const readsBeforeRecovery = vi.mocked(getOwnershipGaps).mock.calls.length
    expect(readsBeforeRecovery).toBeGreaterThan(0)

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    await flushPromises()
    expect(mocks.watch.mock.calls.length).toBeGreaterThan(1)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(wrapper.attributes('data-state')).toBe('repositoryUnavailable')
    const readsWhileMissing = vi.mocked(getOwnershipGaps).mock.calls.length
    expect(readsWhileMissing).toBeGreaterThan(readsBeforeRecovery)

    present = true
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()
    expect(path.value).toBe(REPO)
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/returned.ts')
    expect(wrapper.find('.review-analysis-owners-not-live').exists()).toBe(false)
    expect(vi.mocked(getOwnershipGaps).mock.calls.length).toBeGreaterThan(readsWhileMissing)
  })

  it('keeps a typed first-read failure when the watch reports path loss before the read finishes', async () => {
    const pending: { resolve?: (value: OwnershipGaps) => void } = {}
    mocks.watch.mockResolvedValueOnce({ status: 'error', error: { code: 'repository_not_found', message: 'Gone' } })
    vi.mocked(getOwnershipGaps).mockImplementationOnce(() => new Promise<OwnershipGaps>(resolve => { pending.resolve = resolve }))
    const { wrapper } = render()
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledOnce()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    if (pending.resolve === undefined) throw new Error('first ownership read was not started')
    pending.resolve({ state: 'repositoryUnavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('repositoryUnavailable')
    expectOwnershipWarning(wrapper)
  })

  it('keeps a missing path unavailable when its superseded first read succeeds', async () => {
    const pending: { resolve?: (value: OwnershipGaps) => void } = {}
    mocks.watch.mockResolvedValueOnce({ status: 'error', error: { code: 'repository_not_found', message: 'Gone' } })
    vi.mocked(getOwnershipGaps).mockImplementationOnce(() => new Promise<OwnershipGaps>(resolve => { pending.resolve = resolve }))
    const { wrapper } = render()
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledOnce()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    if (pending.resolve === undefined) throw new Error('first ownership read was not started')
    pending.resolve(available('src/stale.ts'))
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expect(wrapper.attributes('data-repository-available')).toBe('false')
    expect(wrapper.text()).not.toContain('src/stale.ts')
  })

  it('re-subscribes after a path loss notification and recovers coverage at the same path', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    let file = 'src/original.ts'
    vi.mocked(getOwnershipGaps).mockImplementation(async () => available(file))
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    send('repository-invalidated', {
      subscription: 1, repoPath: REPO, generation: 0, sequence: 1, error: null, unavailableReason: 'missing',
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expect(mocks.unwatch).toHaveBeenCalledWith(1, expect.stringMatching(/^ownership-/))

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(mocks.watch).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/original.ts')

    file = 'src/updated.ts'
    const readsBeforeInvalidation = vi.mocked(getOwnershipGaps).mock.calls.length
    expect(readsBeforeInvalidation).toBeGreaterThan(0)
    send('repository-invalidated', {
      subscription: 2, repoPath: REPO, generation: 0, sequence: 1, error: null, unavailableReason: null,
    })
    await flushPromises()
    expect(vi.mocked(getOwnershipGaps).mock.calls.length).toBeGreaterThan(readsBeforeInvalidation)
    expect(wrapper.text()).toContain('src/updated.ts')
  })

  it('stops recovery polling after a local tab watcher reconnects', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = useRepositoryStore()
    const { wrapper } = render()
    await flushPromises()
    send('repository-invalidated', {
      subscription: 1, repoPath: REPO, generation: 0, sequence: 1, error: null, unavailableReason: 'missing',
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')

    store.registerTab('local-recovery')
    store.$patch({ repoPath: REPO, loadState: 'ready' })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(mocks.watch).toHaveBeenCalledTimes(1)
    const readsAfterRecovery = vi.mocked(getOwnershipGaps).mock.calls.length
    expect(readsAfterRecovery).toBeGreaterThan(1)

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(readsAfterRecovery)
  })

  it('shares the path watcher and releases it after the last consumer leaves', async () => {
    const first = render()
    const second = render()
    await flushPromises()
    expect(mocks.watch).toHaveBeenCalledTimes(1)
    unmount(first.wrapper)
    await flushPromises()
    expect(mocks.unwatch).not.toHaveBeenCalled()
    unmount(second.wrapper)
    await flushPromises()
    expect(mocks.unwatch).toHaveBeenCalledWith(1, expect.stringMatching(/^ownership-/))
  })

  it('uses a matching repository tab watch without adding another native subscription', async () => {
    const store = useRepositoryStore()
    store.registerTab('linked-tab')
    store.$patch({ repoPath: REPO, loadState: 'ready' })
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce(available('src/original.ts'))
      .mockResolvedValueOnce(available('src/changed.ts'))
    const { wrapper } = render()
    await flushPromises()
    expect(mocks.watch).not.toHaveBeenCalled()
    store.refreshRevision += 1
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('src/changed.ts')
  })

  it('drops an ownership read that completes after a newer revision', async () => {
    const store = useRepositoryStore()
    store.registerTab('linked-tab')
    store.$patch({ repoPath: REPO, loadState: 'ready' })
    const pending: { resolve?: (value: ReturnType<typeof available>) => void } = {}
    vi.mocked(getOwnershipGaps)
      .mockImplementationOnce(() => new Promise<ReturnType<typeof available>>(resolve => { pending.resolve = resolve }))
      .mockResolvedValueOnce(available('src/newer.ts'))
    const { wrapper } = render()
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)
    store.refreshRevision += 1
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('src/newer.ts')
    if (pending.resolve === undefined) throw new Error('older ownership read was not started')
    pending.resolve(available('src/older.ts'))
    await flushPromises()
    expect(wrapper.text()).toContain('src/newer.ts')
    expect(wrapper.text()).not.toContain('src/older.ts')
  })

  it('retries a superseded ownership read under the current revision without a message', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = useRepositoryStore()
    store.registerTab('linked-tab')
    store.$patch({ repoPath: REPO, loadState: 'ready' })
    vi.mocked(getOwnershipGaps)
      .mockRejectedValueOnce({ code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older ownership read was superseded' })
      .mockResolvedValueOnce(available('src/recovered.ts'))
    const { wrapper } = render()
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)
    expect(wrapper.attributes('data-state')).toBe('loading')
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs - 1)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/recovered.ts')
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('ignores a retired watcher callback after the replacement watch completes', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const { wrapper } = render()
    await flushPromises()
    const listeners = eventListeners.get('repository-invalidated')
    expect(listeners?.size).toBeGreaterThan(0)
    const oldListener = listeners?.values().next().value
    if (oldListener === undefined) throw new Error('repository watcher was not started')
    send('repository-invalidated', {
      subscription: 1, repoPath: REPO, generation: 0, sequence: 1, error: null, unavailableReason: 'missing',
    })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    await flushPromises()
    expect(mocks.watch).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    const replacement = nextSubscription
    expect(replacement).toBeGreaterThan(1)
    oldListener({ payload: {
      subscription: replacement, repoPath: REPO, generation: 0, sequence: 1,
      error: null, unavailableReason: 'missing',
    } })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(mocks.watch).toHaveBeenCalledTimes(2)
  })

  it('retries an ownership read error on a watched tab without declaring repository loss', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = useRepositoryStore()
    store.registerTab('linked-tab')
    store.$patch({ repoPath: REPO, loadState: 'ready' })
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce({ state: 'readError', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable })
      .mockResolvedValueOnce(available('src/recovered.ts'))
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('readError')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs - 1)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/recovered.ts')
  })

  it('keeps a missing path unavailable when its recovery ownership read fails', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce(available('src/original.ts'))
      .mockResolvedValueOnce({ state: 'readError', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable })
      .mockResolvedValueOnce(available('src/returned.ts'))
    const { wrapper } = render()
    await flushPromises()
    send('repository-invalidated', {
      subscription: 1, repoPath: REPO, generation: 0, sequence: 1, error: null, unavailableReason: 'missing',
    })
    await flushPromises()
    expect(wrapper.attributes('data-repository-available')).toBe('false')
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs + REPOSITORY_REFRESH.watchRetryInitialMs)
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('readError')
    expect(wrapper.attributes('data-repository-available')).toBe('false')
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()
    expect(wrapper.attributes('data-repository-available')).toBe('true')
    expect(wrapper.text()).toContain('src/returned.ts')
  })

  it('keeps tab coverage visible with a budget reason when its native watch falls back to polling', async () => {
    const store = useRepositoryStore()
    store.registerTab('linked-tab')
    store.$patch({ repoPath: REPO, loadState: 'ready' })
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    store.watchStatus = { kind: 'polling', message: `${REPOSITORY_WATCH_COPY.polling} ${WATCH_BUDGET_ERROR}` }
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.attributes('data-freshness'))
      .toBe('budget')
    expect(mocks.watch).not.toHaveBeenCalled()
  })

  it('clears linked remote coverage when its session disconnects', async () => {
    const { wrapper } = render(ref<string | null>(REMOTE_REPO))
    await flushPromises()
    expect(mocks.watch).not.toHaveBeenCalled()
    expect(wrapper.attributes('data-state')).toBe('available')
    send('remote-repository-event', {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'disconnected', reason: 'transportLost', cause: null },
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expectOwnershipWarning(wrapper)
    send('remote-repository-event', {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'invalidated', epoch: '1', sequence: '1', generation: '1', kind: 'changed' },
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expectOwnershipWarning(wrapper)
    send('remote-repository-event', {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'reconnected', catalog: {
        schemaVersion: 1, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
        daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 }, repositories: [{
          endpoint: REMOTE_REPO, grantId: REMOTE_GRANT, label: 'linked review', repositoryPath: '/repository',
        }],
      } },
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
  })

  it('clears a matching remote tab on reconnecting and reloads on reconnect', async () => {
    const store = useRepositoryStore()
    store.registerTab('remote-review')
    store.$patch({ repoPath: REMOTE_REPO, loadState: 'ready' })
    const { wrapper } = render(ref<string | null>(REMOTE_REPO))
    await flushPromises()
    expect(mocks.watch).not.toHaveBeenCalled()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/original.ts')

    send('remote-repository-event', {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'reconnecting' },
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expectOwnershipWarning(wrapper)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)

    send('remote-repository-event', {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'reconnected', catalog: {
        schemaVersion: 1, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
        daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 }, repositories: [{
          endpoint: REMOTE_REPO, grantId: REMOTE_GRANT, label: 'linked review', repositoryPath: '/repository',
        }],
      } },
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/original.ts')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
  })

  it('keeps linked remote coverage unavailable through a late invalidation until reconnection', async () => {
    const { wrapper } = render(ref<string | null>(REMOTE_REPO))
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)

    send('remote-repository-event', {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'reconnecting' },
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')

    send('remote-repository-event', {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'invalidated', epoch: '1', sequence: '1', generation: '1', kind: 'changed' },
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expectOwnershipWarning(wrapper)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)

    send('remote-repository-event', {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'reconnected', catalog: {
        schemaVersion: 1, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
        daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 }, repositories: [{
          endpoint: REMOTE_REPO, grantId: REMOTE_GRANT, label: 'linked review', repositoryPath: '/repository',
        }],
      } },
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
  })

  it('keeps a disconnected remote session unavailable during recovery polling', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const { wrapper } = render(ref<string | null>(REMOTE_REPO))
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    send(REMOTE_EVENT_NAME, {
      schemaVersion: 1, endpoint: REMOTE_REPO, sessionId: REMOTE_SESSION, incarnation: REMOTE_INCARNATION,
      event: { type: 'disconnected', reason: 'transportLost', cause: null },
    })
    await flushPromises()
    const readsAtDisconnect = vi.mocked(getOwnershipGaps).mock.calls.length
    expect(readsAtDisconnect).toBeGreaterThan(0)
    expect(wrapper.attributes('data-state')).toBe('unavailable')

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(readsAtDisconnect)
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expectOwnershipWarning(wrapper)
  })

  it('retries a failed remote listener with bounded backoff and recovers coverage at the same path', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = useRepositoryStore()
    store.registerTab(REMOTE_TAB)
    store.$patch({ repoPath: REMOTE_REPO, loadState: 'ready' })
    mocks.listen
      .mockRejectedValueOnce(new Error('listener unavailable'))
      .mockRejectedValueOnce(new Error('listener still unavailable'))
    vi.mocked(getOwnershipGaps).mockResolvedValue(available('src/recovered.ts'))
    const { wrapper, path } = render(ref<string | null>(REMOTE_REPO))
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expectOwnershipWarning(wrapper)
    expect(mocks.listen).toHaveBeenCalledTimes(1)

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(mocks.listen).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs * REPOSITORY_REFRESH.watchRetryMultiplier)
    expect(mocks.listen).toHaveBeenCalledTimes(3)
    expect(eventListeners.get(REMOTE_EVENT_NAME)?.size).toBe(1)
    expect(wrapper.attributes('data-state')).toBe('unavailable')

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()
    expect(path.value).toBe(REMOTE_REPO)
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/recovered.ts')
    expect(wrapper.find('.review-analysis-owners-not-live').exists()).toBe(false)
  })

  it('cancels a failed remote listener retry after the last consumer leaves', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    mocks.listen.mockRejectedValueOnce(new Error('listener unavailable'))
    const { wrapper } = render(ref<string | null>(REMOTE_REPO))
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expect(mocks.listen).toHaveBeenCalledTimes(1)
    unmount(wrapper)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryMaxMs)
    expect(mocks.listen).toHaveBeenCalledTimes(1)
  })

  it('polls changed remote coverage until its failed listener reconnects', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = useRepositoryStore()
    store.registerTab(REMOTE_TAB)
    store.$patch({ repoPath: REMOTE_REPO, loadState: 'ready' })
    let listenerReady = false
    let file = 'src/original.ts'
    const subscribe = mocks.listen.getMockImplementation()
    if (subscribe === undefined) throw new Error('listener mock missing')
    mocks.listen.mockImplementation((name: string, listener: (event: { payload: unknown }) => void) => listenerReady
      ? subscribe(name, listener) : Promise.reject(new Error('listener unavailable')))
    vi.mocked(getOwnershipGaps).mockImplementation(async () => available(file))
    const { wrapper } = render(ref<string | null>(REMOTE_REPO))
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.attributes('data-freshness'))
      .toBe('unavailable')
    const attemptsAfterRecovery = mocks.listen.mock.calls.length
    expect(attemptsAfterRecovery).toBeGreaterThan(1)

    file = 'src/updated.ts'
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryMaxMs)
    await flushPromises()
    expect(mocks.listen.mock.calls.length).toBeGreaterThan(attemptsAfterRecovery)
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/updated.ts')
    expect(wrapper.text()).not.toContain('src/original.ts')

    listenerReady = true
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryMaxMs)
    await flushPromises()
    expect(eventListeners.get(REMOTE_EVENT_NAME)?.size).toBe(1)
    expect(wrapper.attributes('data-state')).toBe('available')
    const readsAfterListening = vi.mocked(getOwnershipGaps).mock.calls.length
    expect(readsAfterListening).toBeGreaterThan(1)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(readsAfterListening)
  })

  it('keeps readable coverage visible as not live when the watcher budget is exceeded', async () => {
    mocks.watch.mockResolvedValueOnce({ status: 'error', error: {
      code: 'validation', message: WATCH_BUDGET_ERROR,
    } })
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.text()).toContain('src/original.ts')
    expect(wrapper.attributes('data-freshness'))
      .toBe('budget')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    send('history-index-progress', {
      repoPath: REPO, snapshot: 'ready', indexedCount: 1, isComplete: true, activityComplete: true, totalCount: 1,
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.attributes('data-freshness'))
      .toBe('budget')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(3)
  })

  it('keeps coverage visible as not live when an active watcher reports an error', async () => {
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    send('repository-invalidated', {
      subscription: 1, repoPath: REPO, generation: 0, sequence: 1, error: 'watch failed', unavailableReason: null,
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
    expect(wrapper.attributes('data-freshness'))
      .toBe('unavailable')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    send('history-index-progress', {
      repoPath: REPO, snapshot: 'ready', indexedCount: 1, isComplete: true, activityComplete: true, totalCount: 1,
    })
    await flushPromises()
    expect(wrapper.attributes('data-freshness'))
      .toBe('unavailable')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(3)
  })

  it('shows typed unavailable when the linked repository is missing during subscription', async () => {
    mocks.watch.mockResolvedValueOnce({ status: 'error', error: { code: 'repository_not_found', message: 'Gone' } })
    const { wrapper } = render()
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('unavailable')
    expectOwnershipWarning(wrapper)
  })

  it('releases the old path and ignores its late events after a linked path changes', async () => {
    const { wrapper, path } = render()
    await flushPromises()
    path.value = OTHER_REPO
    await flushPromises()
    expect(mocks.unwatch).toHaveBeenCalledWith(1, expect.stringMatching(/^ownership-/))
    expect(mocks.watch).toHaveBeenCalledWith(OTHER_REPO, 0, expect.stringMatching(/^ownership-/))
    send('repository-invalidated', {
      subscription: 1, repoPath: REPO, generation: 0, sequence: 1, error: null, unavailableReason: 'missing',
    })
    await flushPromises()
    expect(wrapper.attributes('data-state')).toBe('available')
  })
})
