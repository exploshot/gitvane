import { createPinia, setActivePinia, type Pinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { RemoteConnectionCatalog, RemoteHostSpecs, RemoteRepositoryEvent, ResourceBundleStatus } from '@/types/generated/bindings'
import { parseRemoteRecentRepositoryUri, remoteRecentRepositoryUri, REMOTE_CONNECT_DURATION_COPY, REMOTE_CONNECT_FAILURE_COPY, REMOTE_CONNECT_PHASE_COPY, SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'
import { BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'

const commands = vi.hoisted(() => ({
  registerWindow: vi.fn(), connect: vi.fn(), closeWindow: vi.fn(), remoteHostSpecs: vi.fn(),
  getJobProgress: vi.fn(), cancelJob: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
const { navigationOpenPath } = vi.hoisted(() => ({ navigationOpenPath: vi.fn() }))
vi.mock('@/composables/useRepositoryNavigation', () => ({ useRepositoryNavigation: () => ({ openPath: navigationOpenPath }) }))

const { useRemoteConnectionsStore: createRemoteConnectionsStore } = await import('@/stores/remoteConnections')
const { useMessagesStore: createMessagesStore } = await import('@/stores/messages')
const { useWorkspaceStore: createWorkspaceStore } = await import('@/stores/workspace')
const { useRepositoryStore: createRepositoryStore } = await import('@/stores/repository')
const { useBackgroundTasksStore: createBackgroundTasksStore } = await import('@/stores/backgroundTasks')
const { useToastStore: createToastStore } = await import('@/stores/toasts')

let testPinia: Pinia
const useRemoteConnectionsStore = () => createRemoteConnectionsStore(testPinia)
const useMessagesStore = () => createMessagesStore(testPinia)
const useWorkspaceStore = () => createWorkspaceStore(testPinia)
const useRepositoryStore = () => createRepositoryStore(testPinia)
const useBackgroundTasksStore = () => createBackgroundTasksStore(testPinia)
const useToastStore = () => createToastStore(testPinia)

const STAGED_FILES = 3
const STAGING_SETTLE_POLLS = 4
const DRAFT = { host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'gitvane' }
const SESSION = 'session_a_1234567'
const ENDPOINT = `remote://${SESSION.length}-${SESSION}-incarnation_12345/grant_12345678901`

const JOB_NOT_REGISTERED = { status: 'error', error: { code: 'job_not_found', message: 'Job is not registered' } }
const STAGING_JOB = { queryKey: 'remote-resource-staging:session_a_1234567:incarnation_12345', sequence: 1 }

function catalog(overrides: Partial<RemoteConnectionCatalog> = {}): RemoteConnectionCatalog & { resourceBundleStatus: ResourceBundleStatus } {
  return {
    schemaVersion: 1, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
    resourceBundleStatus: 'available',
    resourceStagingJob: STAGING_JOB,
    repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane', repositoryPath: DRAFT.path }],
    ...overrides,
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  testPinia = createPinia()
  setActivePinia(testPinia)
  navigationOpenPath.mockResolvedValue({ status: 'opened' })
  commands.getJobProgress.mockResolvedValue(JOB_NOT_REGISTERED)
})

describe('useRemoteConnectionsStore connect', () => {
  it('round trips a reconnectable recent URI without treating a session endpoint as a host', () => {
    const uri = remoteRecentRepositoryUri(DRAFT)
    expect(parseRemoteRecentRepositoryUri(uri)).toEqual(DRAFT)
    expect(parseRemoteRecentRepositoryUri(ENDPOINT)).toBeNull()
    expect(parseRemoteRecentRepositoryUri('remote://16-abcdefghijklmnop-abcdefghijklmnop/abcdefghijklmnop')).toBeNull()
    expect(parseRemoteRecentRepositoryUri('remote://box-96core:2222/home/ada/project')).toEqual({
      host: DRAFT.host, user: '', port: 2222, path: DRAFT.path, label: 'project',
    })
    expect(parseRemoteRecentRepositoryUri('remote://box-96core/home/ada/../other?user=ada&port=22&label=gitvane')).toBeNull()
    expect(parseRemoteRecentRepositoryUri(`${uri}&user=other`)).toBeNull()
    expect(parseRemoteRecentRepositoryUri(`${uri}#fragment`)).toBeNull()
    expect(parseRemoteRecentRepositoryUri('remote://host;command/home/repo')).toBeNull()
    expect(parseRemoteRecentRepositoryUri('remote://box-96core/home/repo?user=ada%3Bcommand&port=0&label=repo')).toBeNull()
  })

  it.each(['HOST-A', '256.256.256.256'])('preserves the accepted SSH host %s in a recent URI', host => {
    const draft = { ...DRAFT, host, label: 'A + B % 💾' }
    expect(parseRemoteRecentRepositoryUri(remoteRecentRepositoryUri(draft))).toEqual(draft)
  })

  it('round trips a valid host that has the shape of a session authority', async () => {
    const draft = { ...DRAFT, host: '16-abcdefghijklmnop-abcdefghijklmnop', path: '/abcdefghijklmnop' }
    const uri = remoteRecentRepositoryUri(draft)
    const parsed = parseRemoteRecentRepositoryUri(uri)
    expect(parsed).toEqual(draft)
    if (parsed === null) throw new Error('Reconnectable recent URI must parse')
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog({ repositories: [
      { endpoint: ENDPOINT, grantId: 'grant_12345678901', label: draft.label, repositoryPath: draft.path },
    ] }) })
    expect(await useRemoteConnectionsStore().connect(parsed)).not.toBeNull()
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({ host: draft.host,
      repository: { label: draft.label, path: draft.path } }))
  })

  it('uses the connected daemon bundle status for a preapproved verified bundle', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: { ...catalog(), resourceBundleStatus: 'available' } })
    const store = useRemoteConnectionsStore()
    await store.connect(DRAFT)
    expect(store.recordFor(ENDPOINT)?.resourceBundleStatus).toBe('available')
  })

  it('reports a failed bundle from a preapproved daemon connection to the message centre', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: { ...catalog(), resourceBundleStatus: 'failedVerification' } })
    const store = useRemoteConnectionsStore()
    await store.connect(DRAFT)
    expect(store.recordFor(ENDPOINT)?.resourceBundleStatus).toBe('failedVerification')
    expect(useMessagesStore().items.at(-1)?.text).toContain('failed verification')
  })

  it('publishes nothing for a caller-owned bundle verification failure', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: { ...catalog(), resourceBundleStatus: 'failedVerification' } })
    const store = useRemoteConnectionsStore()
    const claim = store.claimReopenFailure(remoteRecentRepositoryUri(DRAFT), DRAFT)
    if (claim === null) throw new Error('Recent failure claim must be available')

    const result = await store.connect(DRAFT)

    expect(result).not.toBeNull()
    expect(store.recordFor(ENDPOINT)?.resourceBundleStatus).toBe('failedVerification')
    expect(claim.message).toContain('failed verification')
    expect(useMessagesStore().items).toHaveLength(0)
    store.releaseReopenFailure(claim)
  })

  it('ignores a forced second connect without clearing the active attempt or publishing a failure', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    let finishConnect!: (value: { status: 'ok'; data: RemoteConnectionCatalog }) => void
    commands.connect.mockReturnValue(new Promise(resolve => { finishConnect = resolve }))
    const store = useRemoteConnectionsStore()
    const first = store.connect(DRAFT)
    await vi.waitFor(() => expect(commands.connect).toHaveBeenCalledTimes(1))

    expect(await store.connect({ ...DRAFT, path: '/home/ada/other' })).toBeNull()
    expect(store.connecting).toBe(true)
    expect(store.failureMessage).toBeNull()
    expect(commands.connect).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items).toHaveLength(0)

    finishConnect({ status: 'ok', data: catalog() })
    expect(await first).not.toBeNull()
    expect(store.recordFor(ENDPOINT)).not.toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('rejects a connection catalog without a typed bundle status', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: { ...catalog(), resourceBundleStatus: undefined } })
    const store = useRemoteConnectionsStore()
    expect(await store.connect(DRAFT)).toBeNull()
    expect(store.recordFor(ENDPOINT)).toBeNull()
    expect(useMessagesStore().items.at(-1)?.text).toBe(REMOTE_CONNECT_FAILURE_COPY.invalidCatalog)
  })

  it.each(['missing', 'failedVerification'] as const)('retains %s guest availability on the connected host', async status => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: { ...catalog(), resourceBundleStatus: status } })
    const store = useRemoteConnectionsStore()
    await store.connect(DRAFT)
    expect(store.recordFor(ENDPOINT)?.resourceBundleStatus).toBe(status)
    await store.connectAgain(ENDPOINT)
    expect(store.recordFor(ENDPOINT)?.resourceBundleStatus).toBe(status)
  })

  it('keeps the requested repository path in the typed connection catalog', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
    const store = useRemoteConnectionsStore()
    await store.connect(DRAFT)
    expect(catalog().repositories).toHaveLength(1)
    expect(catalog().repositories[0]?.repositoryPath).toBe(DRAFT.path)
    expect(store.recordFor(ENDPOINT)?.path).toBe(DRAFT.path)
  })

  it('keeps an alias port inherited from SSH config through connect and reconnect', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
    const store = useRemoteConnectionsStore()
    await store.connect({ ...DRAFT, port: SSH_CONFIG_PORT })
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({ port: SSH_CONFIG_PORT }))
    expect(store.recordFor(ENDPOINT)?.port).toBe(SSH_CONFIG_PORT)
    await store.connectAgain(ENDPOINT)
    expect(commands.connect).toHaveBeenLastCalledWith(expect.objectContaining({ port: SSH_CONFIG_PORT }))
  })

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

  it('discards a connect response that resolves after the window closes', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.closeWindow.mockResolvedValue({ status: 'ok', data: null })
    let resolveConnect!: (value: { status: 'ok'; data: RemoteConnectionCatalog }) => void
    commands.connect.mockReturnValue(new Promise((resolve) => { resolveConnect = resolve }))
    const store = useRemoteConnectionsStore()
    const connecting = store.connect(DRAFT)

    await vi.waitFor(() => expect(commands.connect).toHaveBeenCalledTimes(1))
    await store.closeWindow()
    resolveConnect({ status: 'ok', data: catalog() })

    expect(await connecting).toBeNull()
    expect(store.recordFor(ENDPOINT)).toBeNull()
  })

  it('replays an invalidation received before the connect catalog arrives', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    let resolveConnect!: (value: { status: 'ok'; data: RemoteConnectionCatalog }) => void
    commands.connect.mockReturnValue(new Promise((resolve) => { resolveConnect = resolve }))
    const store = useRemoteConnectionsStore()
    const connecting = store.connect(DRAFT)

    await vi.waitFor(() => expect(commands.connect).toHaveBeenCalledTimes(1))
    store.applyEvent({
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: 'incarnation_12345',
      event: { type: 'invalidated', epoch: '1', sequence: '1', generation: '1', kind: 'changed' },
    })
    resolveConnect({ status: 'ok', data: catalog() })

    expect(await connecting).not.toBeNull()
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'invalidated', kind: 'changed' })
  })

  describe('resource staging tracking', () => {
    const runningProgress = { status: 'ok', data: { job: STAGING_JOB, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null } }

    async function connectWith(progress: unknown) {
      commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
      commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
      commands.getJobProgress.mockResolvedValue(progress)
      const store = useRemoteConnectionsStore()
      await store.connect(DRAFT)
      await vi.waitFor(() => expect(commands.getJobProgress).toHaveBeenCalled())
      return store
    }

    it('follows the staging job named by the catalog as a Background jobs row', async () => {
      await connectWith(runningProgress)
      const tasks = useBackgroundTasksStore().tasks.filter(task => task.kind === 'remote-resource-staging')
      expect(tasks).toHaveLength(1)
      expect(tasks[0]?.job).toEqual(STAGING_JOB)
      expect(commands.getJobProgress).toHaveBeenCalledWith(STAGING_JOB)
      expect(useMessagesStore().items).toHaveLength(0)
    })

    it('cancels the staging job from the Background jobs row', async () => {
      commands.cancelJob.mockResolvedValue({ status: 'ok', data: null })
      await connectWith(runningProgress)
      const row = useBackgroundTasksStore().tasks.filter(task => task.kind === 'remote-resource-staging')
      expect(row).toHaveLength(1)
      useBackgroundTasksStore().cancel(row[0]!.id)
      await vi.waitFor(() => expect(commands.cancelJob).toHaveBeenCalledWith({ job: STAGING_JOB, reason: 'requestedByUser' }))
      expect(useMessagesStore().items).toHaveLength(0)
    })

    it('reports a failed cancel to the message centre', async () => {
      commands.cancelJob.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'cancel refused' } })
      await connectWith(runningProgress)
      const row = useBackgroundTasksStore().tasks.filter(task => task.kind === 'remote-resource-staging')
      expect(row).toHaveLength(1)
      useBackgroundTasksStore().cancel(row[0]!.id)
      await vi.waitFor(() => expect(useMessagesStore().items).toHaveLength(1))
      expect(useMessagesStore().items[0]?.text).toBe('cancel refused')
    })

    it('keeps the live staging job announced by the backend for later cancels', async () => {
      const store = await connectWith(runningProgress)
      const live = { ...STAGING_JOB, sequence: STAGING_JOB.sequence + 1 }
      expect(store.recordFor(ENDPOINT)?.stagingJob).toEqual(STAGING_JOB)
      store.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION,
        incarnation: 'incarnation_12345', event: { type: 'stagingJobRegistered', job: live } })
      expect(store.recordFor(ENDPOINT)?.stagingJob).toEqual(live)
    })

    it('reports a staging cancel the backend no longer knows to the message centre', async () => {
      commands.cancelJob.mockResolvedValue(JOB_NOT_REGISTERED)
      await connectWith(runningProgress)
      const row = useBackgroundTasksStore().tasks.filter(task => task.kind === 'remote-resource-staging')
      expect(row).toHaveLength(1)
      useBackgroundTasksStore().cancel(row[0]!.id)
      await vi.waitFor(() => expect(useMessagesStore().items).toHaveLength(1))
      expect(useMessagesStore().items[0]?.text).toBe('Job is not registered')
    })

    it('keys the staging row by host with the typed staging kind and settles it on completion', async () => {
      await connectWith(runningProgress)
      const tasks = useBackgroundTasksStore()
      const rows = () => tasks.tasks.filter(task => task.kind === 'remote-resource-staging')
      expect(rows()).toHaveLength(1)
      expect(rows()[0]).toMatchObject({ identityKey: DRAFT.host, job: STAGING_JOB })
      commands.getJobProgress.mockResolvedValue({ status: 'ok',
        data: { job: STAGING_JOB, phase: { kind: 'succeeded' }, completedUnits: STAGED_FILES, totalUnits: STAGED_FILES } })
      await vi.waitFor(() => expect(rows()).toHaveLength(0))
      expect(useMessagesStore().items).toHaveLength(0)
    })

    it('reports a staging failure once, naming host and phase, without an agent run', async () => {
      const detail = `resource staging on ${DRAFT.host} failed in the upload phase: transfer timed out`
      await connectWith({ status: 'ok', data: { job: STAGING_JOB, completedUnits: 1, totalUnits: STAGED_FILES,
        phase: { kind: 'failed', detail, code: 'remote_connect' } } })
      const tasks = useBackgroundTasksStore()
      await vi.waitFor(() => expect(useMessagesStore().items).toHaveLength(1))
      await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS * STAGING_SETTLE_POLLS))
      expect(useMessagesStore().items).toHaveLength(1)
      expect(useMessagesStore().items[0]).toMatchObject({ text: detail, count: 1, severity: 'error' })
      expect(useMessagesStore().items[0]?.text).toContain(DRAFT.host)
      expect(useMessagesStore().items[0]?.text).toContain('upload')
      expect(tasks.tasks.filter(task => task.kind === 'remote-resource-staging')).toHaveLength(0)
      expect(tasks.failures.filter(failure => failure.kind === 'remote-resource-staging')).toHaveLength(1)
    })

    it('keeps one row for the host when the backend announces a reconnect staging job', async () => {
      const store = await connectWith(runningProgress)
      const live = { ...STAGING_JOB, sequence: STAGING_JOB.sequence + 1 }
      commands.getJobProgress.mockResolvedValue({ status: 'ok',
        data: { job: live, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null } })
      store.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION,
        incarnation: 'incarnation_12345', event: { type: 'stagingJobRegistered', job: live } })
      await vi.waitFor(() => expect(commands.getJobProgress).toHaveBeenCalledWith(live))
      const rows = useBackgroundTasksStore().tasks.filter(task => task.kind === 'remote-resource-staging')
      expect(rows).toHaveLength(1)
      expect(rows[0]).toMatchObject({ identityKey: DRAFT.host, job: live })
      expect(useMessagesStore().items).toHaveLength(0)
    })

    it('adds no row when the staging job is not registered', async () => {
      await connectWith(JOB_NOT_REGISTERED)
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'remote-resource-staging')).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    })

    it('publishes a rejected progress lookup to the message centre without a row', async () => {
      commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
      commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
      commands.getJobProgress.mockRejectedValue(new Error('progress channel closed'))
      await useRemoteConnectionsStore().connect(DRAFT)
      await vi.waitFor(() => expect(useMessagesStore().items).toHaveLength(1))
      expect(useMessagesStore().items[0]?.text).toBe('progress channel closed')
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'remote-resource-staging')).toHaveLength(0)
    })

    it('publishes a typed progress lookup error other than not found', async () => {
      await connectWith({ status: 'error', error: { code: 'ipc', message: 'progress unavailable' } })
      await vi.waitFor(() => expect(useMessagesStore().items).toHaveLength(1))
      expect(useMessagesStore().items[0]?.text).toBe('progress unavailable')
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'remote-resource-staging')).toHaveLength(0)
    })
  })

  it('surfaces the typed RemoteConnectFailure and message on an IPC error, without a record', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_connect', message: 'host unreachable', remoteConnect: { schemaVersion: 2, code: 'tunnelFailed', phase: 'launch', exitCode: null, cleanupCode: null, stagingPath: null } },
    })
    const store = useRemoteConnectionsStore()
    const result = await store.connect(DRAFT)
    expect(result).toBeNull()
    expect(store.connectFailure).toEqual({ schemaVersion: 2, code: 'tunnelFailed', phase: 'launch', exitCode: null, cleanupCode: null, stagingPath: null })
    expect(useMessagesStore().items.at(-1)?.text).toBe(REMOTE_CONNECT_FAILURE_COPY.tunnelFailed)
    expect(store.recordFor(ENDPOINT)).toBeNull()
  })

  it('names host and phase in the message and renders elapsed time and the cleanup outcome as separate detail', async () => {
    const host = 'build-host'
    const stagingPath = '/home/fixture/.gitvane-stage-abc'
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: {
        code: 'remote_connect', message: 'raw transport detail',
        remoteConnect: {
          schemaVersion: 3, code: 'timedOut', phase: 'tunnel', exitCode: null, cleanupCode: 'ioFailed',
          stagingPath, host, elapsedMs: 30_017, budgetMs: 30_000,
        },
      },
    })
    const store = useRemoteConnectionsStore()
    expect(await store.connect(DRAFT)).toBeNull()
    const entries = useMessagesStore().items
    expect(entries).toHaveLength(1)
    const entry = entries[0]
    expect(entry?.text).toContain(host)
    expect(entry?.text).toContain(REMOTE_CONNECT_PHASE_COPY.tunnel)
    expect(entry?.text).not.toContain(REMOTE_CONNECT_DURATION_COPY(30_017))
    expect(entry?.text).not.toContain(REMOTE_CONNECT_FAILURE_COPY.cleanupFailed)
    expect(entry?.text).not.toContain(REMOTE_CONNECT_FAILURE_COPY.ioFailed)
    expect(entry?.text).not.toContain(stagingPath)
    expect(entry?.detail).toContain(REMOTE_CONNECT_DURATION_COPY(30_017))
    expect(entry?.detail).toContain(REMOTE_CONNECT_FAILURE_COPY.cleanupFailed)
    expect(entry?.detail).toContain(REMOTE_CONNECT_FAILURE_COPY.ioFailed)
    expect(entry?.detail).toContain(stagingPath)
    expect(store.failureMessage).toBe(entry?.text)
    expect(store.failureDetail).toBe(entry?.detail)
  })

  it('collapses identical failures with different elapsed times into one entry counted twice', async () => {
    const failureWith = (elapsedMs: number) => ({
      status: 'error' as const,
      error: {
        code: 'remote_connect', message: 'raw transport detail',
        remoteConnect: {
          schemaVersion: 3, code: 'timedOut', phase: 'tunnel', exitCode: null, cleanupCode: null,
          stagingPath: null, host: 'build-host', elapsedMs, budgetMs: 30_000,
        },
      },
    })
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValueOnce(failureWith(30_017)).mockResolvedValueOnce(failureWith(31_482))
    const store = useRemoteConnectionsStore()
    expect(await store.connect(DRAFT)).toBeNull()
    expect(await store.connect(DRAFT)).toBeNull()
    const entries = useMessagesStore().items
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(2)
    expect(entries[0]?.detail).toContain(REMOTE_CONNECT_DURATION_COPY(31_482))
  })

  it.each(['cloud-hypervisor', 'virtiofsd', 'manifest.json'])('names missing packaged %s in the message centre', async (name) => {
    const path = `/usr/lib/GitVane/sidecars/${name}`
    const message = `remote packaged resource ${path} is missing or untrusted`
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: {
        code: 'remote_connect', message,
        remoteConnect: {
          schemaVersion: 2, code: 'resourceDirectoryUnavailable', phase: 'launch',
          exitCode: null, cleanupCode: null, stagingPath: null,
        },
      },
    })
    const store = useRemoteConnectionsStore()
    expect(await store.connect(DRAFT)).toBeNull()
    expect(store.connectFailure?.code).toBe('resourceDirectoryUnavailable')
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toBe(message)
    expect(store.failureMessage).toBe(message)
    expect(messages[0]?.text).toContain(path)
    expect(messages[0]?.text).toContain('/usr/lib/GitVane')
    expect(messages[0]?.text).toContain('/usr/lib/GitVane/sidecars')
    expect(store.recordFor(ENDPOINT)).toBeNull()
  })

  it('names both protocol versions in the dialog and message centre', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: {
        code: 'remote_protocol_version_mismatch', message: 'remote protocol version mismatch',
        remoteConnect: {
          schemaVersion: 2, code: 'protocolVersionMismatch', phase: null, exitCode: null,
          cleanupCode: null, stagingPath: null, serverVersion: REMOTE_PROTOCOL_VERSION - 1,
          clientVersion: REMOTE_PROTOCOL_VERSION,
        },
      },
    })
    const store = useRemoteConnectionsStore()
    expect(await store.connect(DRAFT)).toBeNull()
    expect(store.connectFailure?.serverVersion).toBe(REMOTE_PROTOCOL_VERSION - 1)
    expect(store.connectFailure?.clientVersion).toBe(REMOTE_PROTOCOL_VERSION)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toContain(String(REMOTE_PROTOCOL_VERSION - 1))
    expect(messages[0]?.text).toContain(String(REMOTE_PROTOCOL_VERSION))
  })

  it('surfaces a registration failure and never calls connect', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'no window' } })
    const store = useRemoteConnectionsStore()
    const result = await store.connect(DRAFT)
    expect(result).toBeNull()
    expect(commands.connect).not.toHaveBeenCalled()
    expect(useMessagesStore().items.at(-1)?.text).toBe('no window')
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

  it('discards a registration that resolves after the window closes', async () => {
    let resolveRegister!: (value: { status: 'ok'; data: null }) => void
    commands.registerWindow.mockReturnValueOnce(new Promise(resolve => { resolveRegister = resolve }))
    commands.registerWindow.mockResolvedValueOnce({ status: 'ok', data: null })
    commands.closeWindow.mockResolvedValue({ status: 'ok', data: null })
    const store = useRemoteConnectionsStore()
    const registration = store.ensureWindowRegistered()

    const closing = store.closeWindow()
    resolveRegister({ status: 'ok', data: null })
    expect(await registration).toBe(false)
    await closing
    expect(store.windowRegistered).toBe(false)

    expect(await store.ensureWindowRegistered()).toBe(true)
    expect(commands.registerWindow).toHaveBeenCalledTimes(2)
  })

  it('starts a fresh registration while the invalidated registration is still pending', async () => {
    let resolveOld!: (value: { status: 'ok'; data: null }) => void
    commands.registerWindow.mockReturnValueOnce(new Promise(resolve => { resolveOld = resolve }))
    commands.registerWindow.mockResolvedValueOnce({ status: 'ok', data: null })
    commands.closeWindow.mockResolvedValue({ status: 'ok', data: null })
    const store = useRemoteConnectionsStore()
    const oldRegistration = store.ensureWindowRegistered()
    const closing = store.closeWindow()
    const freshRegistration = store.ensureWindowRegistered()

    expect(freshRegistration).not.toBe(oldRegistration)
    resolveOld({ status: 'ok', data: null })
    expect(await oldRegistration).toBe(false)
    await closing
    expect(await freshRegistration).toBe(true)
    expect(commands.registerWindow).toHaveBeenCalledTimes(2)
    expect(store.windowRegistered).toBe(true)
  })

  it('closes a registration that completes after the close was requested', async () => {
    let resolveRegister!: (value: { status: 'ok'; data: null }) => void
    let backendRegistered = false
    commands.registerWindow.mockImplementation(() => new Promise(resolve => { resolveRegister = (result) => {
      backendRegistered = true
      resolve(result)
    } }))
    commands.closeWindow.mockImplementation(async () => {
      if (!backendRegistered) return { status: 'error', error: { code: 'ipc', message: 'window not registered' } }
      backendRegistered = false
      return { status: 'ok', data: null }
    })
    const store = useRemoteConnectionsStore()
    const registration = store.ensureWindowRegistered()
    const closing = store.closeWindow()

    expect(commands.closeWindow).not.toHaveBeenCalled()
    resolveRegister({ status: 'ok', data: null })
    expect(await registration).toBe(false)
    await closing
    expect(commands.closeWindow).toHaveBeenCalledTimes(1)
    expect(backendRegistered).toBe(false)
    expect(store.windowRegistered).toBe(false)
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

  it('runs disconnect recovery from one message with Background progress and a retry', async () => {
    const store = await connected()
    store.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    const messages = useMessagesStore()
    const tasks = useBackgroundTasksStore()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.action).toBeDefined()
    const disconnectId = messages.items[0]?.id

    let finishConnect!: (value: { status: 'error'; error: { code: string; message: string } }) => void
    commands.connect.mockReturnValueOnce(new Promise(resolve => { finishConnect = resolve }))
    const first = messages.items[0]?.action?.run()
    await vi.waitFor(() => expect(commands.connect).toHaveBeenCalledTimes(2))
    expect(tasks.tasks.some(task => task.identityKey === ENDPOINT)).toBe(true)
    finishConnect({ status: 'error', error: { code: 'remote_connect', message: 'Connection refused' } })
    await first

    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(disconnectId)
    expect(messages.items[0]?.action).toBeDefined()
    expect(tasks.failures).toHaveLength(1)
    const pendingSession = 'session_b_1234567'
    const pendingEndpoint = `remote://${pendingSession.length}-${pendingSession}-incarnation_12345/grant_12345678901`
    const recoveredSession = 'session_c_1234567'
    const recoveredEndpoint = `remote://${recoveredSession.length}-${recoveredSession}-incarnation_12345/grant_12345678901`
    commands.connect.mockResolvedValueOnce({ status: 'ok', data: catalog({
      sessionId: pendingSession, repositories: [{ endpoint: pendingEndpoint, grantId: 'grant_12345678901',
        label: DRAFT.label, repositoryPath: DRAFT.path }],
    }) }).mockResolvedValueOnce({ status: 'ok', data: catalog({
      sessionId: recoveredSession, repositories: [{ endpoint: recoveredEndpoint, grantId: 'grant_12345678901',
        label: DRAFT.label, repositoryPath: DRAFT.path }],
    }) })
    navigationOpenPath.mockResolvedValueOnce({ status: 'pending' }).mockResolvedValueOnce({ status: 'opened' })
    await messages.items[0]?.action?.run()
    expect(navigationOpenPath).toHaveBeenCalledWith(pendingEndpoint, null, { publishFailure: false })
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-disconnect:${ENDPOINT}`)
    expect(messages.items[0]?.action).toBeDefined()
    await messages.items[0]?.action?.run()
    expect(navigationOpenPath).toHaveBeenLastCalledWith(recoveredEndpoint, null, { publishFailure: false })
    expect(messages.items).toHaveLength(0)
  })

  it('retires a non-recent disconnect after the pending load succeeds without starting another session', async () => {
    const store = await connected()
    store.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    const nextSession = 'session_b_1234567'
    const nextEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_12345/grant_12345678901`
    commands.connect.mockResolvedValueOnce({ status: 'ok', data: catalog({
      sessionId: nextSession, repositories: [{ endpoint: nextEndpoint, grantId: 'grant_12345678901',
        label: DRAFT.label, repositoryPath: DRAFT.path }],
    }) })
    const workspace = useWorkspaceStore()
    const repository = useRepositoryStore()
    const tab = workspace.openRepositoryTab(nextEndpoint)
    const state = repository.resolveTab(tab)?.state
    if (state === undefined || state === null) throw new Error('The pending remote tab must exist')
    state.repoPath = nextEndpoint
    state.loadState = 'loading'
    let finishLoad!: (result: { status: 'ready' }) => void
    const pendingLoad = new Promise<{ status: 'ready' }>(resolve => { finishLoad = resolve })
    vi.spyOn(repository, 'pendingRepositoryLoad').mockReturnValue(pendingLoad)
    navigationOpenPath.mockResolvedValue({ status: 'pending' })
    const messages = useMessagesStore()
    const toasts = useToastStore()
    const tasks = useBackgroundTasksStore()
    const action = messages.items[0]?.action
    expect(action).toBeDefined()
    const reopening = action?.run()
    await vi.waitFor(() => expect(navigationOpenPath).toHaveBeenCalledWith(nextEndpoint, null,
      { publishFailure: false }))
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    expect(tasks.tasks.some(task => task.identityKey === ENDPOINT && task.phase === 'running')).toBe(true)
    await action?.run()
    expect(commands.connect).toHaveBeenCalledTimes(2)
    state.loadState = 'ready'
    finishLoad({ status: 'ready' })
    await reopening
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
  })

  it('reopens a non-recent disconnect in its original tab and preserves its draft', async () => {
    const store = await connected()
    const workspace = useWorkspaceStore()
    const repository = useRepositoryStore()
    const tab = workspace.openRepositoryTab(ENDPOINT)
    const revision = workspace.setCommitDraft(tab, {
      repoPath: ENDPOINT, summary: 'Unsent summary', description: 'Unsent details',
      amend: false, amendHeadSha: null, amendStale: false, authorOverride: null,
    })
    expect(revision).not.toBeNull()
    store.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    const nextSession = 'session_b_1234567'
    const nextEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_12345/grant_12345678901`
    commands.connect.mockResolvedValueOnce({ status: 'ok', data: catalog({
      sessionId: nextSession, repositories: [{ endpoint: nextEndpoint, grantId: 'grant_12345678901',
        label: DRAFT.label, repositoryPath: DRAFT.path }],
    }) })
    navigationOpenPath.mockImplementation(async (path: string) => {
      expect(path).toBe(nextEndpoint)
      expect(workspace.repositoryTabFor(path)?.id).toBe(tab)
      const state = repository.resolveTab(tab)?.state
      if (state === undefined || state === null) throw new Error('Original tab must be available')
      state.repoPath = path
      state.loadState = 'ready'
      return { status: 'opened' }
    })

    await useMessagesStore().items[0]?.action?.run()

    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(tab)?.repoPath).toBe(nextEndpoint)
    expect(workspace.activeTabId).toBe(tab)
    expect(repository.resolveTab(tab)?.state.repoPath).toBe(nextEndpoint)
    expect(workspace.commitDraftFor(tab, nextEndpoint)?.summary).toBe('Unsent summary')
    expect(workspace.commitDraftFor(tab, nextEndpoint)?.revision).toBe(revision)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('reconnects a connected session when its repository grant is refused', async () => {
    const store = await connected()
    const workspace = useWorkspaceStore()
    const repository = useRepositoryStore()
    const tab = workspace.openRepositoryTab(ENDPOINT)
    repository.$patch({ repoPath: ENDPOINT, loadState: 'error',
      error: { code: 'repository_not_in_session', message: 'Repository grant refused' } })
    const nextSession = 'session_b_1234567'
    const nextEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_12345/grant_12345678901`
    commands.connect.mockResolvedValueOnce({ status: 'ok', data: catalog({
      sessionId: nextSession, repositories: [{ endpoint: nextEndpoint, grantId: 'grant_12345678901',
        label: DRAFT.label, repositoryPath: DRAFT.path }],
    }) })
    navigationOpenPath.mockImplementationOnce(async (path: string) => {
      expect(path).toBe(nextEndpoint)
      expect(workspace.repositoryTabFor(path)?.id).toBe(tab)
      const state = repository.resolveTab(tab)?.state
      if (state === undefined || state === null) throw new Error('Original tab must be available')
      state.repoPath = path
      state.loadState = 'ready'
      state.error = null
      return { status: 'opened' }
    })

    await store.reconnectAndOpen(ENDPOINT)

    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(tab)?.repoPath).toBe(nextEndpoint)
    expect(repository.resolveTab(tab)?.state).toMatchObject({ repoPath: nextEndpoint, loadState: 'ready', error: null })
    expect(store.recordFor(ENDPOINT)).toBeNull()
    expect(store.endpointForRecent(remoteRecentRepositoryUri(DRAFT))).toBe(nextEndpoint)
  })

  it('restores repository state when a non-recent reconnect load fails', async () => {
    const store = await connected()
    const workspace = useWorkspaceStore()
    const repository = useRepositoryStore()
    const tab = workspace.openRepositoryTab(ENDPOINT)
    repository.$patch({ repoPath: ENDPOINT, loadState: 'ready', commitGraph: [rootCommit],
      selectedSha: rootCommit.sha, historySelection: {
        repoPath: ENDPOINT, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
        path: null, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      } })
    store.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    const nextSession = 'session_b_1234567'
    const nextEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_12345/grant_12345678901`
    commands.connect.mockResolvedValueOnce({ status: 'ok', data: catalog({
      sessionId: nextSession, repositories: [{ endpoint: nextEndpoint, grantId: 'grant_12345678901',
        label: DRAFT.label, repositoryPath: DRAFT.path }],
    }) })
    const refused = { code: 'repository_not_in_session' as const, message: 'Remote repository unavailable' }
    navigationOpenPath.mockImplementationOnce(async () => {
      const slice = repository.resolveTab(tab)
      if (slice === null) throw new Error('Original tab must be available')
      const state = slice.state
      slice.handles.loadGeneration += 1
      state.repoPath = nextEndpoint
      state.loadState = 'error'
      state.error = refused
      state.commitGraph = []
      state.selectedSha = null
      state.historySelection = null
      return { status: 'unavailable', error: refused }
    })

    await useMessagesStore().items[0]?.action?.run()

    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(tab)?.repoPath).toBe(ENDPOINT)
    expect(repository.resolveTab(tab)?.state).toMatchObject({
      repoPath: ENDPOINT, loadState: 'ready', error: null,
      commitGraph: [rootCommit], selectedSha: rootCommit.sha,
    })
    expect(repository.resolveTab(tab)?.state.historySelection?.loadGeneration)
      .toBe(repository.resolveTab(tab)?.handles.loadGeneration)
    expect(useMessagesStore().items[0]?.action).toBeDefined()
  })

  it('preserves the tab and unsent commit draft while changing to the fresh session route', async () => {
    const store = await connected()
    const workspace = useWorkspaceStore()
    const repository = useRepositoryStore()
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })
    const tab = workspace.openRepositoryTab(ENDPOINT)
    const revision = workspace.setCommitDraft(tab, {
      repoPath: ENDPOINT, summary: 'Unsent summary', description: 'Unsent details',
      amend: false, amendHeadSha: null, amendStale: false, authorOverride: null,
    })
    expect(revision).not.toBeNull()
    const old = { schemaVersion: 1 as const, endpoint: ENDPOINT,
      sessionId: 'session_a_1234567', incarnation: 'incarnation_12345' }
    store.applyEvent({ ...old, event: { type: 'reconnecting' } })
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'reconnecting' })
    expect(workspace.commitDraftFor(tab, ENDPOINT)?.summary).toBe('Unsent summary')
    const nextSession = 'session_b_1234567'
    const newEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_67890/grant_12345678901`
    store.applyEvent({ ...old, event: { type: 'reconnected', catalog: catalog({
      sessionId: 'session_b_1234567', incarnation: 'incarnation_67890',
      repositories: [{ endpoint: newEndpoint, grantId: 'grant_12345678901', label: 'gitvane', repositoryPath: DRAFT.path }],
    }) } })
    expect(store.recordFor(ENDPOINT)).toBeNull()
    expect(store.recordFor(newEndpoint)?.health).toEqual({ status: 'connected' })
    expect(workspace.tabFor(tab)?.repoPath).toBe(newEndpoint)
    expect(workspace.commitDraftFor(tab, newEndpoint)?.summary).toBe('Unsent summary')
    expect(workspace.commitDraftFor(tab, newEndpoint)?.revision).toBe(revision)
    expect(load).toHaveBeenCalledWith(newEndpoint, tab)
  })

  it('reports failed verification after automatic reconnect', async () => {
    const store = await connected()
    const nextSession = 'session_b_1234567'
    const newEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_67890/grant_12345678901`
    store.applyEvent({
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      event: { type: 'reconnected', catalog: catalog({
        sessionId: nextSession, incarnation: 'incarnation_67890', resourceBundleStatus: 'failedVerification',
        repositories: [{ endpoint: newEndpoint, grantId: 'grant_12345678901', label: DRAFT.label, repositoryPath: DRAFT.path }],
      }) },
    })
    expect(store.recordFor(newEndpoint)?.resourceBundleStatus).toBe('failedVerification')
    expect(useMessagesStore().items.at(-1)?.text).toContain('failed verification')
  })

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
        event: { type: 'disconnected', reason, cause: null },
      })
      const health = store.recordFor(ENDPOINT)?.health
      expect(health).toEqual({ status: 'disconnected', reason, cause: null })
    }
  })

  it('keeps a disconnected endpoint terminal when an older invalidation arrives late', async () => {
    const store = await connected()
    const disconnected: RemoteRepositoryEvent = {
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      event: { type: 'disconnected', reason: 'transportLost', cause: null },
    }
    store.applyEvent(disconnected)
    store.applyEvent({
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      event: { type: 'invalidated', epoch: '1', sequence: '1', generation: '1', kind: 'changed' },
    })
    store.settleSync(ENDPOINT)
    expect(store.recordFor(ENDPOINT)?.health).toEqual({ status: 'disconnected', reason: 'transportLost', cause: null })
  })

  it('ignores an event for an endpoint with no live record', async () => {
    const store = await connected()
    expect(() => store.applyEvent({
      schemaVersion: 1, endpoint: 'remote://16-other_session_1234-other_incarnation/grant',
      sessionId: 'other_session_1234', incarnation: 'other_incarnation',
      event: { type: 'disconnected', reason: 'requested', cause: null },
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
    expect(useMessagesStore().items.at(-1)?.text).toBe('window already gone')
  })
})

describe('useRemoteConnectionsStore loadHostSpecs', () => {
  const SPECS: RemoteHostSpecs = { schemaVersion: 1, cpuCount: 8, totalMemoryBytes: 17179869184, osKernel: 'Linux 6.9.0 x86_64' }

  async function connected() {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: catalog() })
    const store = useRemoteConnectionsStore()
    await store.connect(DRAFT)
    return store
  }

  it('reports unknown for an endpoint with no live connection record, never a default value', () => {
    const store = useRemoteConnectionsStore()
    expect(store.hostSpecsFor(ENDPOINT)).toEqual({ status: 'unknown' })
    expect(commands.remoteHostSpecs).not.toHaveBeenCalled()
  })

  it('reports unknown before loadHostSpecs is called for a live record', async () => {
    const store = await connected()
    expect(store.hostSpecsFor(ENDPOINT)).toEqual({ status: 'unknown' })
  })

  it('transitions unknown -> loading -> loaded, sending the connection identity, not the endpoint', async () => {
    let resolve!: (value: { status: 'ok'; data: RemoteHostSpecs }) => void
    commands.remoteHostSpecs.mockReturnValue(new Promise((r) => { resolve = r }))
    const store = await connected()
    const pending = store.loadHostSpecs(ENDPOINT)
    expect(store.hostSpecsFor(ENDPOINT)).toEqual({ status: 'loading' })
    expect(commands.remoteHostSpecs).toHaveBeenCalledWith({
      schemaVersion: 1, host: DRAFT.host, user: DRAFT.user, port: DRAFT.port,
    })
    resolve({ status: 'ok', data: SPECS })
    await pending
    expect(store.hostSpecsFor(ENDPOINT)).toEqual({ status: 'loaded', specs: SPECS })
  })

  it('surfaces the typed IpcError message on a failed probe, never a silent fallback', async () => {
    commands.remoteHostSpecs.mockResolvedValue({ status: 'error', error: { code: 'remote_host_specs', message: 'ssh: connection refused' } })
    const store = await connected()
    await store.loadHostSpecs(ENDPOINT)
    expect(store.hostSpecsFor(ENDPOINT)).toEqual({ status: 'failed', message: 'ssh: connection refused' })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it('surfaces a thrown error message rather than swallowing it', async () => {
    commands.remoteHostSpecs.mockRejectedValue(new Error('daemon socket closed'))
    const store = await connected()
    await store.loadHostSpecs(ENDPOINT)
    expect(store.hostSpecsFor(ENDPOINT)).toEqual({ status: 'failed', message: 'daemon socket closed' })
  })

  it('does nothing for an endpoint with no live connection record', async () => {
    const store = useRemoteConnectionsStore()
    await store.loadHostSpecs(ENDPOINT)
    expect(commands.remoteHostSpecs).not.toHaveBeenCalled()
  })

  it('de-duplicates a probe already in flight for the same connection identity', async () => {
    let resolve!: (value: { status: 'ok'; data: RemoteHostSpecs }) => void
    commands.remoteHostSpecs.mockReturnValue(new Promise((r) => { resolve = r }))
    const store = await connected()
    const first = store.loadHostSpecs(ENDPOINT)
    const second = store.loadHostSpecs(ENDPOINT)
    resolve({ status: 'ok', data: SPECS })
    await Promise.all([first, second])
    expect(commands.remoteHostSpecs).toHaveBeenCalledTimes(1)
  })

  it('retries a failed probe on a later call instead of sticking forever', async () => {
    commands.remoteHostSpecs.mockResolvedValueOnce({ status: 'error', error: { code: 'remote_host_specs', message: 'unreachable' } })
    const store = await connected()
    await store.loadHostSpecs(ENDPOINT)
    expect(store.hostSpecsFor(ENDPOINT)).toEqual({ status: 'failed', message: 'unreachable' })
    commands.remoteHostSpecs.mockResolvedValueOnce({ status: 'ok', data: SPECS })
    await store.loadHostSpecs(ENDPOINT)
    expect(store.hostSpecsFor(ENDPOINT)).toEqual({ status: 'loaded', specs: SPECS })
    expect(commands.remoteHostSpecs).toHaveBeenCalledTimes(2)
  })

  it('shares one probe result across sibling repositories on the same host identity', async () => {
    commands.remoteHostSpecs.mockResolvedValue({ status: 'ok', data: SPECS })
    const store = await connected()
    const SIBLING_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_sibling'
    store.$patch({
      connections: {
        ...store.connections,
        [SIBLING_ENDPOINT]: {
          endpoint: SIBLING_ENDPOINT, host: DRAFT.host, user: DRAFT.user, port: DRAFT.port,
          path: '/home/ada/sibling', label: 'sibling', sessionId: 'session_a_1234567',
          incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
        },
      },
    })
    await store.loadHostSpecs(ENDPOINT)
    expect(store.hostSpecsFor(SIBLING_ENDPOINT)).toEqual({ status: 'loaded', specs: SPECS })
    expect(commands.remoteHostSpecs).toHaveBeenCalledTimes(1)
  })
})

describe('useRemoteConnectionsStore resolveSessionCatalog', () => {
  const PARENT_ENDPOINT = ENDPOINT
  const SIBLING_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_sibling'
  const SIBLING_PATH = '/home/ada/sibling'
  const FOREIGN_SESSION_ENDPOINT = 'remote://16-foreign_session_1-incarnation_12345/grant_foreign'
  const FOREIGN_INCARNATION_ENDPOINT = 'remote://16-session_a_1234567-incarnation_99999/grant_restarted'

  function populatedStore() {
    const store = useRemoteConnectionsStore()
    store.$patch({
      connections: {
        [PARENT_ENDPOINT]: {
          endpoint: PARENT_ENDPOINT, host: DRAFT.host, user: DRAFT.user, port: DRAFT.port,
          path: DRAFT.path, label: 'gitvane', sessionId: 'session_a_1234567',
          incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
        },
        [SIBLING_ENDPOINT]: {
          endpoint: SIBLING_ENDPOINT, host: DRAFT.host, user: DRAFT.user, port: DRAFT.port,
          path: SIBLING_PATH, label: 'sibling', sessionId: 'session_a_1234567',
          incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
        },
      },
    })
    return store
  }

  it('resolves exact current endpoint and same-session target grants by endpoint and path', () => {
    const store = populatedStore()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, PARENT_ENDPOINT)).toBe(PARENT_ENDPOINT)
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_ENDPOINT)).toBe(SIBLING_ENDPOINT)
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_PATH)).toBe(SIBLING_ENDPOINT)
  })

  it('refuses targets from foreign sessions or incarnations', () => {
    const store = populatedStore()
    store.$patch({
      connections: {
        ...store.connections,
        [FOREIGN_SESSION_ENDPOINT]: {
          endpoint: FOREIGN_SESSION_ENDPOINT, host: DRAFT.host, user: DRAFT.user, port: DRAFT.port,
          path: '/home/ada/foreign', label: 'foreign', sessionId: 'foreign_session_1',
          incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
        },
        [FOREIGN_INCARNATION_ENDPOINT]: {
          endpoint: FOREIGN_INCARNATION_ENDPOINT, host: DRAFT.host, user: DRAFT.user, port: DRAFT.port,
          path: '/home/ada/restarted', label: 'restarted', sessionId: 'session_a_1234567',
          incarnation: 'incarnation_99999', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
        },
      },
    })
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, FOREIGN_SESSION_ENDPOINT)).toBeNull()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, FOREIGN_INCARNATION_ENDPOINT)).toBeNull()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, '/home/ada/foreign')).toBeNull()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, '/home/ada/restarted')).toBeNull()
  })

  it('refuses absent targets, absent parents and corrupted parent key entries', () => {
    const store = populatedStore()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, 'remote://16-session_a_1234567-incarnation_12345/nonexistent')).toBeNull()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, '/home/ada/nonexistent')).toBeNull()
    expect(store.resolveSessionCatalog('remote://nonexistent/parent', SIBLING_PATH)).toBeNull()
    store.connections[PARENT_ENDPOINT]!.endpoint = 'remote://mismatched-key'
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_PATH)).toBeNull()
  })

  it('refuses disconnected parent or target, but accepts invalidated status', () => {
    const store = populatedStore()
    store.connections[SIBLING_ENDPOINT]!.health = { status: 'invalidated', kind: 'changed' }
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_PATH)).toBe(SIBLING_ENDPOINT)

    store.connections[SIBLING_ENDPOINT]!.health = { status: 'disconnected', reason: 'requested', cause: null }
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_PATH)).toBeNull()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_ENDPOINT)).toBeNull()

    store.connections[SIBLING_ENDPOINT]!.health = { status: 'connected' }
    store.connections[PARENT_ENDPOINT]!.health = { status: 'disconnected', reason: 'transportLost', cause: null }
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_PATH)).toBeNull()
  })

  it('refuses ambiguous physical paths matching multiple session records and refuses path heuristics', () => {
    const store = populatedStore()
    const AMBIGUOUS_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_dup'
    store.$patch({
      connections: {
        ...store.connections,
        [AMBIGUOUS_ENDPOINT]: {
          endpoint: AMBIGUOUS_ENDPOINT, host: DRAFT.host, user: DRAFT.user, port: DRAFT.port,
          path: SIBLING_PATH, label: 'dup', sessionId: 'session_a_1234567',
          incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
        },
      },
    })
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_PATH)).toBeNull()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, `${SIBLING_PATH}/`)).toBeNull()
    expect(store.resolveSessionCatalog(PARENT_ENDPOINT, SIBLING_PATH.replace('/home/', '~/'))).toBeNull()
  })
})
