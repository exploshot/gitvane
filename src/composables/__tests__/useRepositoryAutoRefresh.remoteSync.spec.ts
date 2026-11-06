import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick } from 'vue'

import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import { isRemoteRepositoryEvent, REMOTE_REFRESH_COPY } from '@/composables/remoteRepositoryEvents'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import type { RemoteRepositoryEvent } from '@/types/generated/bindings'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const commands = vi.hoisted(() => ({
  getRepositoryChangeToken: vi.fn(), getCommitIndexStatus: vi.fn(), getRepositoryStatus: vi.fn(),
  getCommitGraph: vi.fn(), listBranches: vi.fn(), listRemotes: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/composables/useRepositoryWatch', () => ({
  useRepositoryWatch: () => ({ rebuild: vi.fn().mockResolvedValue(undefined), stop: vi.fn() }),
}))
const mocks = vi.hoisted(() => ({ listen: vi.fn(), unlisten: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ listen: mocks.listen }) }))

const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const GRANT = 'grant_12345678901'
const ENDPOINT = `remote://${SESSION.length}-${SESSION}-${INCARNATION}/${GRANT}`
let callback: (event: { payload: unknown }) => void
let wrapper: VueWrapper | undefined

function invalidatedEvent(sequence: string, sessionId = SESSION): RemoteRepositoryEvent {
  return {
    schemaVersion: 1, endpoint: `remote://${sessionId.length}-${sessionId}-${INCARNATION}/${GRANT}`, sessionId, incarnation: INCARNATION,
    event: { type: 'invalidated', epoch: '1', sequence, generation: '1', kind: 'changed' },
  }
}

function disconnectedEvent(): RemoteRepositoryEvent {
  return {
    schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION,
    event: { type: 'disconnected', reason: 'transportLost', cause: null },
  }
}

beforeEach(() => {
  commands.getRepositoryChangeToken.mockReset().mockResolvedValue({ status: 'ok', data: 'a'.repeat(40) })
  commands.getCommitIndexStatus.mockReset().mockResolvedValue({ status: 'ok', data: null })
  commands.getRepositoryStatus.mockReset().mockResolvedValue({ status: 'ok', data: { head: null, headSha: null, detached: false, entries: [] } })
  commands.getCommitGraph.mockReset()
  commands.listBranches.mockReset()
  commands.listRemotes.mockReset()
  mocks.unlisten.mockReset()
  mocks.listen.mockReset().mockImplementation((_name, handler) => { callback = handler; return Promise.resolve(mocks.unlisten) })
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.restoreAllMocks() })

function setup() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const remoteConnections = useRemoteConnectionsStore(pinia)
  store.registerTab('tab-a')
  store.$patch({ repoPath: ENDPOINT, loadState: 'ready' })
  remoteConnections.$patch({
    connections: {
      [ENDPOINT]: {
        endpoint: ENDPOINT, host: 'box-96core', user: null, port: 22, path: '/home/ada/project', label: 'gitvane',
        sessionId: SESSION, incarnation: INCARNATION, daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
      },
    },
  })
  wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
  return { store, remoteConnections }
}

describe('remote invalidation settles the connection pill', () => {
  it('settles an initial load with pending graph and branch reads when the session disconnects', async () => {
    const { store } = setup()
    await flushPromises()
    let resolveGraph!: (value: unknown) => void
    let resolveBranches!: (value: unknown) => void
    let resolveRemotes!: (value: unknown) => void
    commands.getCommitGraph.mockReturnValueOnce(new Promise(resolve => { resolveGraph = resolve }))
    commands.listBranches.mockReturnValueOnce(new Promise(resolve => { resolveBranches = resolve }))
    commands.listRemotes.mockReturnValueOnce(new Promise(resolve => { resolveRemotes = resolve }))
    const load = store.loadRepository(ENDPOINT)
    await flushPromises()
    expect(commands.getCommitGraph).toHaveBeenCalledOnce()
    expect(commands.listBranches).toHaveBeenCalledOnce()
    expect(commands.listRemotes).toHaveBeenCalledOnce()
    expect(store.loadState).toBe('loading')
    const generation = store.loadGeneration
    callback({ payload: disconnectedEvent() })
    await flushPromises()
    expect(store.loadGeneration).toBeGreaterThan(generation)
    expect(store.loadState).toBe('error')
    expect(store.error?.code).toBe('remote_connect')
    expect(store.branchLoadError?.code).toBe('remote_connect')
    expect(store.remoteEntriesError?.code).toBe('remote_connect')
    resolveGraph({ status: 'ok', data: { nodes: [], layout: [] } })
    resolveBranches({ status: 'ok', data: [] })
    resolveRemotes({ status: 'ok', data: [] })
    await load
    await flushPromises()
    expect(store.loadState).toBe('error')
    expect(store.error?.code).toBe('remote_connect')
    expect(store.branchesLoaded).toBe(false)
    expect(store.remoteEntriesLoaded).toBe(false)
  })

  it('keeps a remote repository available when notifications cannot be registered', async () => {
    mocks.listen.mockRejectedValueOnce(new Error('listener unavailable'))
    const { store } = setup()
    await flushPromises()
    expect(store.loadState).toBe('ready')
    expect(store.branchLoadError).toBeNull()
    expect(store.remoteEntriesError).toBeNull()
    expect(store.refreshError).toEqual({ code: 'ipc', message: REMOTE_REFRESH_COPY.unavailable })
    expect(store.refreshState).toBe('error')
  })

  it('shows syncing while the triggered refresh is in flight, then settles to connected once it resolves', async () => {
    let resolveRefresh!: (value: boolean) => void
    const { store, remoteConnections } = setup()
    const refresh = vi.spyOn(store, 'refreshRepository').mockReturnValue(new Promise(resolve => { resolveRefresh = resolve }))
    await flushPromises()

    remoteConnections.applyEvent(invalidatedEvent('1'))
    expect(remoteConnections.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })

    callback({ payload: invalidatedEvent('1') })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(remoteConnections.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })

    resolveRefresh(true)
    await flushPromises()
    expect(remoteConnections.recordFor(ENDPOINT)?.health).toEqual({ status: 'connected' })
  })

  it('settles back to connected even when the invalidation-triggered refresh fails', async () => {
    let resolveRefresh!: (value: boolean) => void
    const { store, remoteConnections } = setup()
    vi.spyOn(store, 'refreshRepository').mockReturnValue(new Promise(resolve => { resolveRefresh = resolve }))
    await flushPromises()

    remoteConnections.applyEvent(invalidatedEvent('1'))
    callback({ payload: invalidatedEvent('1') })
    await flushPromises()
    expect(remoteConnections.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })

    resolveRefresh(false)
    await flushPromises()
    expect(remoteConnections.recordFor(ENDPOINT)?.health).toEqual({ status: 'connected' })
  })

  it('settles typed unavailable refresh failures and clears branch and remote availability', async () => {
    const { store, remoteConnections } = setup()
    await flushPromises()
    store.$patch({ branchesLoaded: true, remoteEntriesLoaded: true,
      refreshState: 'ready', refreshError: null })
    vi.spyOn(store, 'refreshRepository').mockImplementation(async () => {
      store.$patch({ refreshState: 'error', refreshError: { code: 'remote_connect', message: 'Session ended.' } })
      return false
    })

    const event = invalidatedEvent('1')
    remoteConnections.applyEvent(event)
    callback({ payload: event })
    await flushPromises()

    expect(store.branchLoadError?.code).toBe('remote_connect')
    expect(store.remoteEntriesError?.code).toBe('remote_connect')
    expect(store.branchesLoaded).toBe(false)
    expect(store.remoteEntriesLoaded).toBe(false)
    expect(store.refreshError?.code).toBe('remote_connect')
    expect(store.refreshState).toBe('error')
  })

  it('never resurrects a disconnected endpoint that disconnected while the settling refresh was in flight', async () => {
    let resolveRefresh!: (value: boolean) => void
    const { store, remoteConnections } = setup()
    vi.spyOn(store, 'refreshRepository').mockReturnValue(new Promise(resolve => { resolveRefresh = resolve }))
    await flushPromises()

    remoteConnections.applyEvent(invalidatedEvent('1'))
    callback({ payload: invalidatedEvent('1') })
    await flushPromises()

    remoteConnections.applyEvent(disconnectedEvent())
    callback({ payload: disconnectedEvent() })
    await flushPromises()
    expect(remoteConnections.recordFor(ENDPOINT)?.health).toEqual({ status: 'disconnected', reason: 'transportLost', cause: null })

    resolveRefresh(true)
    await flushPromises()
    expect(remoteConnections.recordFor(ENDPOINT)?.health).toEqual({ status: 'disconnected', reason: 'transportLost', cause: null })
  })

  it('releases disconnect state when the endpoint connection is forgotten', async () => {
    const { store, remoteConnections } = setup()
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    await flushPromises()

    callback({ payload: disconnectedEvent() })
    const connection = remoteConnections.recordFor(ENDPOINT)
    if (connection === null) throw new Error('Missing seeded remote connection')
    remoteConnections.forget(ENDPOINT)
    await nextTick()
    remoteConnections.connections[ENDPOINT] = { ...connection, health: { status: 'connected' } }
    await nextTick()
    callback({ payload: invalidatedEvent('1') })
    await flushPromises()

    expect(refresh).toHaveBeenCalledTimes(1)
  })

  it('releases disconnect state when a new session replaces the endpoint', async () => {
    const { store, remoteConnections } = setup()
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    await flushPromises()

    callback({ payload: disconnectedEvent() })
    const connection = remoteConnections.recordFor(ENDPOINT)
    if (connection === null) throw new Error('Missing seeded remote connection')
    const replacementSession = `${connection.sessionId}-replacement`
    const replacementEndpoint = `remote://${replacementSession.length}-${replacementSession}-${INCARNATION}/${GRANT}`
    remoteConnections.connections[replacementEndpoint] = {
      ...connection, endpoint: replacementEndpoint, sessionId: replacementSession, health: { status: 'connected' },
    }
    store.repoPath = replacementEndpoint
    remoteConnections.forget(ENDPOINT)
    await nextTick()
    const replacementEvent = invalidatedEvent('1', replacementSession)
    expect(isRemoteRepositoryEvent(replacementEvent)).toBe(true)
    callback({ payload: replacementEvent })
    await flushPromises()

    expect(refresh).toHaveBeenCalledTimes(1)
  })
})
