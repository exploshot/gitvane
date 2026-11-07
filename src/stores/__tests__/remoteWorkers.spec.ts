import { beforeEach, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, nextTick, watchEffect } from 'vue'
import { flushPromises, mount } from '@vue/test-utils'
import GcRemoteWorkerPanel from '@/components/organisms/GcRemoteWorkerPanel.vue'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { useMessagesStore } from '@/stores/messages'
import { WORKER_COPY, WORKER_LIMITS, workerOutcomeLabel } from '@/constants/remoteWorkers'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import type { RemoteWorkerOutcome, RemoteWorkerOutputEvent } from '@/types/generated/bindings'

const fixture = vi.hoisted(() => ({
  connection: { host: 'fixture-host', user: null, port: 22, sessionId: 'session-123456789', incarnation: 'incarnation-123456', resourceBundleStatus: 'available', health: { status: 'connected' }, stagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 } } as { host: string; user: string | null; port: number; sessionId: string; incarnation: string; resourceBundleStatus: string; health: { status: string }; stagingJob: { queryKey: string; sequence: number } } | null,
  state: { repoPath: 'remote://repo', agentWorktreeLeasesUnavailable: false, agentWorktreeLeases: [] as { worktreePath: string; status: string }[], worktreeRows: [{ worktree: { path: '/host/repo' }, state: { isCurrent: true } }] },
  profiles: vi.fn(), provision: vi.fn(), launch: vi.fn(), leases: vi.fn(), cancel: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: {
  listRemoteWorkerProfiles: fixture.profiles, provisionRemoteWorkerResources: fixture.provision, launchRemoteWorker: fixture.launch, cancelJob: fixture.cancel,
} }))
vi.mock('@/stores/remoteConnections', () => ({ useRemoteConnectionsStore: () => ({ recordFor: () => fixture.connection }) }))
vi.mock('@/stores/repository', () => ({ useRepositoryStore: () => ({ activeTabId: 'tab', tabStates: { tab: fixture.state }, resolveTab: () => ({ state: fixture.state }), loadAgentWorktreeLeases: fixture.leases }) }))
const origin = { endpoint: 'remote://repo', sessionId: 'session-123456789', incarnation: 'incarnation-123456', grantId: 'grant-12345678901' }
const stagingJobAt = (sequence: number) => ({ queryKey: `remote-resource-staging:${origin.sessionId}:${origin.incarnation}`, sequence })
const leaseId = '0123456789abcdef0123456789abcdef'
const chunk = (sequence: number, text = 'hello'): RemoteWorkerOutputEvent => ({ origin, leaseId, sequence, update: { kind: 'chunk', stream: 'stdout', text } })
beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  fixture.connection = { host: 'fixture-host', user: null, port: 22, sessionId: origin.sessionId, incarnation: origin.incarnation, resourceBundleStatus: 'available', health: { status: 'connected' }, stagingJob: stagingJobAt(1) }
  fixture.state.agentWorktreeLeases = []
  fixture.state.agentWorktreeLeasesUnavailable = false
  fixture.leases.mockResolvedValue(undefined)
  fixture.profiles.mockResolvedValue({ status: 'ok', data: [{ profileId: 'test-worker', label: 'Test' }] })
  fixture.provision.mockResolvedValue({ status: 'ok', data: 'available' })
  fixture.cancel.mockResolvedValue({ status: 'ok', data: null })
})

it('loads configured profiles with a missing bundle and reports a typed unavailable launch', async () => {
  fixture.connection = { host: 'fixture-host', user: null, port: 22, sessionId: origin.sessionId, incarnation: origin.incarnation,
    resourceBundleStatus: 'missing', health: { status: 'connected' }, stagingJob: stagingJobAt(1) }
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  expect(store.profiles[origin.endpoint]?.profiles).toHaveLength(1)
  fixture.provision.mockResolvedValue({ status: 'ok', data: 'missing' })
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.provision).toHaveBeenCalledTimes(1)
  expect(fixture.launch).not.toHaveBeenCalled()
  expect(fixture.connection?.resourceBundleStatus).toBe('missing')
  expect(store.bundleUnavailable[origin.endpoint]).toBe(true)
  expect(store.consentRequired[origin.endpoint]).toBe(false)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
})

it('publishes one invalid input failure without write-only launch error state', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', '')).toBe(false)
  expect(useMessagesStore().items.filter(item => item.text === WORKER_COPY.inputInvalid)).toHaveLength(1)
  expect(fixture.provision).not.toHaveBeenCalled()
})

it('requests fresh resource consent on first contained task and retries after approval', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.provision.mockResolvedValueOnce({ status: 'error', error: {
    code: 'remote_connect', message: 'fresh consent required',
    remoteConnect: { code: 'consentArtifactUnapproved' },
  } })
  fixture.launch.mockImplementationOnce(async (_endpoint, profileId, taskId) => ({ status: 'ok', data: {
    origin, leaseId, profileId, taskId,
  } }))
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(store.consentRequired[origin.endpoint]).toBe(true)
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(true)
  expect(store.consentRequired[origin.endpoint]).toBe(false)
  expect(fixture.provision).toHaveBeenCalledTimes(2)
  expect(fixture.launch).toHaveBeenCalledTimes(1)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
})

it('blocks a bundle that fails verification during on-demand staging and reports it centrally', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.provision.mockResolvedValue({ status: 'ok', data: 'failedVerification' })
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.connection?.resourceBundleStatus).toBe('failedVerification')
  expect(useBackgroundTasksStore().failures).toEqual([expect.objectContaining({ message: WORKER_COPY.bundleFailedVerification })])
  expect(useMessagesStore().items.at(-1)?.text).toBe(WORKER_COPY.bundleFailedVerification)
  expect(fixture.launch).not.toHaveBeenCalled()
})

it('marks the bundle available after provisioning before worker launch completes', async () => {
  fixture.connection!.resourceBundleStatus = 'missing'
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  let complete!: (value: unknown) => void
  fixture.launch.mockImplementation(() => new Promise(resolve => { complete = resolve }))

  const launching = store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()
  expect(fixture.provision).toHaveBeenCalledTimes(1)
  expect(fixture.launch).toHaveBeenCalledTimes(1)
  expect(fixture.connection?.resourceBundleStatus).toBe('available')
  const taskId = fixture.launch.mock.calls[0]![2]
  complete({ status: 'ok', data: { origin, leaseId, profileId: 'test-worker', taskId } })
  expect(await launching).toBe(true)
  expect(fixture.connection?.resourceBundleStatus).toBe('available')
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
})

it('retains staged bundle status when worker launch fails', async () => {
  fixture.connection!.resourceBundleStatus = 'missing'
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.launch.mockResolvedValue({ status: 'error', error: {
    code: 'remote_connect', message: 'worker launch refused', remoteConnect: { code: 'invalidCatalog' },
  } })
  const tasks = useBackgroundTasksStore()
  const begin = vi.spyOn(tasks, 'begin')
  const settle = vi.spyOn(tasks, 'settle')

  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.provision).toHaveBeenCalledTimes(1)
  expect(fixture.launch).toHaveBeenCalledTimes(1)
  expect(fixture.connection?.resourceBundleStatus).toBe('available')
  expect(begin.mock.calls.map(([task]) => task.subject)).toContain(WORKER_COPY.provisioning)
  expect(begin.mock.calls.map(([task]) => task.subject)).toContain(WORKER_COPY.starting)
  expect(settle).toHaveBeenCalledTimes(1)
  expect(tasks.failures).toEqual([expect.objectContaining({ message: 'worker launch refused' })])
  expect(useMessagesStore().items.at(-1)?.text).toBe('worker launch refused')
})

it('fails provisioning in Background jobs when staging throws', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.provision.mockRejectedValue(new Error('staging failed'))
  const tasks = useBackgroundTasksStore()
  const fail = vi.spyOn(tasks, 'fail')
  const settle = vi.spyOn(tasks, 'settle')

  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fail).toHaveBeenCalledWith(expect.any(Number), WORKER_COPY.failed, null, false)
  expect(settle).not.toHaveBeenCalled()
  expect(tasks.failures).toEqual([expect.objectContaining({ message: WORKER_COPY.failed })])
  expect(useMessagesStore().items.at(-1)?.text).toBe(WORKER_COPY.failed)
})

it('reports a staging failure once under the staging job message key without starting the worker', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  const detail = 'resource staging on fixture-host failed in the upload phase: transfer timed out'
  fixture.provision.mockResolvedValue({ status: 'error', error: {
    code: 'remote_connect', message: detail, remoteConnect: { code: 'timeout', phase: 'upload' },
  } })
  const messages = useMessagesStore()
  useBackgroundTasksStore().recordFailure({ kind: 'remote-resource-staging', repoPath: null,
    subject: REMOTE_CONNECT_COPY.stagingResources, identityKey: 'fixture-host' }, detail, null, true, 'remote_connect')

  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.launch).not.toHaveBeenCalled()
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ text: detail, count: 1 })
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
  expect(useBackgroundTasksStore().tasks.some(task => task.subject === WORKER_COPY.running)).toBe(false)
  expect(store.receive(chunk(3))).toBe(false)
  expect(fixture.leases.mock.calls.length).toBeGreaterThan(1)
})

it('keeps a launched worker task after its panel unmounts and settles from the run outcome', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.launch.mockImplementation(async (_endpoint, profileId, taskId) => ({ status: 'ok', data: { origin, leaseId, profileId, taskId } }))
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(true)
  const tasks = useBackgroundTasksStore()
  const running = tasks.tasks.find(task => task.subject === WORKER_COPY.running)
  expect(running).toMatchObject({ repoPath: '/host/repo', identityKey: origin.endpoint })
  const settle = vi.spyOn(tasks, 'settle')
  vi.spyOn(store, 'loadProfiles').mockResolvedValue(undefined)
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: origin.endpoint, worktreePath: '/host/repo', blocked: false } })
  wrapper.unmount()
  expect(tasks.tasks.some(task => task.id === running?.id)).toBe(true)

  expect(store.receive({ origin, leaseId, sequence: 1, update: { kind: 'finished', outcome: { kind: 'exited', code: 0 } } })).toBe(true)
  expect(settle).toHaveBeenCalledWith(running?.id)
  expect(tasks.tasks.some(task => task.id === running?.id)).toBe(false)
})

it.each([
  { kind: 'launchFailed' }, { kind: 'signaled', signal: 9 }, { kind: 'fenced' }, { kind: 'exited', code: 1 },
] satisfies RemoteWorkerOutcome[])('fails a launched worker task for outcome $kind', async outcome => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.launch.mockImplementation(async (_endpoint, profileId, taskId) => ({ status: 'ok', data: { origin, leaseId, profileId, taskId } }))
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(true)
  const tasks = useBackgroundTasksStore()
  const running = tasks.tasks.find(task => task.subject === WORKER_COPY.running)
  expect(running).toBeDefined()
  const fail = vi.spyOn(tasks, 'fail')

  expect(store.receive({ origin, leaseId, sequence: 1, update: { kind: 'finished', outcome } })).toBe(true)
  expect(fail).toHaveBeenCalledWith(running?.id, workerOutcomeLabel(outcome), null)
  expect(tasks.failures).toEqual([expect.objectContaining({ message: workerOutcomeLabel(outcome) })])
})

it('fails a launched worker task when a frame is invalid', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.launch.mockImplementation(async (_endpoint, profileId, taskId) => ({ status: 'ok', data: { origin, leaseId, profileId, taskId } }))
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(true)
  const tasks = useBackgroundTasksStore()
  const running = tasks.tasks.find(task => task.subject === WORKER_COPY.running)
  expect(running).toBeDefined()

  expect(store.receive(chunk(2))).toBe(false)
  expect(tasks.tasks.some(task => task.id === running?.id)).toBe(false)
  expect(tasks.failures).toEqual([expect.objectContaining({ message: WORKER_COPY.invalid })])
})

it.each(['retire', 'retireEndpoint'] as const)('abandons a launched worker task on %s', async action => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.launch.mockImplementation(async (_endpoint, profileId, taskId) => ({ status: 'ok', data: { origin, leaseId, profileId, taskId } }))
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(true)
  const tasks = useBackgroundTasksStore()
  const running = tasks.tasks.find(task => task.subject === WORKER_COPY.running)
  expect(running).toBeDefined()
  const abandon = vi.spyOn(tasks, 'abandon')
  const settle = vi.spyOn(tasks, 'settle')
  vi.spyOn(store, 'loadProfiles').mockResolvedValue(undefined)
  const wrapper = mount(GcRemoteWorkerPanel, { props: { endpoint: origin.endpoint, worktreePath: '/host/repo', blocked: false } })

  if (action === 'retire') store.retire()
  else store.retireEndpoint(origin.endpoint)
  expect(abandon).toHaveBeenCalledWith(running?.id)
  expect(settle).not.toHaveBeenCalledWith(running?.id)
  expect(tasks.tasks.some(task => task.id === running?.id)).toBe(false)
  wrapper.unmount()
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


it('cancels the staging job from the provisioning Background jobs row and abandons it on a cancelled result', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  let settle!: (value: unknown) => void
  fixture.provision.mockImplementation(() => new Promise(resolve => { settle = resolve }))
  const tasks = useBackgroundTasksStore()

  const launching = store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()
  const row = tasks.tasks.find(task => task.subject === WORKER_COPY.provisioning)
  expect(row?.cancel).not.toBeNull()
  tasks.cancel(row!.id)
  await vi.waitFor(() => expect(fixture.cancel).toHaveBeenCalledWith({ job: stagingJobAt(1), reason: 'requestedByUser' }))
  settle({ status: 'error', error: { code: 'remote_connect', message: 'cancelled', remoteConnect: { code: 'cancelled' } } })
  expect(await launching).toBe(false)
  expect(tasks.tasks.some(task => task.subject === WORKER_COPY.provisioning)).toBe(false)
  expect(tasks.failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(fixture.launch).not.toHaveBeenCalled()
})

it('reports a refused staging cancel to the message centre', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.provision.mockImplementation(() => new Promise(() => undefined))
  fixture.cancel.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'cancel refused' } })
  const tasks = useBackgroundTasksStore()

  void store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()
  tasks.cancel(tasks.tasks.find(task => task.subject === WORKER_COPY.provisioning)!.id)
  await vi.waitFor(() => expect(useMessagesStore().items.map(item => item.text)).toContain('cancel refused'))
})

it.each(['missing', 'failedVerification'] as const)('cancels the second staging job after a first provision ended %s', async outcome => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.provision.mockResolvedValueOnce({ status: 'ok', data: outcome })
  expect(await store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')).toBe(false)
  expect(fixture.provision).toHaveBeenCalledTimes(1)
  fixture.connection!.stagingJob = stagingJobAt(2)
  fixture.provision.mockImplementation(() => new Promise(() => undefined))
  const tasks = useBackgroundTasksStore()

  void store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()
  const rows = tasks.tasks.filter(task => task.subject === WORKER_COPY.provisioning)
  expect(rows).toHaveLength(1)
  tasks.cancel(rows[0]!.id)
  await vi.waitFor(() => expect(fixture.cancel).toHaveBeenCalledWith({ job: stagingJobAt(2), reason: 'requestedByUser' }))
  expect(fixture.cancel).toHaveBeenCalledTimes(1)
  expect(fixture.cancel).not.toHaveBeenCalledWith({ job: stagingJobAt(1), reason: 'requestedByUser' })
})

it('reports a staging cancel the backend no longer knows to the message centre', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.provision.mockImplementation(() => new Promise(() => undefined))
  fixture.cancel.mockResolvedValue({ status: 'error', error: { code: 'job_not_found', message: 'Job is not registered' } })
  const tasks = useBackgroundTasksStore()

  void store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()
  tasks.cancel(tasks.tasks.find(task => task.subject === WORKER_COPY.provisioning)!.id)
  await vi.waitFor(() => expect(useMessagesStore().items.map(item => item.text)).toContain('Job is not registered'))
})

it('reports a staging cancel with no connection record to the message centre', async () => {
  const store = useRemoteWorkersStore()
  store.subscriptionReady()
  await store.loadProfiles(origin.endpoint)
  fixture.provision.mockImplementation(() => new Promise(() => undefined))
  const tasks = useBackgroundTasksStore()

  void store.launch(origin.endpoint, '/host/repo', 'test-worker', 'task')
  await flushPromises()
  fixture.connection = null
  tasks.cancel(tasks.tasks.find(task => task.subject === WORKER_COPY.provisioning)!.id)
  await vi.waitFor(() => expect(useMessagesStore().items.map(item => item.text)).toContain(REMOTE_CONNECT_COPY.stagingJobMissing))
  expect(fixture.cancel).not.toHaveBeenCalled()
})
