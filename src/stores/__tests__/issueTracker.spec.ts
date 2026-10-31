import { createPinia, setActivePinia } from 'pinia'
import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { ISSUE_TRACKER_COPY, ISSUE_TRACKER_MUTATION_REPLAY } from '@/constants/issueTracker'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useMessagesStore } from '@/stores/messages'
const ipc = vi.hoisted(() => ({ listIssueTrackerConnections: vi.fn(), getIssueTrackerBindings: vi.fn(), connectIssueTracker: vi.fn(), disconnectIssueTracker: vi.fn(), putIssueTrackerBinding: vi.fn(), removeIssueTrackerBinding: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))
const connection = { connectionId: 'work', label: 'Work', baseUrl: 'https://tracker.example/', source: 'youTrack' as const }
const success = <T>(data: T) => ({ status: 'ok' as const, data })
const failure = (code: string, message: string) => ({ status: 'error' as const, error: { code, message } })
const bindingResult = (bindings: unknown[]) => success({ bindings, lookupFailures: [] })
beforeEach(() => {
  setActivePinia(createPinia()); vi.resetAllMocks()
  ipc.listIssueTrackerConnections.mockResolvedValue(success([connection]))
  ipc.getIssueTrackerBindings.mockResolvedValue(bindingResult([]))
  ipc.putIssueTrackerBinding.mockResolvedValue(success(null))
  ipc.removeIssueTrackerBinding.mockResolvedValue(success(null))
  ipc.disconnectIssueTracker.mockResolvedValue(success(null))
})
describe('issue tracker configuration', () => {
  it('lists tracker connections through the generated IPC command', async () => {
    const store = useIssueTrackerStore()

    await expect(store.listConnections()).resolves.toEqual(success([connection]))

    expect(ipc.listIssueTrackerConnections).toHaveBeenCalledTimes(1)
  })

  it('keeps verified issue chips and reports an oversized binding response', async () => {
    ipc.getIssueTrackerBindings.mockResolvedValue(bindingResult([{ repositoryPath: '/repo', connectionId: 'work', prefixes: [
      'NGG', ...Array.from({ length: 16 }, (_, index) => `A${index}`),
    ] }]))
    const store = useIssueTrackerStore()
    store.setRepository('/repo')
    await flushPromises()
    expect(store.bindingFailure).toBe('tooManyPrefixes')
    expect(useMessagesStore().items.filter(item => item.key.includes('issue-tracker-bindings'))).toHaveLength(1)
    expect(store.bindings[0]?.prefixes).toHaveLength(16)
    expect(store.bindings[0]?.prefixes).toContain('NGG')
    expect(store.bindings[0]?.prefixes).not.toContain('A15')
  })
  it('keeps valid bindings when another backend binding is malformed', async () => {
    ipc.getIssueTrackerBindings.mockResolvedValue(bindingResult([
      { repositoryPath: '/repo', connectionId: 'work', prefixes: ['NGG'] },
      { repositoryPath: '/repo', connectionId: 'broken', prefixes: null },
    ]))
    const store = useIssueTrackerStore()
    store.setRepository('/repo')
    await flushPromises()
    expect(store.bindingFailure).toBe('invalidConfiguration')
    expect(useMessagesStore().items.filter(item => item.key.includes('issue-tracker-bindings'))).toHaveLength(1)
    expect(store.bindings).toEqual([{ repositoryPath: '/repo', connectionId: 'work', prefixes: ['NGG'] }])
  })
  it('shows the rejected IPC message when loading connections fails', async () => {
    ipc.listIssueTrackerConnections.mockRejectedValue({ code: 'provider', message: 'Tracker credentials are locked' })
    const store = useIssueTrackerStore()
    await store.load()
    expect(store.error).toBe('Tracker credentials are locked')
  })

  it.each(['error result', 'rejected promise'] as const)(
    'waits for %s keychain approval in Background jobs and resumes loading', async delivery => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      try {
        const pending = { code: CREDENTIAL_STORE_PENDING_CODE, message: 'Keychain approval pending' }
        if (delivery === 'error result') ipc.listIssueTrackerConnections.mockResolvedValueOnce({ status: 'error', error: pending })
        else ipc.listIssueTrackerConnections.mockRejectedValueOnce(pending)
        const store = useIssueTrackerStore()
        const loaded = store.load()
        await flushPromises()
        expect(store.loading).toBe(true)
        expect(store.error).toBeNull()
        expect(useMessagesStore().items).toHaveLength(0)
        expect(useBackgroundTasksStore().tasks.filter(task => task.identityKey === 'issue-tracker-load')).toHaveLength(1)

        await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.waitDelayMs)
        await loaded
        expect(store.connections).toEqual([connection])
        expect(store.loading).toBe(false)
        expect(useMessagesStore().items).toHaveLength(0)
        expect(useBackgroundTasksStore().tasks.filter(task => task.identityKey === 'issue-tracker-load')).toHaveLength(0)
      } finally { vi.useRealTimers() }
    })

  it('keeps tracker connections loading through busy responses until capacity returns', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      const busy = { status: 'error', error: { code: 'scheduler_saturated', message: 'Tracker busy' } }
      for (let attempt = 0; attempt < TRANSIENT_READ_RETRY.attempts + 1; attempt += 1) {
        ipc.listIssueTrackerConnections.mockResolvedValueOnce(busy)
      }
      const store = useIssueTrackerStore()
      const loaded = store.load()
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        + TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier)
      expect(store.loading).toBe(true)
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.waitDelayMs
        + TRANSIENT_READ_RETRY.initialDelayMs)
      await loaded
      expect(ipc.listIssueTrackerConnections).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 2)
      expect(store.connections).toEqual([connection])
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('keeps repository bindings pending until keychain approval resolves', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      ipc.getIssueTrackerBindings.mockResolvedValueOnce({ status: 'error', error: {
        code: CREDENTIAL_STORE_PENDING_CODE, message: 'Keychain approval pending',
      } }).mockResolvedValueOnce(bindingResult([{ repositoryPath: '/repo', connectionId: 'work', prefixes: ['NGG'] }]))
      const store = useIssueTrackerStore()
      store.setRepository('/repo')
      await flushPromises()
      expect(store.loading).toBe(true)
      expect(store.error).toBeNull()
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().tasks.filter(task => task.identityKey === 'issue-tracker-load')).toHaveLength(1)

      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.waitDelayMs)
      await flushPromises()
      expect(store.bindings).toEqual([{ repositoryPath: '/repo', connectionId: 'work', prefixes: ['NGG'] }])
      expect(store.loading).toBe(false)
      expect(useBackgroundTasksStore().tasks.filter(task => task.identityKey === 'issue-tracker-load')).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('shows the rejected IPC message when a mutation fails', async () => {
    ipc.disconnectIssueTracker.mockRejectedValue({ code: 'provider', message: 'Tracker refused to disconnect' })
    const store = useIssueTrackerStore()
    await store.disconnect(connection)
    expect(store.error).toBe('Tracker refused to disconnect')
  })
  it('publishes every repeated mutation failure to message centre de-duplication', async () => {
    ipc.disconnectIssueTracker.mockRejectedValue({ code: 'provider', message: 'Tracker refused to disconnect' })
    const store = useIssueTrackerStore()
    const messages = useMessagesStore()
    await store.disconnect(connection)
    await store.disconnect(connection)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(2)
  })
  it('updates one disconnect failure across codes while keeping connect separate', async () => {
    ipc.disconnectIssueTracker
      .mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Provider refused' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Store refused' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Provider refused' } })
    const store = useIssueTrackerStore()
    const messages = useMessagesStore()
    await store.disconnect(connection)
    await store.disconnect(connection)
    await store.disconnect(connection)
    ipc.connectIssueTracker.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Connect refused' } })
    await store.connect(connection, 'token', '')
    expect(messages.items).toHaveLength(2)
    expect(messages.items.find(item => item.text === 'provider: Provider refused')?.count).toBe(3)
    expect(messages.items.some(item => item.text === 'store: Store refused')).toBe(false)
    expect(messages.items.find(item => item.text === 'provider: Connect refused')?.count).toBe(1)
  })
  it('discards an old repository response instead of activating its prefixes', async () => {
    let finish!: (value: ReturnType<typeof bindingResult>) => void
    ipc.getIssueTrackerBindings.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const store = useIssueTrackerStore()
    store.setRepository('/old'); store.setRepository('/new'); await flushPromises()
    finish(bindingResult([{ repositoryPath: '/old', connectionId: 'work', prefixes: ['OLD'] }]))
    await flushPromises()
    expect(store.repoPath).toBe('/new'); expect(store.bindings).toEqual([])
    expect(ipc.getIssueTrackerBindings.mock.calls).toEqual([['/old', false], ['/new', false]])
  })
  it('releases the mutation guard on repository switch without letting the old request finish the new mutation', async () => {
    type BindingOutcome = ReturnType<typeof success<null>> | { status: 'error'; error: { code: string; message: string } }
    let finishOld!: (value: BindingOutcome) => void
    let finishNew!: (value: BindingOutcome) => void
    ipc.putIssueTrackerBinding
      .mockImplementationOnce(() => new Promise<BindingOutcome>(resolve => { finishOld = resolve }))
      .mockImplementationOnce(() => new Promise<BindingOutcome>(resolve => { finishNew = resolve }))
    const store = useIssueTrackerStore()
    store.setRepository('/old'); await flushPromises()
    const oldMutation = store.savePrefixes('work', ['OLD'])
    expect(store.pending).toBe(true)

    store.setRepository('/new'); await flushPromises()
    expect(store.pending).toBe(false)
    const newMutation = store.savePrefixes('work', ['NEW'])
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledWith({ repositoryPath: '/new', connectionId: 'work', prefixes: ['NEW'] })
    expect(store.pending).toBe(true)

    finishOld({ status: 'error', error: { code: 'store', message: 'Old repository failed' } })
    await oldMutation
    expect(store.pending).toBe(true)
    expect(store.error).toBeNull()
    expect(useMessagesStore().items).toMatchObject([
      { failure: { kind: 'issue-tracker', code: 'store', repository: '/old' } },
    ])
    expect(ipc.getIssueTrackerBindings.mock.calls).toEqual([['/old', false], ['/new', false]])

    finishNew(success(null))
    await newMutation
    expect(store.pending).toBe(false)
    expect(store.notice).toBe(ISSUE_TRACKER_COPY.bound)
    expect(ipc.getIssueTrackerBindings.mock.calls).toEqual([['/old', false], ['/new', false], ['/new', false]])
  })
  it('keeps partial setup recoverable without claiming success or storing tokens', async () => {
    const partial = { kind: 'partial', connection, credentials: 'cleanupUncertain', metadataError: { code: 'store', message: 'Disk full' }, cleanupError: { code: 'provider', message: 'Keychain unavailable' } }
    ipc.connectIssueTracker.mockResolvedValue(success(partial))
    const store = useIssueTrackerStore()
    await store.connect(connection, 'private-test-token', '')
    expect(store.recovery).toEqual(partial); expect(store.notice).toBeNull()
    expect(JSON.stringify(store.$state)).not.toContain('private-test-token')
    await store.disconnect(store.recovery!.connection)
    expect(ipc.disconnectIssueTracker).toHaveBeenCalledWith(connection)
    expect(store.recovery).toBeNull()
  })
  it('publishes every identical partial connection attempt', async () => {
    const partial = { kind: 'partial', connection, credentials: 'cleanupUncertain',
      metadataError: { code: 'store', message: 'Disk full' }, cleanupError: null }
    ipc.connectIssueTracker.mockResolvedValue(success(partial))
    const store = useIssueTrackerStore()
    await store.connect(connection, 'private-test-token', '')
    await store.connect(connection, 'private-test-token', '')
    const messages = useMessagesStore()
    expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(2)
  })
  it('retains recovery identity when cleanup fails and prevents orphaning a second connection', async () => {
    const store = useIssueTrackerStore()
    store.recovery = { kind: 'partial', connection, credentials: 'cleanupUncertain', metadataError: { code: 'store', message: 'Disk full' }, cleanupError: null }
    ipc.disconnectIssueTracker.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Locked' } })
    await store.disconnect(connection)
    await store.connect({ ...connection, connectionId: 'other' }, 'secret', '')
    expect(store.recovery?.connection.connectionId).toBe('work')
    expect(ipc.connectIssueTracker).not.toHaveBeenCalled()
  })
  it('invalidates immediately and validates aggregate prefix bounds before IPC', async () => {
    const store = useIssueTrackerStore(); store.setRepository('/repo'); await flushPromises()
    store.bindings = [{ repositoryPath: '/repo', connectionId: 'other', prefixes: Array.from({ length: 9 }, (_, i) => `A${i}`) }]
    await store.savePrefixes('work', Array.from({ length: 9 }, (_, i) => `B${i}`))
    expect(ipc.putIssueTrackerBinding).not.toHaveBeenCalled(); expect(store.error).not.toBeNull()
    const revision = store.revision
    await store.savePrefixes('work', ['NGG'])
    expect(store.revision).toBeGreaterThan(revision)
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledWith({ repositoryPath: '/repo', connectionId: 'work', prefixes: ['NGG'] })
    await store.removePrefixes('work')
    expect(ipc.removeIssueTrackerBinding).toHaveBeenCalledWith('/repo', 'work')
  })
})
describe('issue tracker waiting mutations', () => {
  afterEach(() => { vi.useRealTimers() })
  it('keeps a credential-pending write quiet while tracker bindings need credentials', async () => {
    let credentialBlocked = false
    ipc.getIssueTrackerBindings.mockImplementation(() => Promise.resolve(credentialBlocked
      ? failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access') : bindingResult([])))
    const store = useIssueTrackerStore(); store.setRepository('/repo'); await flushPromises()
    credentialBlocked = true
    ipc.putIssueTrackerBinding.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    await store.savePrefixes('work', ['NGG'])
    expect(ipc.getIssueTrackerBindings).toHaveBeenCalledTimes(1)
    expect(store.credentialWaiting).toBe(true)
    expect(store.error).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', repoPath: '/repo', subject: 'work' }])
    credentialBlocked = false
    await store.replayCredentialWaiting()
    expect(ipc.getIssueTrackerBindings).toHaveBeenCalledTimes(2)
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('keeps a credential-pending binding write as a waiting job and replays it on retry', async () => {
    ipc.putIssueTrackerBinding.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    const store = useIssueTrackerStore(); store.setRepository('/repo'); await flushPromises()
    await store.savePrefixes('work', ['NGG'])
    expect(store.pending).toBe(false); expect(store.error).toBeNull(); expect(store.notice).toBeNull()
    expect(store.credentialWaiting).toBe(true)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', repoPath: '/repo', subject: 'work' }])
    await store.replayCredentialWaiting()
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(2)
    expect(ipc.putIssueTrackerBinding).toHaveBeenLastCalledWith({ repositoryPath: '/repo', connectionId: 'work', prefixes: ['NGG'] })
    expect(store.notice).toBe(ISSUE_TRACKER_COPY.bound)
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('does not restore a saved override after a later remove', async () => {
    ipc.putIssueTrackerBinding.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    const store = useIssueTrackerStore(); store.setRepository('/repo'); await flushPromises()
    await store.savePrefixes('work', ['NGG'])
    expect(store.credentialWaiting).toBe(true)
    await store.removePrefixes('work')
    await store.replayCredentialWaiting()
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(1)
    expect(ipc.removeIssueTrackerBinding).toHaveBeenCalledTimes(1)
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('does not reconnect after a later disconnect', async () => {
    ipc.connectIssueTracker.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    const store = useIssueTrackerStore()
    await store.connect(connection, 'private-test-token', '')
    await store.disconnect(connection)
    await store.replayCredentialWaiting()
    expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(1)
    expect(ipc.disconnectIssueTracker).toHaveBeenCalledTimes(1)
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('replays a credential-pending connect with the original token and never stores it', async () => {
    ipc.connectIssueTracker
      .mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
      .mockResolvedValueOnce(success({ kind: 'connected', connection }))
    const store = useIssueTrackerStore()
    await store.connect(connection, 'private-test-token', '')
    expect(store.credentialWaiting).toBe(true)
    expect(JSON.stringify(store.$state)).not.toContain('private-test-token')
    await store.replayCredentialWaiting()
    expect(ipc.connectIssueTracker).toHaveBeenLastCalledWith(connection, 'private-test-token')
    expect(store.notice).toBe(ISSUE_TRACKER_COPY.connected)
    expect(store.credentialWaiting).toBe(false)
  })
  it('keeps a credential-pending disconnect waiting instead of reporting failure', async () => {
    ipc.disconnectIssueTracker.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    const store = useIssueTrackerStore()
    await store.disconnect(connection)
    expect(store.error).toBeNull(); expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toHaveLength(1)
    await store.replayCredentialWaiting()
    expect(ipc.disconnectIssueTracker).toHaveBeenCalledTimes(2)
    expect(store.notice).toBe(ISSUE_TRACKER_COPY.disconnected)
  })
  it('replays a focus request after an unrelated pending mutation clears', async () => {
    let finishDisconnect!: (value: ReturnType<typeof success<null>>) => void
    ipc.connectIssueTracker.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
      .mockResolvedValueOnce(success({ kind: 'connected', connection }))
    ipc.disconnectIssueTracker.mockImplementationOnce(() => new Promise(resolve => { finishDisconnect = resolve }))
    const store = useIssueTrackerStore()
    await store.connect(connection, 'private-test-token', '')
    const disconnect = store.disconnect({ ...connection, connectionId: 'other' })
    expect(store.pending).toBe(true)
    await store.replayCredentialWaiting()
    expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(1)
    finishDisconnect(success(null))
    await disconnect
    await flushPromises()
    expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(2)
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('drains every deferred credential replay after an unrelated mutation clears', async () => {
    let finishDisconnect!: (value: ReturnType<typeof success<null>>) => void
    ipc.putIssueTrackerBinding
      .mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
      .mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    ipc.disconnectIssueTracker.mockImplementationOnce(() => new Promise(resolve => { finishDisconnect = resolve }))
    const store = useIssueTrackerStore()
    store.setRepository('/old'); await flushPromises()
    await store.savePrefixes('work', ['OLD'])
    store.setRepository('/new'); await flushPromises()
    await store.savePrefixes('work', ['NEW'])
    const disconnect = store.disconnect({ ...connection, connectionId: 'other' })
    await store.replayCredentialWaiting()
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(2)
    finishDisconnect(success(null))
    await disconnect
    await flushPromises()
    expect(ipc.putIssueTrackerBinding.mock.calls).toEqual([
      [{ repositoryPath: '/old', connectionId: 'work', prefixes: ['OLD'] }],
      [{ repositoryPath: '/new', connectionId: 'work', prefixes: ['NEW'] }],
      [{ repositoryPath: '/old', connectionId: 'work', prefixes: ['OLD'] }],
      [{ repositoryPath: '/new', connectionId: 'work', prefixes: ['NEW'] }],
    ])
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('supersedes waiting prefix writes across repositories when disconnecting', async () => {
    ipc.putIssueTrackerBinding.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    ipc.removeIssueTrackerBinding.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    const store = useIssueTrackerStore()
    store.setRepository('/old'); await flushPromises()
    await store.savePrefixes('work', ['OLD'])
    store.setRepository('/new'); await flushPromises()
    await store.removePrefixes('work')
    expect(useBackgroundTasksStore().queued).toHaveLength(2)
    await store.disconnect(connection)
    await store.replayCredentialWaiting()
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(1)
    expect(ipc.removeIssueTrackerBinding).toHaveBeenCalledTimes(1)
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('discards a late prefix wait after disconnecting its connection', async () => {
    type BindingOutcome = ReturnType<typeof success<null>> | ReturnType<typeof failure>
    let finishOld!: (value: BindingOutcome) => void
    ipc.putIssueTrackerBinding.mockImplementationOnce(() => new Promise<BindingOutcome>(resolve => { finishOld = resolve }))
    const store = useIssueTrackerStore()
    store.setRepository('/old'); await flushPromises()
    const save = store.savePrefixes('work', ['OLD'])
    store.setRepository('/new'); await flushPromises()
    await store.disconnect(connection)
    finishOld(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    await save
    await store.replayCredentialWaiting()
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(1)
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('cancels a scheduled prefix replay after disconnecting its connection', async () => {
    vi.useFakeTimers()
    ipc.putIssueTrackerBinding.mockResolvedValue(failure('busy', 'Scheduler busy'))
    const store = useIssueTrackerStore(); store.setRepository('/repo'); await vi.advanceTimersByTimeAsync(0)
    const save = store.savePrefixes('work', ['NGG'])
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs * 10)
    await save
    expect(useBackgroundTasksStore().queued).toHaveLength(1)
    await store.disconnect(connection)
    await vi.advanceTimersByTimeAsync(ISSUE_TRACKER_MUTATION_REPLAY.delayMs)
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('replays a busy mutation as a waiting job once the scheduler frees up', async () => {
    vi.useFakeTimers()
    ipc.removeIssueTrackerBinding
      .mockResolvedValueOnce(failure('busy', 'Scheduler busy')).mockResolvedValueOnce(failure('busy', 'Scheduler busy'))
      .mockResolvedValueOnce(failure('busy', 'Scheduler busy'))
    const store = useIssueTrackerStore(); store.setRepository('/repo'); await vi.advanceTimersByTimeAsync(0)
    const removal = store.removePrefixes('work')
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs * 10)
    await removal
    expect(ipc.removeIssueTrackerBinding).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(store.error).toBeNull(); expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'issue-tracker-mutation', subject: 'work' }])
    await vi.advanceTimersByTimeAsync(ISSUE_TRACKER_MUTATION_REPLAY.delayMs)
    expect(ipc.removeIssueTrackerBinding).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(store.notice).toBe(ISSUE_TRACKER_COPY.unbound)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('reports exhausted busy replays once as a typed failure', async () => {
    vi.useFakeTimers()
    ipc.putIssueTrackerBinding.mockResolvedValue(failure('busy', 'Scheduler busy'))
    const store = useIssueTrackerStore(); store.setRepository('/repo'); await vi.advanceTimersByTimeAsync(0)
    const save = store.savePrefixes('work', ['NGG'])
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs * 10)
    await save
    await vi.advanceTimersByTimeAsync(ISSUE_TRACKER_MUTATION_REPLAY.delayMs * (ISSUE_TRACKER_MUTATION_REPLAY.maxReplays + 1))
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts * (ISSUE_TRACKER_MUTATION_REPLAY.maxReplays + 1))
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ severity: 'error', failure: { kind: 'issue-tracker', code: 'busy', repository: '/repo' } })
    expect(messages[0]?.text).toBe('busy: Scheduler busy')
    expect(store.error).toBe('busy: Scheduler busy')
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(ISSUE_TRACKER_MUTATION_REPLAY.delayMs * 10)
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts * (ISSUE_TRACKER_MUTATION_REPLAY.maxReplays + 1))
  })
  it('keeps the busy replay budget independent of credential-pending replays', async () => {
    vi.useFakeTimers()
    const awaitingApproval = failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access')
    ipc.putIssueTrackerBinding.mockResolvedValueOnce(awaitingApproval).mockResolvedValueOnce(awaitingApproval)
      .mockResolvedValueOnce(awaitingApproval).mockResolvedValue(failure('busy', 'Scheduler busy'))
    const store = useIssueTrackerStore(); store.setRepository('/repo'); await vi.advanceTimersByTimeAsync(0)
    const save = store.savePrefixes('work', ['NGG']); await vi.advanceTimersByTimeAsync(0); await save
    await store.replayCredentialWaiting()
    await store.replayCredentialWaiting()
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(3)
    expect(store.credentialWaiting).toBe(true)
    const busyReplay = store.replayCredentialWaiting()
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs * 10); await busyReplay
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(3 + TRANSIENT_READ_RETRY.attempts)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    const replayWindow = ISSUE_TRACKER_MUTATION_REPLAY.delayMs + TRANSIENT_READ_RETRY.initialDelayMs * 10
    for (let replay = 1; replay < ISSUE_TRACKER_MUTATION_REPLAY.maxReplays; replay += 1) {
      await vi.advanceTimersByTimeAsync(replayWindow)
      expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(3 + TRANSIENT_READ_RETRY.attempts * (replay + 1))
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    }
    await vi.advanceTimersByTimeAsync(replayWindow)
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(3 + TRANSIENT_READ_RETRY.attempts * (ISSUE_TRACKER_MUTATION_REPLAY.maxReplays + 1))
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ severity: 'error', failure: { kind: 'issue-tracker', code: 'busy', repository: '/repo' } })
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('keeps a credential-pending binding write for its original repository after a switch', async () => {
    ipc.putIssueTrackerBinding.mockResolvedValueOnce(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    const store = useIssueTrackerStore(); store.setRepository('/old'); await flushPromises()
    await store.savePrefixes('work', ['OLD'])
    expect(store.credentialWaiting).toBe(true)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ repoPath: '/old', subject: 'work' }])
    store.setRepository('/new'); await flushPromises()
    expect(store.credentialWaiting).toBe(true)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ repoPath: '/old', subject: 'work' }])
    await store.replayCredentialWaiting()
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(2)
    expect(ipc.putIssueTrackerBinding).toHaveBeenLastCalledWith({ repositoryPath: '/old', connectionId: 'work', prefixes: ['OLD'] })
    expect(store.repoPath).toBe('/new')
    expect(store.notice).toBeNull()
    expect(store.credentialWaiting).toBe(false)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('keeps a busy binding write scheduled for its original repository after a switch', async () => {
    vi.useFakeTimers()
    ipc.removeIssueTrackerBinding
      .mockResolvedValueOnce(failure('busy', 'Scheduler busy')).mockResolvedValueOnce(failure('busy', 'Scheduler busy'))
      .mockResolvedValueOnce(failure('busy', 'Scheduler busy'))
    const store = useIssueTrackerStore(); store.setRepository('/old'); await vi.advanceTimersByTimeAsync(0)
    const removal = store.removePrefixes('work')
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs * 10)
    await removal
    expect(useBackgroundTasksStore().queued).toMatchObject([{ repoPath: '/old', subject: 'work' }])
    store.setRepository('/new'); await vi.advanceTimersByTimeAsync(0)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ repoPath: '/old', subject: 'work' }])
    await vi.advanceTimersByTimeAsync(ISSUE_TRACKER_MUTATION_REPLAY.delayMs)
    expect(ipc.removeIssueTrackerBinding).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(ipc.removeIssueTrackerBinding).toHaveBeenLastCalledWith('/old', 'work')
    expect(store.notice).toBeNull()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
  it('parks a credential-pending binding response that arrives after a repository switch', async () => {
    type BindingOutcome = ReturnType<typeof success<null>> | ReturnType<typeof failure>
    let finishOld!: (value: BindingOutcome) => void
    ipc.putIssueTrackerBinding.mockImplementationOnce(() => new Promise<BindingOutcome>(resolve => { finishOld = resolve }))
    const store = useIssueTrackerStore(); store.setRepository('/old'); await flushPromises()
    const save = store.savePrefixes('work', ['OLD'])
    store.setRepository('/new'); await flushPromises()
    finishOld(failure(CREDENTIAL_STORE_PENDING_CODE, 'Approve keychain access'))
    await save
    expect(store.credentialWaiting).toBe(true)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ repoPath: '/old', subject: 'work' }])
    await store.replayCredentialWaiting()
    expect(ipc.putIssueTrackerBinding).toHaveBeenCalledTimes(2)
    expect(ipc.putIssueTrackerBinding).toHaveBeenLastCalledWith({ repositoryPath: '/old', connectionId: 'work', prefixes: ['OLD'] })
    expect(store.repoPath).toBe('/new')
    expect(store.notice).toBeNull()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
})
