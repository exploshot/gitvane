import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent } from 'vue'

import { useRemoteConnectionsWindow } from '@/composables/useRemoteConnectionsWindow'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'

const mocks = vi.hoisted(() => ({ listen: vi.fn(), unlisten: vi.fn(), registerWindow: vi.fn(), connect: vi.fn(), closeWindow: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ listen: mocks.listen }) }))
vi.mock('@/types/generated/bindings', () => ({ commands: { registerWindow: mocks.registerWindow, connect: mocks.connect, closeWindow: mocks.closeWindow } }))

const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const GRANT = 'grant_12345678901'
const ENDPOINT = `remote://${SESSION.length}-${SESSION}-${INCARNATION}/${GRANT}`
let callback: (event: { payload: unknown }) => void
let wrapper: VueWrapper | undefined

function emit(payload: unknown): void { callback({ payload }) }

function setup() {
  const pinia = createPinia()
  const store = useRemoteConnectionsStore(pinia)
  wrapper = mount(defineComponent({ setup() { useRemoteConnectionsWindow(); return () => null } }), { global: { plugins: [pinia] } })
  return { store }
}

beforeEach(() => {
  mocks.registerWindow.mockReset().mockResolvedValue({ status: 'ok', data: null })
  mocks.connect.mockReset().mockResolvedValue({
    status: 'ok',
    data: {
      schemaVersion: 1, sessionId: SESSION, incarnation: INCARNATION, daemonVersion: 'daemon-1',
      repositories: [{ endpoint: ENDPOINT, grantId: GRANT, label: 'gitvane' }],
    },
  })
  mocks.closeWindow.mockReset().mockResolvedValue({ status: 'ok', data: null })
  mocks.unlisten.mockReset()
  mocks.listen.mockReset().mockImplementation((_name, handler) => { callback = handler; return Promise.resolve(mocks.unlisten) })
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.restoreAllMocks() })

describe('useRemoteConnectionsWindow', () => {
  it('registers the window and subscribes to the remote-repository-event stream once mounted', async () => {
    setup()
    await flushPromises()
    expect(mocks.registerWindow).toHaveBeenCalledTimes(1)
    expect(mocks.listen).toHaveBeenCalledWith('remote-repository-event', expect.any(Function))
  })

  it('applies a valid connected-endpoint event to the store and drops an event for an unknown endpoint', async () => {
    const { store } = setup()
    await flushPromises()
    await store.connect({ host: 'box-96core', user: '', port: 22, path: '/home/ada/project', label: 'gitvane' })
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'connected' })
    emit({
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION,
      event: { type: 'invalidated', epoch: '1', sequence: '1', generation: '1', kind: 'changed' },
    })
    await flushPromises()
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })
    emit({ not: 'a valid event' })
    await flushPromises()
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })
  })

  it('transitions a connected endpoint to a terminal disconnected health on transport loss, never reconnecting', async () => {
    const { store } = setup()
    await flushPromises()
    await store.connect({ host: 'box-96core', user: '', port: 22, path: '/home/ada/project', label: 'gitvane' })
    emit({
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION,
      event: { type: 'disconnected', reason: 'transportLost' },
    })
    await flushPromises()
    const health = store.recordFor(ENDPOINT)?.health
    expect(health).toEqual({ status: 'disconnected', reason: 'transportLost' })
    expect(health?.status).not.toBe('reconnecting')
  })

  it('closes the window and releases the listener on unmount', async () => {
    setup()
    await flushPromises()
    wrapper!.unmount()
    wrapper = undefined
    await flushPromises()
    expect(mocks.unlisten).toHaveBeenCalledTimes(1)
    expect(mocks.closeWindow).toHaveBeenCalledTimes(1)
  })
})
