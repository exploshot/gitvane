import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent } from 'vue'

import { REMOTE_EVENT_NAME } from '@/composables/remoteRepositoryEvents'
import { useRemoteConnectionsWindow } from '@/composables/useRemoteConnectionsWindow'
import { REMOTE_CLONE_PROGRESS_EVENT } from '@/constants/remoteClone'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { REMOTE_CONNECT_COPY, REMOTE_REPOSITORY_LISTENER_TASK_KEY } from '@/constants/remoteConnect'
import { useRemoteCloneStore } from '@/stores/remoteClone'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { REMOTE_CLONE_COPY, REMOTE_CLONE_LISTENER_TASK_KEY } from '@/constants/remoteClone'

vi.mock('@/composables/useRemoteWorkerOutput', () => ({ useRemoteWorkerOutput: vi.fn() }))

const mocks = vi.hoisted(() => ({
  listen: vi.fn(), unlisten: vi.fn(), registerWindow: vi.fn(), connect: vi.fn(), closeWindow: vi.fn(),
  startRemoteClone: vi.fn(), cancelRemoteClone: vi.fn(),
}))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ listen: mocks.listen }) }))
vi.mock('@/types/generated/bindings', () => ({
  commands: {
    registerWindow: mocks.registerWindow, connect: mocks.connect, closeWindow: mocks.closeWindow,
    startRemoteClone: mocks.startRemoteClone, cancelRemoteClone: mocks.cancelRemoteClone,
  },
}))

const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const GRANT = 'grant_12345678901'
const ENDPOINT = `remote://${SESSION.length}-${SESSION}-${INCARNATION}/${GRANT}`
const JOB = 'clone-job-fixture-one'
let callbacks: Map<string, (event: { payload: unknown }) => void>
let wrapper: VueWrapper | undefined

function emit(name: string, payload: unknown): void { callbacks.get(name)?.({ payload }) }

function setup() {
  const pinia = createPinia()
  const store = useRemoteConnectionsStore(pinia)
  const clones = useRemoteCloneStore(pinia)
  wrapper = mount(defineComponent({ setup() { useRemoteConnectionsWindow(); return () => null } }), { global: { plugins: [pinia] } })
  return { store, clones, pinia }
}

function seedCloneJob(clones: ReturnType<typeof useRemoteCloneStore>): void {
  clones.jobs[JOB] = {
    jobId: JOB, sessionId: SESSION, incarnation: INCARNATION, url: 'https://example.com/org/repo.git',
    destination: '/srv/repo', status: 'starting', stage: null, completedUnits: 0, totalUnits: null,
    headOid: null, failure: null, failureDetail: null, lastSequence: 0,
  }
}

beforeEach(() => {
  mocks.registerWindow.mockReset().mockResolvedValue({ status: 'ok', data: null })
  mocks.connect.mockReset().mockResolvedValue({
    status: 'ok',
    data: {
      schemaVersion: 1, sessionId: SESSION, incarnation: INCARNATION, daemonVersion: 'daemon-1', resourceBundleStatus: 'available',
      repositories: [{ endpoint: ENDPOINT, grantId: GRANT, label: 'gitvane', repositoryPath: '/home/ada/project' }],
    },
  })
  mocks.closeWindow.mockReset().mockResolvedValue({ status: 'ok', data: null })
  mocks.startRemoteClone.mockReset()
  mocks.cancelRemoteClone.mockReset()
  mocks.unlisten.mockReset()
  callbacks = new Map()
  mocks.listen.mockReset().mockImplementation((name, handler) => {
    callbacks.set(name, handler)
    return Promise.resolve(mocks.unlisten)
  })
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
    emit(REMOTE_EVENT_NAME, {
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION,
      event: { type: 'invalidated', epoch: '1', sequence: '1', generation: '1', kind: 'changed' },
    })
    await flushPromises()
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })
    emit(REMOTE_EVENT_NAME, { not: 'a valid event' })
    await flushPromises()
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })
  })

  it('transitions a connected endpoint to a terminal disconnected health on transport loss, never reconnecting', async () => {
    const { store } = setup()
    await flushPromises()
    await store.connect({ host: 'box-96core', user: '', port: 22, path: '/home/ada/project', label: 'gitvane' })
    emit(REMOTE_EVENT_NAME, {
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION,
      event: { type: 'disconnected', reason: 'transportLost', cause: null },
    })
    await flushPromises()
    const health = store.recordFor(ENDPOINT)?.health
    expect(health).toEqual({ status: 'disconnected', reason: 'transportLost', cause: null })
  })

  it('subscribes to the clone-progress event and applies a valid frame while dropping an invalid one', async () => {
    const { clones } = setup()
    await flushPromises()
    seedCloneJob(clones)
    expect(mocks.listen).toHaveBeenCalledWith(REMOTE_CLONE_PROGRESS_EVENT, expect.any(Function))
    emit(REMOTE_CLONE_PROGRESS_EVENT, { not: 'a valid frame' })
    await flushPromises()
    expect(clones.jobFor(JOB)?.status).toBe('starting')
    emit(REMOTE_CLONE_PROGRESS_EVENT, {
      jsonrpc: '2.0', protocolVersion: REMOTE_PROTOCOL_VERSION, method: 'clone.progress',
      sessionId: SESSION, incarnation: INCARNATION, jobId: JOB, sequence: '1',
      update: { kind: 'progress', value: { stage: 'counting', completedUnits: 5, totalUnits: 10 } },
    })
    await flushPromises()
    const job = clones.jobFor(JOB)
    expect(job?.status).toBe('running')
    expect(job?.stage).toBe('counting')
    expect(job?.completedUnits).toBe(5)
  })

  it('publishes a clone listener failure once and records the failed Background job', async () => {
    mocks.listen.mockImplementation((name, handler) => {
      callbacks.set(name, handler)
      return name === REMOTE_CLONE_PROGRESS_EVENT
        ? Promise.reject(new Error('listener unavailable')) : Promise.resolve(mocks.unlisten)
    })
    const { pinia } = setup()
    await flushPromises()
    const messages = useMessagesStore(pinia).items.filter(item => item.text === REMOTE_CLONE_COPY.notificationsUnavailable)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.count).toBe(1)
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.completed.filter(item => item.identityKey === REMOTE_CLONE_LISTENER_TASK_KEY && item.outcome === 'failed')).toHaveLength(1)
    const failed = tasks.failures.filter(item => item.identityKey === REMOTE_CLONE_LISTENER_TASK_KEY)
    expect(failed).toHaveLength(1)
    expect(failed[0]?.message).toBe(REMOTE_CLONE_COPY.notificationsUnavailable)
  })

  it('publishes a repository listener failure once and records the failed Background job', async () => {
    mocks.listen.mockImplementation((name, handler) => {
      callbacks.set(name, handler)
      return name === REMOTE_EVENT_NAME
        ? Promise.reject(new Error('listener unavailable')) : Promise.resolve(mocks.unlisten)
    })
    const { pinia } = setup()
    await flushPromises()
    const messages = useMessagesStore(pinia).items.filter(item => item.text === REMOTE_CONNECT_COPY.notificationsUnavailable)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.count).toBe(1)
    const tasks = useBackgroundTasksStore(pinia)
    const failures = tasks.failures.filter(item => item.identityKey === REMOTE_REPOSITORY_LISTENER_TASK_KEY)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.message).toBe(REMOTE_CONNECT_COPY.notificationsUnavailable)
    expect(tasks.completed.filter(item => item.identityKey === REMOTE_REPOSITORY_LISTENER_TASK_KEY && item.outcome === 'failed')).toHaveLength(1)
  })

  it('applies a terminal clone frame from daemon protocol version 17', async () => {
    expect(REMOTE_PROTOCOL_VERSION).toBe(17)
    const { clones } = setup()
    await flushPromises()
    seedCloneJob(clones)
    emit(REMOTE_CLONE_PROGRESS_EVENT, {
      jsonrpc: '2.0', protocolVersion: REMOTE_PROTOCOL_VERSION, method: 'clone.progress',
      sessionId: SESSION, incarnation: INCARNATION, jobId: JOB, sequence: '1',
      update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: '/srv/repo' } },
    })
    await flushPromises()
    expect(clones.jobFor(JOB)?.status).toBe('succeeded')
  })

  it('closes the window and releases the listener on unmount', async () => {
    setup()
    await flushPromises()
    wrapper!.unmount()
    wrapper = undefined
    await flushPromises()
    expect(mocks.unlisten).toHaveBeenCalledTimes(2)
    expect(mocks.closeWindow).toHaveBeenCalledTimes(1)
  })
})
