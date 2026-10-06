import { beforeEach, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, nextTick, watchEffect } from 'vue'
import { flushPromises } from '@vue/test-utils'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { WORKER_LIMITS } from '@/constants/remoteWorkers'
import type { RemoteWorkerOutputEvent } from '@/types/generated/bindings'

const fixture = vi.hoisted(() => ({
  connection: { sessionId: 'session-123456789', incarnation: 'incarnation-123456', health: { status: 'connected' } } as { sessionId: string; incarnation: string; health: { status: string } } | null,
  state: { repoPath: 'remote://repo', agentWorktreeLeasesUnavailable: false, agentWorktreeLeases: [] as { worktreePath: string; status: string }[], worktreeRows: [{ worktree: { path: '/host/repo' }, state: { isCurrent: true } }] },
  profiles: vi.fn(), launch: vi.fn(), leases: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { listRemoteWorkerProfiles: fixture.profiles, launchRemoteWorker: fixture.launch } }))
vi.mock('@/stores/remoteConnections', () => ({ useRemoteConnectionsStore: () => ({ recordFor: () => fixture.connection }) }))
vi.mock('@/stores/repository', () => ({ useRepositoryStore: () => ({ activeTabId: 'tab', tabStates: { tab: fixture.state }, resolveTab: () => ({ state: fixture.state }), loadAgentWorktreeLeases: fixture.leases }) }))
const origin = { endpoint: 'remote://repo', sessionId: 'session-123456789', incarnation: 'incarnation-123456', grantId: 'grant-12345678901' }
const leaseId = '0123456789abcdef0123456789abcdef'
const chunk = (sequence: number, text = 'hello'): RemoteWorkerOutputEvent => ({ origin, leaseId, sequence, update: { kind: 'chunk', stream: 'stdout', text } })
beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  fixture.connection = { sessionId: origin.sessionId, incarnation: origin.incarnation, health: { status: 'connected' } }
  fixture.state.agentWorktreeLeases = []
  fixture.state.agentWorktreeLeasesUnavailable = false
  fixture.leases.mockResolvedValue(undefined)
  fixture.profiles.mockResolvedValue({ status: 'ok', data: [{ profileId: 'test-worker', label: 'Test' }] })
})

it('retains earliest chunk and terminal before launch response without reopening completed output', async () => {
  const store = useRemoteWorkersStore()
  await store.loadProfiles(origin.endpoint)
  expect(store.profiles[origin.endpoint]?.profiles).toHaveLength(1)
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.launch).not.toHaveBeenCalled()
  store.subscriptionReady()
  let complete!: (value: unknown) => void
  fixture.launch.mockImplementation(() => new Promise(resolve => { complete = resolve }))
  const launching = store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()
  expect(fixture.launch).toHaveBeenCalledTimes(1)
  expect(store.receive(chunk(1))).toBe(true)
  expect(store.receive({ origin, leaseId, sequence: 2, update: { kind: 'finished', outcome: { kind: 'exited', code: 0 } } })).toBe(true)
  const taskId = fixture.launch.mock.calls[0]![2]
  complete({ status: 'ok', data: { origin, leaseId, taskId, profileId: 'test-worker' } })
  expect(await launching).toBe(true)
  expect(store.runs[origin.endpoint]?.logs).toHaveLength(1)
  expect(store.runs[origin.endpoint]?.outcome).toEqual({ kind: 'exited', code: 0 })
  expect(store.receive(chunk(3))).toBe(false)
  expect(fixture.leases.mock.calls.length).toBeGreaterThan(1)
})

it('applies the earliest chunk through the reference read back from the reactive container, so a watcher observes it', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  let complete!: (value: unknown) => void
  fixture.launch.mockImplementation(() => new Promise(resolve => { complete = resolve }))
  const launching = store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()

  const observed: number[] = []
  const scope = effectScope()
  scope.run(() => {
    watchEffect(() => { observed.push(store.pending[origin.endpoint]?.early[leaseId]?.logs.length ?? -1) })
  })
  await nextTick()
  expect(observed).toEqual([-1])

  expect(store.receive(chunk(1))).toBe(true)
  await nextTick()
  expect(observed.at(-1)).toBe(1)
  scope.stop()

  const taskId = fixture.launch.mock.calls[0]![2]
  complete({ status: 'ok', data: { origin, leaseId, taskId, profileId: 'test-worker' } })
  expect(await launching).toBe(true)
})

it('retirement fences pending invocation and clears retained text', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  let complete!: (value: unknown) => void
  fixture.launch.mockImplementation(() => new Promise(resolve => { complete = resolve }))
  const launching = store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()
  expect(fixture.launch).toHaveBeenCalledTimes(1)
  expect(store.receive(chunk(1, 'private text'))).toBe(true)
  store.retire()
  complete({ status: 'ok', data: { origin, leaseId, taskId: fixture.launch.mock.calls[0]![2], profileId: 'test-worker' } })
  expect(await launching).toBe(false)
  expect(Object.keys(store.runs)).toHaveLength(0)
  expect(Object.keys(store.pending)).toHaveLength(0)
  expect(store.ready).toBe(false)
})

it('bounds output by bytes and rejects foreign origin and gaps', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.launch.mockImplementation(async (_endpoint, profileId, taskId) => ({ status: 'ok', data: { origin, leaseId, profileId, taskId } }))
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(true)
  expect(store.receive({ ...chunk(1), origin: { ...origin, grantId: 'foreign-grant-12345' } })).toBe(false)
  let accepted = 0
  for (let sequence = 1; sequence <= WORKER_LIMITS.logBytes / WORKER_LIMITS.frameBytes + 2; sequence++) {
    expect(store.receive(chunk(sequence, 'x'.repeat(WORKER_LIMITS.frameBytes)))).toBe(true)
    accepted++
  }
  expect(accepted).toBeGreaterThan(0)
  const run = store.runs[origin.endpoint]!
  expect(run.bytes).toBeLessThanOrEqual(WORKER_LIMITS.logBytes)
  expect(run.logs.length).toBeGreaterThan(0)
  expect(run.truncated).toBe(true)
  expect(store.receive(chunk(accepted + 2))).toBe(false)
})

it('records frame limit evidence without adding a chunk and continues the sequence', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.launch.mockImplementation(async (_endpoint, profileId, taskId) => ({ status: 'ok', data: { origin, leaseId, profileId, taskId } }))
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(true)
  expect(store.receive({ origin, leaseId, sequence: 1, update: { kind: 'frameLimitExceeded' } })).toBe(true)
  const run = store.runs[origin.endpoint]!
  expect(run.truncated).toBe(true)
  expect(run.logs).toHaveLength(0)
  expect(run.bytes).toBe(0)
  expect(store.receive(chunk(2))).toBe(true)
  expect(run.logs).toHaveLength(1)
  expect(run.sequence).toBe(2)
})

it.each(['active', 'expired', 'broken', 'ownerClosed', 'draining'] as const)('authoritative %s lease prevents launch even after subscription is ready', async status => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.state.agentWorktreeLeases = [{ worktreePath: '/host/repo', status }]
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.leases).toHaveBeenCalledTimes(1)
  expect(fixture.launch).not.toHaveBeenCalled()
})

it('denies launch during active and broken transitions and permits only after authoritative absence', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.launch.mockImplementation(async (_endpoint, profileId, taskId) => ({ status: 'ok', data: { origin, leaseId, profileId, taskId } }))

  fixture.state.agentWorktreeLeases = [{ worktreePath: '/host/repo', status: 'active' }]
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.launch).not.toHaveBeenCalled()

  fixture.state.agentWorktreeLeases = [{ worktreePath: '/host/repo', status: 'broken' }]
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.launch).not.toHaveBeenCalled()

  fixture.state.agentWorktreeLeases = []
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(true)
  expect(fixture.launch).toHaveBeenCalledTimes(1)
})
