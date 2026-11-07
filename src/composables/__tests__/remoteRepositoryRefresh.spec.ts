import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick } from 'vue'
import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import { isRemoteRepositoryEvent } from '@/composables/remoteRepositoryEvents'
import { useRepositoryStore } from '@/stores/repository'

const mocks = vi.hoisted(() => ({ token: vi.fn(), stackRevision: vi.fn(), listStacks: vi.fn(), listen: vi.fn(), unlisten: vi.fn(), watch: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ listen: mocks.listen }) }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getRepositoryChangeToken: mocks.token, stackRevision: mocks.stackRevision, listStacksForRepository: mocks.listStacks } }))
vi.mock('@/composables/useRepositoryWatch', () => ({ useRepositoryWatch: mocks.watch }))
const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const GRANT = 'grant_12345678901'
const ENDPOINT = `remote://${SESSION.length}-${SESSION}-${INCARNATION}/${GRANT}`
let callback: (event: { payload: unknown }) => void
let wrapper: VueWrapper | undefined
function event(sequence = '9007199254740993') {
  return { schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION,
    event: { type: 'invalidated', epoch: '9007199254740993', sequence, generation: '18446744073709551615', kind: 'changed' } }
}
function reconnectCatalog() {
  const nextSession = 'session_b_1234567'
  return { schemaVersion: 1, sessionId: nextSession, incarnation: 'incarnation_67890',
    daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 }, repositories: [{
      endpoint: `remote://${nextSession.length}-${nextSession}-incarnation_67890/${GRANT}`,
      grantId: GRANT, label: 'gitvane', repositoryPath: '/home/ada/project',
    }] }
}
function emit(payload: unknown): void { callback({ payload }) }
function setup() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  store.registerTab('remote-tab')
  store.$patch({ repoPath: ENDPOINT, loadState: 'ready' })
  const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  const cancel = vi.spyOn(store, 'cancelRepositoryRefresh')
  wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
  return { store, refresh, cancel }
}
beforeEach(() => {
  vi.useFakeTimers()
  mocks.token.mockReset().mockResolvedValue({ status: 'ok', data: 'a'.repeat(40) })
  mocks.stackRevision.mockReset().mockResolvedValue({ status: 'ok', data: 0 })
  mocks.listStacks.mockReset().mockResolvedValue({ status: 'ok', data: { stacks: [], candidates: [], rejected: [], discoveryState: 'available' } })
  mocks.unlisten.mockReset()
  mocks.listen.mockReset().mockImplementation((_name, handler) => { callback = handler; return Promise.resolve(mocks.unlisten) })
  mocks.watch.mockReset().mockImplementation(() => ({ stop: vi.fn(), rebuild: vi.fn() }))
  vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible')
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.restoreAllMocks(); vi.useRealTimers() })
describe('remote invalidation in the existing tab controller', () => {
  it('accepts scoped reconnect events and refuses a mismatched replacement catalog', () => {
    const old = { schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION }
    const catalog = reconnectCatalog()
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'reconnecting' } })).toBe(true)
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'reconnected', catalog } })).toBe(true)
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'reconnected', catalog: {
      ...catalog, repositories: [{ ...catalog.repositories[0], endpoint: ENDPOINT }],
    } } })).toBe(false)
  })
  it('accepts a staging job registration and refuses a malformed job', () => {
    const old = { schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION }
    const job = { queryKey: `remote-resource-staging:${SESSION}:${INCARNATION}`, sequence: 2 }
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'stagingJobRegistered', job } })).toBe(true)
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'stagingJobRegistered', job: { ...job, sequence: -1 } } })).toBe(false)
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'stagingJobRegistered', job: { ...job, sequence: 4294967295 } } })).toBe(true)
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'stagingJobRegistered', job: { ...job, sequence: 4294967296 } } })).toBe(false)
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'stagingJobRegistered', job: { ...job, sequence: 1.5 } } })).toBe(false)
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'stagingJobRegistered' } })).toBe(false)
    expect(isRemoteRepositoryEvent({ ...old, event: { type: 'stagingJobRegistered', job, extra: true } })).toBe(false)
  })
  it('requires a valid requested repository path in reconnect catalogs', () => {
    const catalog = reconnectCatalog()
    const old = { schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION }
    const reconnected = (candidate: unknown) => isRemoteRepositoryEvent({
      ...old, event: { type: 'reconnected', catalog: candidate },
    })
    expect(reconnected(catalog)).toBe(true)
    expect(reconnected({ ...catalog, repositories: [{
      endpoint: catalog.repositories[0]!.endpoint, grantId: GRANT, label: 'gitvane',
    }] })).toBe(false)
    expect(reconnected({ ...catalog, repositories: [{
      ...catalog.repositories[0], repositoryPath: '/home/ada/../project',
    }] })).toBe(false)
    expect(reconnected({ ...catalog, repositories: [{
      ...catalog.repositories[0], repositoryPath: '/home/ada/project space',
    }] })).toBe(false)
  })
  it('coalesces scoped native events without local watcher or token polling and retains exact u64 order', async () => {
    const { refresh } = setup()
    await flushPromises()
    expect(mocks.listen).toHaveBeenCalledWith('remote-repository-event', expect.any(Function))
    expect(mocks.watch).toHaveBeenCalledTimes(1)
    expect(mocks.watch.mock.calls[0]![1].value).toBeNull()
    expect(refresh).not.toHaveBeenCalled()
    emit(event())
    emit(event('9007199254740994'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(refresh).toHaveBeenCalledWith('remote-tab')
    emit(event())
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    emit(event('9007199254740995'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(2)
    window.dispatchEvent(new Event('focus'))
    await vi.advanceTimersByTimeAsync(600_000)
    expect(refresh).toHaveBeenCalledTimes(2)
    expect(mocks.token).not.toHaveBeenCalled()
  })
  it('rejects malformed identity and decimal counters with populated valid controls', async () => {
    const { refresh } = setup()
    await flushPromises()
    const invalid = [
      { ...event(), sessionId: 'different_1234567' },
      { ...event(), incarnation: 'different_1234567' },
      { ...event(), schemaVersion: 2 },
      ...['0', '18446744073709551616', '01', '-1', '1.0', '1e3', '', 9007199254740992].map(sequence => ({ ...event(), event: { ...event().event, sequence } })),
      { ...event(), extra: true },
      { ...event(), event: { ...event().event, epoch: '0' } },
      { ...event(), event: { ...event().event, generation: '0' } },
    ]
    const observed = invalid.map(value => { emit(value); return isRemoteRepositoryEvent(value) })
    expect(observed).toHaveLength(14)
    expect(observed.every(value => !value)).toBe(true)
    await flushPromises()
    expect(refresh).not.toHaveBeenCalled()
    emit(event())
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('retains a remote invalidation received during loading until ready', async () => {
    const { store, refresh } = setup()
    await flushPromises()
    store.loadState = 'loading'
    await nextTick()
    emit(event())
    await flushPromises()
    expect(refresh).not.toHaveBeenCalled()
    store.loadState = 'ready'
    await nextTick()
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(refresh).toHaveBeenCalledWith('remote-tab')
    expect(mocks.token).not.toHaveBeenCalled()
  })
  it('reports a failed listener when a later tab becomes remote without polling', async () => {
    mocks.listen.mockRejectedValueOnce(new Error('fixture listener refused'))
    const { store } = setup()
    store.repoPath = '/local'
    await flushPromises()
    store.repoPath = ENDPOINT
    store.loadState = 'ready'
    await nextTick()
    await flushPromises()
    expect(store.refreshError).toEqual({ code: 'ipc', message: 'Remote repository notifications unavailable.' })
    expect(mocks.token.mock.calls.every(call => call[0] === '/local')).toBe(true)
    expect(mocks.token.mock.calls.length).toBeGreaterThan(0)
  })
  it('retains one pending refresh during in-flight work and defers blocked refresh until wake', async () => {
    const { refresh } = setup()
    let finish!: (value: boolean) => void
    refresh.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    await flushPromises()
    emit(event())
    await flushPromises()
    emit(event('9007199254740994'))
    emit(event('9007199254740995'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    finish(true)
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(2)
    refresh.mockResolvedValueOnce(false)
    emit(event('9007199254740996'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(3)
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(4)
    expect(mocks.token).not.toHaveBeenCalled()
  })
  it('refuses retired sessions across tab replacement and discards late window callbacks', async () => {
    const { store, refresh, cancel } = setup()
    await flushPromises()
    emit(event())
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    emit({ ...event(), event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    expect(cancel).toHaveBeenCalledWith('remote-tab')
    expect(store.refreshState).toBe('error')
    store.repoPath = '/local'
    await nextTick()
    await flushPromises()
    const localRefreshes = refresh.mock.calls.length
    expect(mocks.token).toHaveBeenCalledWith('/local')
    store.repoPath = ENDPOINT
    await nextTick()
    emit(event('9007199254740994'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(localRefreshes)
    wrapper!.unmount()
    wrapper = undefined
    expect(mocks.unlisten).toHaveBeenCalledTimes(1)
    emit(event('9007199254740995'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(localRefreshes)
  })
  it('drops an event queued before repository replacement and releases a late subscription', async () => {
    const { store, refresh } = setup()
    await flushPromises()
    emit(event())
    store.repoPath = '/replacement'
    await nextTick()
    await flushPromises()
    expect(refresh.mock.calls.every(call => call[0] === 'remote-tab')).toBe(true)
    expect(mocks.token).toHaveBeenCalledWith('/replacement')
    const count = refresh.mock.calls.length
    expect(count).toBeGreaterThan(0)
    emit(event('9007199254740994'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(count)
    wrapper!.unmount()
    wrapper = undefined
    let resolve!: (value: () => void) => void
    mocks.listen.mockImplementationOnce(() => new Promise(done => { resolve = done }))
    setup()
    wrapper!.unmount()
    wrapper = undefined
    const release = vi.fn()
    resolve(release)
    await flushPromises()
    expect(release).toHaveBeenCalledTimes(1)
  })
})
