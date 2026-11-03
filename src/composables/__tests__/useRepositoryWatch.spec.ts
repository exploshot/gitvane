import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { useRepositoryWatch } from '@/composables/useRepositoryWatch'
import { REPOSITORY_REFRESH, REPOSITORY_UNAVAILABLE_REASON_COPY, REPOSITORY_WATCH_COPY } from '@/constants/repositoryRefresh'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'

const mocks = vi.hoisted(() => ({ listen: vi.fn(), watch: vi.fn(), unwatch: vi.fn(), native: vi.fn(), stop: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: mocks.native }))
vi.mock('@tauri-apps/api/event', () => ({ listen: mocks.listen }))
vi.mock('@/types/generated/bindings', () => ({ commands: { watchRepository: mocks.watch, unwatchRepository: mocks.unwatch } }))

const TAB_ID = 'tab-under-watch'
let receive: (event: { payload: unknown }) => void
let subscriptionId: number
let handle: ReturnType<typeof useRepositoryWatch> | undefined

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TAB_ID)
  subscriptionId = 0
  mocks.native.mockReturnValue(true)
  mocks.listen.mockImplementation((_event: string, callback: typeof receive) => { receive = callback; return Promise.resolve(mocks.stop) })
  mocks.watch.mockImplementation((repoPath: string, generation: number) =>
    Promise.resolve({ status: 'ok', data: { subscription: ++subscriptionId, repoPath, generation, watchedDirectories: 3 } }))
  mocks.unwatch.mockResolvedValue({ status: 'ok', data: null })
})
afterEach(() => { handle?.stop(); handle = undefined; vi.useRealTimers() })

function setup() {
  const path = ref<string | null>('/repo')
  const generation = ref(1)
  const changed = vi.fn()
  handle = useRepositoryWatch(TAB_ID, path, generation, changed)
  return { path, generation, changed }
}
function status() {
  const tab = useRepositoryStore().resolveTab(TAB_ID)
  if (tab === null) throw new Error('Expected the watched tab to resolve')
  return tab.state.watchStatus
}
function event(overrides: Record<string, unknown> = {}) {
  receive({ payload: { subscription: 1, repoPath: '/repo', generation: 1, sequence: 1, error: null, ...overrides } })
}

describe('native repository invalidations', () => {
  it('uses the shared copy while starting, active, and polling', async () => {
    mocks.watch.mockReturnValueOnce(new Promise(() => {}))
    setup()
    await flushPromises()
    expect(status()).toEqual({ kind: 'starting', message: REPOSITORY_WATCH_COPY.starting })
    handle?.stop(); handle = undefined

    mocks.native.mockReturnValue(false)
    setup()
    expect(status()).toEqual({ kind: 'polling', message: REPOSITORY_WATCH_COPY.polling })
  })

  it('accepts only the current subscription, repository, generation and newer sequence', async () => {
    const { changed } = setup()
    await flushPromises()
    expect(mocks.listen).toHaveBeenCalledWith('repository-invalidated', expect.any(Function))
    expect(mocks.watch).toHaveBeenCalledWith('/repo', 1, TAB_ID)
    expect(status()).toEqual({ kind: 'active', message: REPOSITORY_WATCH_COPY.active })
    event({ generation: 0 }); event({ repoPath: '/other' }); event({ subscription: 50 })
    expect(changed).not.toHaveBeenCalled()
    vi.useFakeTimers()
    event(); event(); event({ sequence: 2 })
    expect(changed).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.refBurstSettleMs)
    expect(changed).toHaveBeenCalledOnce()
  })

  it('drops a stale subscription response and unregisters it after switching repositories', async () => {
    let resolve!: (result: unknown) => void
    mocks.watch.mockReturnValueOnce(new Promise(done => { resolve = done }))
    const { path, generation, changed } = setup()
    await flushPromises()
    path.value = '/other'; generation.value = 2
    await flushPromises()
    resolve({ status: 'ok', data: { subscription: 99, repoPath: '/repo', generation: 1, watchedDirectories: 3 } })
    await flushPromises()
    expect(mocks.unwatch).toHaveBeenCalledWith(99, TAB_ID)
    event({ subscription: 99 })
    expect(changed).not.toHaveBeenCalled()
    vi.useFakeTimers()
    event({ subscription: 1, repoPath: '/other', generation: 2 })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.refBurstSettleMs)
    expect(changed).toHaveBeenCalledTimes(1)
  })

  it('coalesces a burst of 50 ref deletions into one update', async () => {
    const { changed } = setup()
    await flushPromises()
    vi.useFakeTimers()
    const refDeletions = Array.from({ length: 50 }, (_, index) => index + 1)
    expect(refDeletions.length).toBeGreaterThan(0)
    for (const sequence of refDeletions) event({ sequence })
    expect(changed).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.refBurstSettleMs)
    expect(changed).toHaveBeenCalledOnce()
  })

  it('ignores a stale unwatch failure after a replacement watcher becomes active', async () => {
    let rejectRemoval!: (reason: Error) => void
    mocks.unwatch.mockReturnValueOnce(new Promise((_resolve, reject) => { rejectRemoval = reject }))
    const { path } = setup()
    await flushPromises()

    path.value = '/second'
    await flushPromises()
    path.value = '/third'
    await flushPromises()
    expect(status()).toEqual({ kind: 'active', message: REPOSITORY_WATCH_COPY.active })

    rejectRemoval(new Error('stale removal failure'))
    await flushPromises()
    expect(status()).toEqual({ kind: 'active', message: REPOSITORY_WATCH_COPY.active })
  })

  it('keeps the idle status when an unwatch failure arrives after stop', async () => {
    let rejectRemoval!: (reason: Error) => void
    mocks.unwatch.mockReturnValueOnce(new Promise((_resolve, reject) => { rejectRemoval = reject }))
    setup()
    await flushPromises()

    handle?.stop()
    handle = undefined
    rejectRemoval(new Error('stale removal failure'))
    await flushPromises()
    expect(status()).toEqual({ kind: 'idle', message: '' })
  })

  it('reports watcher failures while retaining the polling fallback and cleans up listeners on stop', async () => {
    const { changed } = setup()
    await flushPromises()
    event({ error: 'Native watch limit reached.' })
    expect(status().kind).toBe('polling')
    expect(status().message).toBe(`${REPOSITORY_WATCH_COPY.polling} Native watch limit reached.`)
    expect(changed).toHaveBeenCalledTimes(1)
    handle?.stop()
    await flushPromises()
    expect(mocks.stop).toHaveBeenCalledTimes(1)
    expect(mocks.unwatch).toHaveBeenCalledWith(1, TAB_ID)
    expect(status().kind).toBe('idle')
    event({ sequence: 2 })
    expect(changed).toHaveBeenCalledTimes(1)
  })

  it('records a typed unavailable state when the watched repository disappears', async () => {
    const { changed } = setup()
    await flushPromises()
    event({ unavailableReason: 'missing', error: 'repository no longer opens' })
    const tab = useRepositoryStore().resolveTab(TAB_ID)
    expect(tab).not.toBeNull()
    expect(tab?.state.refreshState).toBe('error')
    expect(tab?.state.refreshError?.code).toBe('repository_path_unavailable')
    expect(tab?.state.refreshError?.message).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.missing)
    expect(changed).not.toHaveBeenCalled()
  })

  it('records a typed unavailable state when a repository vanishes before watch setup', async () => {
    mocks.watch.mockResolvedValue({ status: 'error', error: { code: 'repository_not_found', message: 'Missing repository' } })
    setup()
    await flushPromises()
    const tab = useRepositoryStore().resolveTab(TAB_ID)
    expect(tab).not.toBeNull()
    expect(tab?.state.refreshState).toBe('error')
    expect(tab?.state.refreshError?.code).toBe('repository_path_unavailable')
  })

  it.each([
    ['returned', 'repository_identity_changed'],
    ['rejected', 'repository_identity_changed'],
    ['returned', 'repository_metadata_changed'],
    ['rejected', 'repository_metadata_changed'],
  ] as const)('retries a %s watch %s race without losing repository access', async (kind, code) => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const changed = { code, message: 'Repository changed during registration' }
    if (kind === 'returned') mocks.watch.mockResolvedValueOnce({ status: 'error', error: changed })
    else mocks.watch.mockRejectedValueOnce(changed)
    setup()
    await flushPromises()

    expect(mocks.watch).toHaveBeenCalledTimes(1)
    expect(status()).toEqual({ kind: 'starting', message: REPOSITORY_WATCH_COPY.starting })
    expect(useRepositoryStore().resolveTab(TAB_ID)?.state.refreshError).toBeNull()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    await flushPromises()

    expect(mocks.watch).toHaveBeenCalledTimes(2)
    expect(status()).toEqual({ kind: 'active', message: REPOSITORY_WATCH_COPY.active })
    expect(useRepositoryStore().resolveTab(TAB_ID)?.state.refreshError).toBeNull()
  })

  it('uses shared error copy for malformed native watcher data', async () => {
    mocks.watch.mockResolvedValue({ status: 'ok', data: { subscription: -1 } })
    setup()
    await flushPromises()
    expect(status().message).toBe(`${REPOSITORY_WATCH_COPY.polling} ${REPOSITORY_WATCH_COPY.invalidSubscription}`)
    event({ subscription: -1 })
    expect(status().message).toBe(`${REPOSITORY_WATCH_COPY.polling} ${REPOSITORY_WATCH_COPY.invalidEvent}`)
  })

  it('uses shared error copy for a subscription to another repository', async () => {
    mocks.watch.mockResolvedValue({
      status: 'ok', data: { subscription: 1, repoPath: '/other', generation: 1, watchedDirectories: 3 },
    })
    setup()
    await flushPromises()
    expect(status().message).toBe(`${REPOSITORY_WATCH_COPY.polling} ${REPOSITORY_WATCH_COPY.mismatchedSubscription}`)
  })

  it('uses explicit polling mode outside Tauri or when native registration fails', async () => {
    mocks.native.mockReturnValue(false)
    setup()
    await flushPromises()
    expect(mocks.listen).not.toHaveBeenCalled()
    expect(status().kind).toBe('polling')
    handle?.stop(); handle = undefined
    mocks.native.mockReturnValue(true)
    mocks.watch.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'Directory budget exceeded.' } })
    setup()
    await flushPromises()
    expect(status().message).toContain('Directory budget exceeded.')
  })
})

describe('NGG-2057 polling fallback report', () => {
  it('reports a repository-unavailable watcher event once in the message centre', async () => {
    setup()
    await flushPromises()
    event({ unavailableReason: 'missing', error: 'repository no longer opens' })
    event({ unavailableReason: 'missing', error: 'repository no longer opens', sequence: 2 })
    const reports = useMessagesStore().items.filter(item => item.text.includes(REPOSITORY_WATCH_COPY.polling))
    expect(reports).toHaveLength(1)
    expect(reports[0]?.severity).toBe('warning')
    expect(reports[0]?.detail).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.missing)
  })

  it('reports a repository-unavailable registration failure in the message centre', async () => {
    mocks.watch.mockResolvedValue({ status: 'error', error: { code: 'repository_not_found', message: 'Missing repository' } })
    setup()
    await flushPromises()
    const reports = useMessagesStore().items.filter(item => item.text.includes(REPOSITORY_WATCH_COPY.polling))
    expect(reports).toHaveLength(1)
    expect(reports[0]?.severity).toBe('warning')
    expect(reports[0]?.detail).toBe('Missing repository')
  })

  it('reports the fallback to polling once in the message centre', async () => {
    mocks.watch.mockResolvedValue({ status: 'error', error: { code: 'watch', message: 'inotify limit reached' } })
    setup()
    await flushPromises()
    event({ error: 'overflow' })
    event({ error: 'overflow', sequence: 2 })
    const reports = useMessagesStore().items.filter(item => item.text.includes(REPOSITORY_WATCH_COPY.polling))
    expect(reports).toHaveLength(1)
    expect(reports[0]?.severity).toBe('warning')
  })

  it('does not report again after native watching briefly recovers in the same repository session', async () => {
    setup()
    await flushPromises()
    event({ error: 'inotify limit reached' })
    handle?.rebuild()
    await flushPromises()
    event({ subscription: 2, error: 'another watcher failure' })
    const reports = useMessagesStore().items.filter(item => item.text.includes(REPOSITORY_WATCH_COPY.polling))
    expect(reports).toHaveLength(1)
  })
})
