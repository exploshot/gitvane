import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick } from 'vue'

import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { clearGraphSeedFilters, seedGraphFilter } from '@/composables/graphSeedFilter'
import { REPOSITORY_REFRESH, REFRESH_COPY, TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import type { RepositoryLoadResult } from '@/stores/repository'
import { useStacksStore } from '@/stores/stacks'
import { linearStackFixture } from '@/tests/support/stackFixtures'
import { control, internals } from '../../../qa/ipc-mock'

const { getToken, stackRevision, listStacks, reconcileStack, getWorktreeOverlaps } = vi.hoisted(() => ({
  getToken: vi.fn(), stackRevision: vi.fn(), listStacks: vi.fn(), reconcileStack: vi.fn(), getWorktreeOverlaps: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: {
  getRepositoryChangeToken: getToken,
  stackRevision,
  listStacksForRepository: listStacks,
  reconcileStack,
  getWorktreeOverlaps,
} }))

interface WatchInstance { rebuild: ReturnType<typeof vi.fn>; stop: ReturnType<typeof vi.fn>; invalidate: () => void }
const watchInstances = new Map<string, WatchInstance>()

vi.mock('@/composables/useRepositoryWatch', () => ({
  useRepositoryWatch: (tabId: string, _repoPath: unknown, _revision: unknown, onInvalidation: () => void) => {
    const rebuild = vi.fn().mockResolvedValue(undefined)
    const stop = vi.fn()
    watchInstances.set(tabId, { rebuild, stop, invalidate: onInvalidation })
    return { rebuild, stop }
  },
}))

const TOKEN_A = 'a'.repeat(40)
const TOKEN_B = 'b'.repeat(40)
let wrapper: VueWrapper | undefined
let visibility: 'visible' | 'hidden'

beforeEach(() => {
  vi.useFakeTimers()
  getToken.mockReset().mockResolvedValue({ status: 'ok', data: TOKEN_A })
  stackRevision.mockReset().mockResolvedValue({ status: 'ok', data: 0 })
  listStacks.mockReset().mockResolvedValue({ status: 'ok', data: { stacks: [], candidates: [], rejected: [], discoveryState: 'available' } })
  reconcileStack.mockReset().mockResolvedValue({ status: 'ok', data: [] })
  getWorktreeOverlaps.mockReset().mockResolvedValue({ status: 'ok', data: {
    generation: 'overlap-generation', overlaps: [], unavailable: [], truncated: [],
  } })
  clearGraphSeedFilters()
  watchInstances.clear()
  visibility = 'visible'
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility)
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.restoreAllMocks(); vi.useRealTimers() })

function setup(tabId = 'tab-a', beforeMount?: (store: ReturnType<typeof useRepositoryStore>) => void) {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const stacks = useStacksStore(pinia)
  store.registerTab(tabId)
  store.$patch({ repoPath: '/repo', loadState: 'ready' })
  const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  beforeMount?.(store)
  wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
  return { store, stacks, refresh, tabId }
}
function watchFor(tabId: string): WatchInstance {
  const instance = watchInstances.get(tabId)
  if (instance === undefined) throw new Error(`Expected a watch instance for ${tabId}`)
  return instance
}

describe('automatic repository refresh', () => {
  it('does not duplicate the startup change-token read while the repository load is pending', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('opening-tab')
    store.$patch({ repoPath: '/repo', loadState: 'ready' })
    vi.spyOn(store, 'pendingRepositoryLoad').mockReturnValue(new Promise<RepositoryLoadResult>(() => undefined))
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })

    await flushPromises()

    expect(getToken).not.toHaveBeenCalled()
    expect(refresh).not.toHaveBeenCalled()
  })

  it('settles a cloned repository refresh after its pending load while another tab is open', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('existing-tab')
    store.$patch({ repoPath: '/repo', loadState: 'ready' })
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()
    getToken.mockClear()
    refresh.mockClear()

    let settleLoad!: (value: RepositoryLoadResult) => void
    const pendingLoad = new Promise<RepositoryLoadResult>(resolve => { settleLoad = resolve })
    vi.spyOn(store, 'pendingRepositoryLoad').mockImplementation(tabId => tabId === 'cloned-tab' ? pendingLoad : null)
    store.registerTab('cloned-tab')
    store.activateTab('cloned-tab')
    store.$patch({ repoPath: '/clone', loadState: 'loading', refreshState: 'idle' })
    await nextTick()
    store.$patch({ loadState: 'ready', loadChangeToken: TOKEN_A })
    await flushPromises()

    expect(getToken).not.toHaveBeenCalled()
    expect(refresh).not.toHaveBeenCalled()
    expect(store.refreshState).toBe('idle')

    settleLoad({ status: 'ready' })
    await flushPromises()

    expect(getToken).toHaveBeenCalledWith('/clone')
    expect(refresh).not.toHaveBeenCalled()
    expect(store.refreshState).toBe('ready')
  })

  it('reloads the stack list and reconciliation after a repository watch invalidation', async () => {
    const stack = linearStackFixture()
    listStacks.mockResolvedValue({ status: 'ok', data: { stacks: [stack], candidates: [], rejected: [], discoveryState: 'available' } })
    reconcileStack.mockResolvedValue({
      status: 'ok', data: stack.nodes.map(node => ({ branchName: node.branchName, outcome: { kind: 'inSync' } })),
    })
    const { store, tabId } = setup()
    store.setTabWatchStatus(tabId, { kind: 'active', message: '' })
    await flushPromises()
    const initialLists = listStacks.mock.calls.length
    const initialReconciliations = reconcileStack.mock.calls.length

    watchFor(tabId).invalidate()
    await flushPromises()

    expect(listStacks).toHaveBeenCalledTimes(initialLists + 1)
    expect(reconcileStack).toHaveBeenCalledTimes(initialReconciliations + 1)
    expect(reconcileStack).toHaveBeenLastCalledWith('/repo', stack)
  })

  it('coalesces a watch burst while a stack reload is in flight', async () => {
    const { store, tabId } = setup()
    store.setTabWatchStatus(tabId, { kind: 'active', message: '' })
    await flushPromises()
    listStacks.mockClear()
    let release: (value: unknown) => void = () => { throw new Error('Stack reload did not start') }
    listStacks.mockImplementationOnce(() => new Promise(resolve => { release = resolve }))

    watchFor(tabId).invalidate()
    watchFor(tabId).invalidate()
    await flushPromises()
    expect(listStacks).toHaveBeenCalledOnce()
    watchFor(tabId).invalidate()
    release({ status: 'ok', data: { stacks: [], candidates: [], rejected: [], discoveryState: 'available' } })
    await flushPromises()

    expect(listStacks).toHaveBeenCalledOnce()
  })

  it('checks a peer stack revision on focus without reloading unchanged stacks', async () => {
    setup()
    await flushPromises()
    const initialLists = listStacks.mock.calls.length

    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(listStacks).toHaveBeenCalledTimes(initialLists)

    stackRevision.mockResolvedValue({ status: 'ok', data: 1 })
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(listStacks).toHaveBeenCalledTimes(initialLists + 1)
  })

  it('reloads a peer stack revision during reconciliation without a ref move', async () => {
    const { store } = setup()
    await flushPromises()
    const initialLists = listStacks.mock.calls.length
    const initialRefreshes = vi.mocked(store.refreshRepository).mock.calls.length

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(listStacks).toHaveBeenCalledTimes(initialLists)

    stackRevision.mockResolvedValue({ status: 'ok', data: 1 })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(listStacks).toHaveBeenCalledTimes(initialLists + 1)
    expect(store.refreshRepository).toHaveBeenCalledTimes(initialRefreshes + 2)
    expect(getToken).toHaveBeenLastCalledWith('/repo')
  })

  it('keeps repository refresh ready when the stack revision is unavailable', async () => {
    const { store, stacks } = setup()
    await flushPromises()
    stackRevision.mockResolvedValue({ status: 'error', error: { code: 'repository_not_found', message: 'Repository unavailable' } })

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)

    expect(store.refreshState).toBe('ready')
    expect(stacks.stateFor('/repo').loadState).toBe('error')
    expect(stacks.stateFor('/repo').loadError?.code).toBe('repository_not_found')
  })

  it('waits for the QA fixture change token before completing the open refresh', async () => {
    control.reset()
    let release: () => void = () => { throw new Error('Change-token check did not start') }
    getToken.mockImplementation(() => new Promise<void>(resolve => { release = resolve }).then(async () => ({
      status: 'ok', data: await internals.invoke('get_repository_change_token', { repoPath: '/repo' }),
    })))
    const { store, refresh } = setup()
    expect(store.refreshState).toBe('loading')
    expect(store.refreshError).toBeNull()
    expect(refresh).not.toHaveBeenCalled()

    release()
    await flushPromises()
    expect(control.log.filter(entry => entry.command === 'get_repository_change_token')).toHaveLength(1)
    expect(store.refreshState).toBe('ready')
    expect(store.refreshError).toBeNull()
    expect(refresh).toHaveBeenCalledOnce()
  })

  it('uses native invalidations without walking change tokens and retains periodic reconciliation', async () => {
    const { store, refresh, tabId } = setup()
    store.setTabWatchStatus(tabId, { kind: 'active', message: '' })
    await flushPromises()
    const initialChecks = getToken.mock.calls.length
    expect(initialChecks).toBe(1)
    const initialRefreshes = refresh.mock.calls.length
    expect(initialRefreshes).toBe(1)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs * 2)
    expect(getToken).toHaveBeenCalledTimes(initialChecks)
    watchFor(tabId).invalidate()
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(initialRefreshes + 1)
    expect(getToken).toHaveBeenCalledTimes(initialChecks)
    expect(watchFor(tabId).rebuild).toHaveBeenCalledOnce()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.reconciliationMs)
    expect(getToken).toHaveBeenCalledTimes(initialChecks + 1)
    expect(refresh).toHaveBeenCalledTimes(initialRefreshes + 2)
    expect(refresh).toHaveBeenLastCalledWith(tabId, false)
  })

  it.each(['result', 'rejection'] as const)('keeps a saturated change-token %s pending through repeated reads', async response => {
    const { store, refresh } = setup()
    await flushPromises()
    const busy = { code: TRANSIENT_ERROR_CODE.schedulerSaturated, message: 'Repository scheduler is busy.' }
    const busyReads = TRANSIENT_READ_RETRY.attempts + 1
    for (let attempt = 0; attempt < busyReads; attempt += 1) {
      if (response === 'result') getToken.mockResolvedValueOnce({ status: 'error', error: busy })
      else getToken.mockRejectedValueOnce(busy)
    }

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)

    expect(getToken).toHaveBeenCalledTimes(2)
    expect(store.refreshState).toBe('loading')
    expect(store.refreshError).toBeNull()
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.filter(item => item.failure?.code === busy.code)).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs * busyReads)
    expect(getToken).toHaveBeenCalledTimes(busyReads + 2)
    expect(refresh).toHaveBeenCalledTimes(2)
    expect(store.refreshState).toBe('ready')
    expect(store.refreshError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('reschedules the shorter fallback check when the native watcher fails', async () => {
    const { store, tabId } = setup()
    store.setTabWatchStatus(tabId, { kind: 'active', message: '' })
    await flushPromises()
    store.setTabWatchStatus(tabId, { kind: 'polling', message: 'watcher failed' })
    await nextTick()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(getToken).toHaveBeenCalledTimes(2)
  })
  it('reconciles status without requesting unchanged graph data on every periodic check', async () => {
    const { refresh } = setup()
    await flushPromises()
    expect(getToken).toHaveBeenCalledWith('/repo')
    expect(refresh).toHaveBeenCalledTimes(1)
    const ticks = 3
    for (let tick = 1; tick <= ticks; tick += 1) {
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
      expect(getToken).toHaveBeenCalledTimes(tick + 1)
      expect(refresh).toHaveBeenCalledTimes(tick + 1)
      expect(refresh).toHaveBeenLastCalledWith('tab-a', true)
    }
    expect(refresh).toHaveBeenCalledTimes(ticks + 1)
    expect(watchFor('tab-a').rebuild).not.toHaveBeenCalled()
  })
  it('rebuilds the native watcher only when a reconciled token actually changed', async () => {
    const { store, refresh, tabId } = setup()
    store.setTabWatchStatus(tabId, { kind: 'active', message: '' })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.reconciliationMs)
    expect(refresh).toHaveBeenCalledTimes(2)
    expect(watchFor(tabId).rebuild).not.toHaveBeenCalled()
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.reconciliationMs)
    expect(refresh).toHaveBeenCalledTimes(3)
    expect(refresh).toHaveBeenLastCalledWith(tabId, false)
    expect(watchFor(tabId).rebuild).toHaveBeenCalledOnce()
  })
  it('reads the graph when its filter changes despite an unchanged repository token', async () => {
    const { refresh } = setup()
    await flushPromises()
    seedGraphFilter('/repo', { hiddenRefs: ['refs/heads/other'], soloRef: null })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenLastCalledWith('tab-a', false)
  })
  it('reloads on foreground wake even when the bounded token is unchanged', async () => {
    const { refresh } = setup()
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(getToken).toHaveBeenCalledTimes(2)
    expect(refresh).toHaveBeenCalledTimes(2)
  })
  it('discards a periodic reconciliation that resolves after the repository changed', async () => {
    const { store, refresh } = setup()
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    let resolve!: (value: { status: 'ok'; data: string }) => void
    getToken.mockReturnValueOnce(new Promise(done => { resolve = done }))
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(getToken).toHaveBeenCalledTimes(2)
    expect(refresh).toHaveBeenCalledTimes(1)
    store.repoPath = '/other'
    await nextTick()
    await flushPromises()
    expect(getToken).toHaveBeenCalledTimes(3)
    expect(getToken).toHaveBeenLastCalledWith('/other')
    expect(refresh).toHaveBeenCalledTimes(2)
    resolve({ status: 'ok', data: TOKEN_B })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(2)
  })
  it('pauses when hidden and checks immediately on returning to the app', async () => {
    const { refresh } = setup()
    await flushPromises()
    visibility = 'hidden'
    document.dispatchEvent(new Event('visibilitychange'))
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs * 3)
    expect(getToken).toHaveBeenCalledTimes(1)
    visibility = 'visible'
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(2)
    wrapper!.unmount()
    wrapper = undefined
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs * 3)
    expect(getToken).toHaveBeenCalledTimes(2)
  })
  it('coalesces focus bursts and ignores an old repository token', async () => {
    let resolve!: (value: { status: 'ok'; data: string }) => void
    getToken.mockReturnValueOnce(new Promise(done => { resolve = done }))
    const { store, refresh } = setup()
    window.dispatchEvent(new Event('focus'))
    window.dispatchEvent(new Event('focus'))
    expect(getToken).toHaveBeenCalledTimes(1)
    store.repoPath = '/other'
    await nextTick()
    await flushPromises()
    expect(getToken).toHaveBeenCalledTimes(2)
    expect(refresh).toHaveBeenCalledTimes(1)
    resolve({ status: 'ok', data: TOKEN_B })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('keeps each tab change token so a bare switch never refreshes', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', loadState: 'ready' })
    store.registerTab('tab-b')
    const parked = store.tabStates['tab-b']
    if (parked === undefined) throw new Error('Missing parked tab-b state')
    expect(parked.loadState).not.toBe('ready')
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)

    store.activateTab('tab-b')
    await flushPromises()
    store.activateTab('tab-a')
    await flushPromises()
    // NGG-240 C2: per-tab controllers ignore tab activation, so a bare
    // switch replays neither the token check nor the refresh.
    expect(getToken).toHaveBeenCalledTimes(1)
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('refreshes each ready tab exactly once across a round trip and skips repeat visits', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo-a', loadState: 'ready' })
    store.registerTab('tab-b')
    const parkedB = store.tabStates['tab-b']
    if (parkedB === undefined) throw new Error('Missing parked tab-b state')
    parkedB.repoPath = '/repo-b'
    parkedB.loadState = 'ready'
    const readyTabCount = Object.keys(store.tabStates).length + 1
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()

    store.activateTab('tab-b')
    await flushPromises()
    store.activateTab('tab-a')
    await flushPromises()
    store.activateTab('tab-b')
    await flushPromises()

    expect(refresh).toHaveBeenCalledTimes(readyTabCount)
  })
  it('reports failed checks and retries without accepting a malformed token', async () => {
    getToken.mockResolvedValueOnce({ status: 'ok', data: 'malformed' })
    const { store, refresh } = setup()
    await flushPromises()
    expect(store.refreshError?.code).toBe('validation')
    expect(refresh).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('retries an identity change during the token read without disabling the repository', async () => {
    const identity = { code: 'repository_identity_changed', message: 'Repository changed.' }
    getToken.mockResolvedValueOnce({ status: 'error', error: identity })
    const { store, refresh } = setup()
    await flushPromises()
    expect(getToken).toHaveBeenCalledOnce()
    expect(store.loadState).toBe('ready')
    expect(store.refreshError).toBeNull()
    expect(refresh).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(getToken).toHaveBeenCalledTimes(2)
    expect(refresh).toHaveBeenCalledOnce()
    expect(getWorktreeOverlaps).toHaveBeenCalledOnce()
    expect(store.loadState).toBe('ready')
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('keeps a wrapped identity rejection out of the message centre', async () => {
    const identity = { ipcError: { code: 'repository_identity_changed', message: 'Repository changed.' } }
    stackRevision.mockRejectedValueOnce(identity)
    const { store, refresh } = setup()
    await flushPromises()
    expect(refresh).toHaveBeenCalledOnce()
    expect(store.loadState).toBe('ready')
    expect(store.refreshError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('preserves the message of a rejected token check with an unfamiliar code', async () => {
    const failure = { code: 'future_error_code', message: 'Authentication expired' }
    getToken.mockRejectedValueOnce(failure)
    let operationCalls = 0
    const { store, refresh } = setup('tab-a', subject => {
      subject.$onAction(({ name }) => {
        if (name === 'performAutomaticRefresh') operationCalls += 1
      })
    })
    const settle = vi.spyOn(store, 'settleRepositoryRefreshFailure')
    await flushPromises()
    expect(operationCalls).toBe(1)
    expect(settle).toHaveBeenCalledOnce()
    expect(store.refreshState).toBe('error')
    expect(store.refreshError).toEqual({ code: 'ipc', message: failure.message })
    expect(refresh).not.toHaveBeenCalled()
    const messages = useMessagesStore().items.filter(item => item.text === failure.message)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.count).toBe(1)
  })
  it('discards a token rejection settled while the window is hidden', async () => {
    let rejectToken!: (reason: unknown) => void
    getToken.mockImplementationOnce(() => new Promise((_resolve, reject) => { rejectToken = reject }))
    const { store, refresh } = setup()
    await flushPromises()
    expect(getToken).toHaveBeenCalledOnce()
    visibility = 'hidden'
    document.dispatchEvent(new Event('visibilitychange'))
    rejectToken({ code: 'ipc', message: 'Hidden token failure' })
    await flushPromises()
    expect(refresh).not.toHaveBeenCalled()
    expect(store.refreshError).toBeNull()
    expect(store.refreshState).not.toBe('error')
    expect(useMessagesStore().items.filter(item => item.text === 'Hidden token failure')).toHaveLength(0)
  })
  it('uses the refresh fallback for a rejected token check with an empty message', async () => {
    getToken.mockRejectedValueOnce({ code: 'future_error_code', message: '' })
    const { store, refresh } = setup()
    await flushPromises()
    expect(store.refreshState).toBe('error')
    expect(store.refreshError).toEqual({ code: 'ipc', message: REFRESH_COPY.failed })
    expect(refresh).not.toHaveBeenCalled()
  })
  it('keeps a refresh error when staging blocks a token-triggered retry', async () => {
    const { store, refresh } = setup()
    await flushPromises()
    const failure = { code: 'ipc' as const, message: 'Refresh failed' }
    store.refreshError = failure
    store.refreshState = 'error'
    store.stagingPending['file'] = true
    refresh.mockImplementationOnce(async () => {
      expect(store.stagingPending['file']).toBe(true)
      return false
    })

    window.dispatchEvent(new Event('focus'))
    await flushPromises()

    expect(refresh).toHaveBeenCalledTimes(2)
    expect(store.refreshState).toBe('error')
    expect(store.refreshError).toEqual(failure)

    delete store.stagingPending['file']
    window.dispatchEvent(new Event('focus'))
    await flushPromises()

    expect(refresh).toHaveBeenCalledTimes(3)
    expect(store.refreshState).toBe('ready')
    expect(store.refreshError).toBeNull()
  })
  it('retries a changed-token refresh as soon as staging clears', async () => {
    const { store, refresh } = setup()
    await flushPromises()
    expect(store.refreshState).toBe('ready')
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    store.stagingPending['file'] = true
    refresh.mockImplementationOnce(async () => {
      expect(store.stagingPending['file']).toBe(true)
      return false
    })

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenCalledTimes(2)
    expect(store.refreshState).toBe('ready')
    expect(store.refreshError).toBeNull()

    delete store.stagingPending['file']
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(3)
    expect(getToken).toHaveBeenCalledTimes(3)
    expect(store.refreshState).toBe('ready')
    expect(store.refreshError).toBeNull()
  })
  it('clears the updating indicator when a changed-token refresh is skipped and nothing retries it', async () => {
    const { store, refresh } = setup()
    await flushPromises()
    expect(store.refreshState).toBe('ready')
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    const states: string[] = []
    refresh.mockImplementation(async () => { states.push(store.refreshState); return false })

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(states).toEqual(['loading'])
    expect(store.refreshState).toBe('ready')
    expect(store.refreshError).toBeNull()

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(states.length).toBeGreaterThanOrEqual(2)
    expect(store.refreshState).toBe('ready')
  })
  it('retries a blocked local native invalidation as soon as staging clears', async () => {
    const { store, refresh, tabId } = setup()
    store.setTabWatchStatus(tabId, { kind: 'active', message: '' })
    await flushPromises()
    const initialChecks = getToken.mock.calls.length
    const initialRefreshes = refresh.mock.calls.length
    store.stagingPending['file'] = true
    refresh.mockResolvedValueOnce(false)

    watchFor(tabId).invalidate()
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(initialRefreshes + 1)
    expect(getToken).toHaveBeenCalledTimes(initialChecks)

    delete store.stagingPending['file']
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(initialRefreshes + 2)
    expect(getToken).toHaveBeenCalledTimes(initialChecks)
  })
  it('retries when staging clears before an in-flight refresh reports it was blocked', async () => {
    const { store, refresh } = setup()
    await flushPromises()
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    store.stagingPending['file'] = true
    let resolveBlocked!: (refreshed: boolean) => void
    refresh.mockImplementationOnce(() => new Promise(resolve => { resolveBlocked = resolve }))

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenCalledTimes(2)
    expect(store.refreshState).toBe('loading')

    delete store.stagingPending['file']
    await nextTick()
    expect(refresh).toHaveBeenCalledTimes(2)
    resolveBlocked(false)
    await flushPromises()

    expect(refresh).toHaveBeenCalledTimes(3)
    expect(getToken).toHaveBeenCalledTimes(3)
    expect(store.refreshState).toBe('ready')
    expect(store.refreshError).toBeNull()
  })
  it('skips the duplicate open refresh when loadRepository seeded the same change token', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', loadState: 'ready', loadChangeToken: TOKEN_A })
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()
    expect(getToken).toHaveBeenCalledWith('/repo')
    expect(refresh).not.toHaveBeenCalled()
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('leaves the lane to the store default for token, focus and native refreshes', async () => {
    const { store, refresh, tabId } = setup()
    await flushPromises()
    refresh.mockClear()
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenCalledTimes(1)
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(2)
    store.setTabWatchStatus(tabId, { kind: 'active', message: '' })
    watchFor(tabId).invalidate()
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(3)
    const optionsPerCall = refresh.mock.calls.map(call => call[2])
    expect(optionsPerCall).toHaveLength(refresh.mock.calls.length)
    expect(optionsPerCall.every(options => options === undefined)).toBe(true)
  })
  it('still refreshes on open when the seeded token no longer matches the live one', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', loadState: 'ready', loadChangeToken: TOKEN_A })
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
  })
})
