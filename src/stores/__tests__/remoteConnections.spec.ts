import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { RemoteConnectionCatalog, RemoteRepositoryEvent } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  registerWindow: vi.fn(), connect: vi.fn(), closeWindow: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useRemoteConnectionsStore } = await import('@/stores/remoteConnections')

const DRAFT = { host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'gitvane' }
const ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'

function catalog(overrides: Partial<RemoteConnectionCatalog> = {}): RemoteConnectionCatalog {
  return {
    schemaVersion: 1, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
    repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane' }],
    ...overrides,
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

describe('useRemoteConnectionsStore connect', () => {
  it('rejects an invalid draft locally without dispatching any IPC call', async () => {
    const store = useRemoteConnectionsStore()
    const result = await store.connect({ ...DRAFT, host: '-bad-host' })
    expect(result).toBeNull()
    expect(store.validationFailure?.field).toBe('host')
    expect(commands.registerWindow).not.toHaveBeenCalled()
    expect(commands.connect).not.toHaveBeenCalled()
  })

  it('registers the window once then stores a connected record keyed by endpoint', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
    const store = useRemoteConnectionsStore()
    const first = await store.connect(DRAFT)
    const second = await store.connect(DRAFT)
    expect(first).not.toBeNull()
    expect(second).not.toBeNull()
    expect(commands.registerWindow).toHaveBeenCalledTimes(1)
    expect(commands.connect).toHaveBeenCalledTimes(2)
    const record = store.recordFor(ENDPOINT)
    expect(record).not.toBeNull()
    expect(record).toMatchObject({
      endpoint: ENDPOINT, host: DRAFT.host, user: DRAFT.user, port: DRAFT.port,
      path: DRAFT.path, label: 'gitvane', health: { status: 'connected' },
    })
  })

  it('surfaces the typed RemoteConnectFailure and message on an IPC error, without a record', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_connect', message: 'host unreachable', remoteConnect: { schemaVersion: 1, code: 'tunnelFailed', phase: 'launch' } },
    })
    const store = useRemoteConnectionsStore()
    const result = await store.connect(DRAFT)
    expect(result).toBeNull()
    expect(store.connectFailure).toEqual({ schemaVersion: 1, code: 'tunnelFailed', phase: 'launch' })
    expect(store.connectError).toBe('host unreachable')
    expect(store.recordFor(ENDPOINT)).toBeNull()
  })

  it('surfaces a registration failure and never calls connect', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'no window' } })
    const store = useRemoteConnectionsStore()
    const result = await store.connect(DRAFT)
    expect(result).toBeNull()
    expect(commands.connect).not.toHaveBeenCalled()
    expect(store.connectError).toBe('no window')
  })

  it('de-duplicates two concurrent registrations into a single registerWindow call', async () => {
    let resolveRegister!: (value: { status: 'ok'; data: null }) => void
    commands.registerWindow.mockReturnValue(new Promise(resolve => { resolveRegister = resolve }))
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
    const store = useRemoteConnectionsStore()
    const concurrent = [store.ensureWindowRegistered(), store.ensureWindowRegistered()]
    resolveRegister({ status: 'ok', data: null })
    const [first, second] = await Promise.all(concurrent)
    expect(first).toBe(true)
    expect(second).toBe(true)
    expect(commands.registerWindow).toHaveBeenCalledTimes(1)
  })
})

describe('useRemoteConnectionsStore applyEvent', () => {
  async function connected() {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
    const store = useRemoteConnectionsStore()
    await store.connect(DRAFT)
    return store
  }

  it('transitions a connected record to invalidated on an Invalidated event', async () => {
    const store = await connected()
    const event: RemoteRepositoryEvent = {
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      event: { type: 'invalidated', epoch: '1', sequence: '1', generation: '1', kind: 'changed' },
    }
    store.applyEvent(event)
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })
  })

  it('transitions to a terminal disconnected health for both disconnect reasons, never a reconnecting one', async () => {
    for (const reason of ['requested', 'transportLost'] as const) {
      const store = await connected()
      store.applyEvent({
        schemaVersion: 1, endpoint: ENDPOINT, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
        event: { type: 'disconnected', reason },
      })
      const health = store.recordFor(ENDPOINT)?.health
      expect(health).toEqual({ status: 'disconnected', reason })
      expect(health?.status).not.toBe('reconnecting')
    }
  })

  it('ignores an event for an endpoint with no live record', async () => {
    const store = await connected()
    expect(() => store.applyEvent({
      schemaVersion: 1, endpoint: 'remote://16-other_session_1234-other_incarnation/grant',
      sessionId: 'other_session_1234', incarnation: 'other_incarnation',
      event: { type: 'disconnected', reason: 'requested' },
    })).not.toThrow()
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'connected' })
  })
})

describe('useRemoteConnectionsStore connectAgain and closeWindow', () => {
  it('connectAgain reissues connect with the stored draft fields, not a resumed session', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
    const store = useRemoteConnectionsStore()
    await store.connect(DRAFT)
    commands.connect.mockClear()
    await store.connectAgain(ENDPOINT)
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({
      host: DRAFT.host, user: DRAFT.user, port: DRAFT.port, repository: { label: 'gitvane', path: DRAFT.path },
    }))
  })

  it('closeWindow clears every stored record even when the IPC call throws', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
    commands.closeWindow.mockRejectedValue(new Error('window already gone'))
    const store = useRemoteConnectionsStore()
    await store.connect(DRAFT)
    expect(store.recordFor(ENDPOINT)).not.toBeNull()
    await store.closeWindow()
    expect(store.recordFor(ENDPOINT)).toBeNull()
    expect(store.windowRegistered).toBe(false)
  })
})
