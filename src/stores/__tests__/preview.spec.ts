import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY, PREVIEW_PANEL_DEFAULT_WIDTH_PX } from '@/constants/preview'
import { useMessagesStore } from '@/stores/messages'
import { PreviewApiError } from '@/api/preview'
import { transitionPreviewStatus, usePreviewStore } from '@/stores/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { PreviewStatus, PreviewStatusEvent } from '@/stores/preview'
import type { PreviewIdentity, PreviewSession, PreviewSettings } from '@/types/generated/bindings'

const api = vi.hoisted(() => ({
  PreviewApiError: class extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
  resolvePreviewIdentity: vi.fn(),
  getPreviewConfiguration: vi.fn(),
  readPreviewConfigurationSource: vi.fn(),
  savePreviewProposal: vi.fn(),
  approvePreviewConfiguration: vi.fn(),
  exportPreviewConfiguration: vi.fn(),
  writePreviewConfiguration: vi.fn(),
  getPreviewSession: vi.fn(),
  startPreview: vi.fn(),
  stopPreview: vi.fn(),
  nextPreviewWebviewOwner: vi.fn().mockReturnValue(1),
}))
vi.mock('@/api/preview', () => api)

const OID_LENGTH = 40
const REVISION = 'a'.repeat(OID_LENGTH)
const NEXT_REVISION = 'b'.repeat(OID_LENGTH)
const REPOSITORY = '/review/repository'
const PULL_REQUEST = 'pull_request:123'
const TAB = 'review-tab'
const identity: PreviewIdentity = {
  repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider_repository:123',
  pullRequestId: PULL_REQUEST, revision: REVISION,
}
const DIGEST = 'a'.repeat(64)
const NEXT_DIGEST = 'b'.repeat(64)
const SAVED_DIGEST = 'c'.repeat(64)
const settings = { identity, proposal: { image: 'sha256:fixture' }, proposalSha256: DIGEST,
  localAuthorization: { proposalSha256: DIGEST } } as PreviewSettings

const loadingStatus: PreviewStatus = { kind: 'loading' }
const configuredStatus: PreviewStatus = { kind: 'configured', session: null }
const activeStatus: PreviewStatus = { kind: 'configured', session: session(1) }
const conflictStatus: PreviewStatus = { kind: 'conflict' }
const rejectedStatus: PreviewStatus = { kind: 'rejected', reason: 'invalidConfiguration' }
const missingRootStatus: PreviewStatus = { kind: 'unavailable', reason: 'projectRoot' }
const missingSessionStatus: PreviewStatus = { kind: 'unavailable', reason: 'session' }
const noneStatus: PreviewStatus = { kind: 'none' }
const transitionStatuses: PreviewStatus[] = [
  loadingStatus, configuredStatus, activeStatus, conflictStatus, rejectedStatus, missingRootStatus, missingSessionStatus, noneStatus,
]

const transitionCases: { event: PreviewStatusEvent; expected: PreviewStatus[] }[] = [
  { event: { kind: 'read', status: { kind: 'loading' } },
    expected: Array.from({ length: transitionStatuses.length }, (): PreviewStatus => ({ kind: 'loading' })) },
  { event: { kind: 'read', status: { kind: 'configured', session: null } },
    expected: Array.from({ length: transitionStatuses.length }, (): PreviewStatus => ({ kind: 'configured', session: null })) },
  { event: { kind: 'read', status: activeStatus },
    expected: Array.from({ length: transitionStatuses.length }, (): PreviewStatus => activeStatus) },
  { event: { kind: 'read', status: conflictStatus },
    expected: Array.from({ length: transitionStatuses.length }, (): PreviewStatus => conflictStatus) },
  { event: { kind: 'read', status: { kind: 'rejected', reason: 'invalidConfiguration' } },
    expected: Array.from({ length: transitionStatuses.length }, (): PreviewStatus => ({ kind: 'rejected', reason: 'invalidConfiguration' })) },
  { event: { kind: 'read', status: { kind: 'unavailable', reason: 'projectRoot' } },
    expected: Array.from({ length: transitionStatuses.length }, (): PreviewStatus => ({ kind: 'unavailable', reason: 'projectRoot' })) },
  { event: { kind: 'read', status: missingSessionStatus },
    expected: Array.from({ length: transitionStatuses.length }, (): PreviewStatus => missingSessionStatus) },
  { event: { kind: 'read', status: { kind: 'none' } },
    expected: Array.from({ length: transitionStatuses.length }, (): PreviewStatus => ({ kind: 'none' })) },
  { event: { kind: 'poll', outcome: { kind: 'session', value: session(1) } },
    expected: [loadingStatus, { kind: 'configured', session: session(1) }, { kind: 'configured', session: session(1) }, conflictStatus,
      rejectedStatus, missingRootStatus, { kind: 'configured', session: session(1) }, noneStatus] },
  { event: { kind: 'poll', outcome: { kind: 'unavailable', reason: 'session' } },
    expected: [loadingStatus, configuredStatus, missingSessionStatus, conflictStatus,
      rejectedStatus, missingRootStatus, missingSessionStatus, noneStatus] },
  { event: { kind: 'poll', outcome: { kind: 'unavailable', reason: 'projectRoot' } },
    expected: [loadingStatus, missingRootStatus, missingRootStatus, conflictStatus,
      rejectedStatus, missingRootStatus, missingSessionStatus, noneStatus] },
  { event: { kind: 'poll', outcome: { kind: 'none' } },
    expected: [loadingStatus, configuredStatus, missingSessionStatus, conflictStatus,
      rejectedStatus, missingRootStatus, missingSessionStatus, noneStatus] },
  { event: { kind: 'poll', outcome: { kind: 'failed' } },
    expected: [loadingStatus, missingSessionStatus, missingSessionStatus, conflictStatus,
      rejectedStatus, missingRootStatus, missingSessionStatus, noneStatus] },
  { event: { kind: 'action', outcome: { kind: 'session', value: session(1) } },
    expected: [loadingStatus, { kind: 'configured', session: session(1) }, { kind: 'configured', session: session(1) }, conflictStatus,
      rejectedStatus, missingRootStatus, missingSessionStatus, noneStatus] },
  { event: { kind: 'action', outcome: { kind: 'rejected', reason: 'exportExists' } },
    expected: [loadingStatus, { kind: 'rejected', reason: 'exportExists' }, { kind: 'rejected', reason: 'exportExists' }, conflictStatus,
      rejectedStatus, missingRootStatus, missingSessionStatus, noneStatus] },
  { event: { kind: 'action', outcome: { kind: 'unavailable', reason: 'configuration' } },
    expected: [loadingStatus, { kind: 'unavailable', reason: 'configuration' }, { kind: 'unavailable', reason: 'configuration' }, conflictStatus,
      rejectedStatus, missingRootStatus, missingSessionStatus, noneStatus] },
]

describe('preview status precedence', () => {
  it('resolves every status and event pair using the precedence table', () => {
    expect(transitionStatuses.length).toBeGreaterThan(0)
    expect(transitionCases.length).toBeGreaterThan(0)
    for (const [index, status] of transitionStatuses.entries()) {
      for (const { event, expected } of transitionCases) {
        expect(expected.length).toBe(transitionStatuses.length)
        expect(transitionPreviewStatus(status, event)).toEqual(expected[index])
      }
    }
  })

})

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: Error) => void
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail })
  return { promise, resolve, reject }
}

function session(generation: number): PreviewSession {
  return { identity, generation, phase: 'running', connection: 'connected', failure: null,
    endpoint: 'http://127.0.0.1:45678',
    stopReason: null, cleanupError: false, logs: [], droppedLogBytes: 0, guestRunning: true, snapshotResidue: false }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  api.nextPreviewWebviewOwner.mockReturnValue(1)
  api.resolvePreviewIdentity.mockResolvedValue({ kind: 'identity', value: identity })
  api.getPreviewConfiguration.mockResolvedValue({ kind: 'settings', value: settings })
  api.readPreviewConfigurationSource.mockResolvedValue({ kind: 'draft', value: { source: 'detected', context: { branchName: null, worktreeIdentity: null }, layers: [], proposal: settings.proposal } })
  api.savePreviewProposal.mockResolvedValue(DIGEST)
  api.approvePreviewConfiguration.mockResolvedValue(undefined)
  api.exportPreviewConfiguration.mockResolvedValue('schema_version: 1\n')
  api.writePreviewConfiguration.mockResolvedValue({ kind: 'exported' })
  api.getPreviewSession.mockResolvedValue({ kind: 'absent' })
  api.startPreview.mockResolvedValue({ kind: 'session', value: session(1) })
  api.stopPreview.mockResolvedValue({ kind: 'session', value: { ...session(1), phase: 'stopped', guestRunning: false } })
})

describe('preview store', () => {
  it('publishes one source absence notice from the mounted preview panel', async () => {
    const path = 'src/Missing.vue'
    const wrapper = mount(GcPreviewPanel, { props: { tabId: TAB, repositoryPath: REPOSITORY,
      pullRequestId: PULL_REQUEST, revision: REVISION, width: PREVIEW_PANEL_DEFAULT_WIDTH_PX,
      selectedPath: path, selectedSourceAbsent: true } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.sourceAbsentAtRevision(path))).toHaveLength(1)
    await wrapper.setProps({ selectedSourceAbsent: false })
    await wrapper.setProps({ selectedSourceAbsent: true })
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.sourceAbsentAtRevision(path))).toHaveLength(1)
    wrapper.unmount()
  })

  it('records a comparison stop failure once in Background jobs and the message centre', () => {
    const store = usePreviewStore()
    const observation = { tabId: TAB, repoPath: REPOSITORY, stale: false, stopError: true, configurationError: null }
    store.inspectComparison(observation)
    store.inspectComparison(observation)
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.stopRequired)).toHaveLength(1)
    expect(useBackgroundTasksStore().failures.filter(item => item.message === PREVIEW_COPY.stopRequired)).toHaveLength(1)
  })

  it('publishes one repository loss message with the full preview consumer mounted', async () => {
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    const wrapper = mount(GcPreviewPanel, { props: { tabId: TAB, repositoryPath: REPOSITORY,
      pullRequestId: PULL_REQUEST, revision: REVISION, width: PREVIEW_PANEL_DEFAULT_WIDTH_PX } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.unavailableReason('repository'))).toHaveLength(1)
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    await usePreviewStore().open(TAB, REPOSITORY, PULL_REQUEST, REVISION, true)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(2)
    wrapper.unmount()
  })
  it('stops a known guest after a repository lookup becomes unavailable', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    await store.refresh(TAB)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    expect(store.records[TAB]?.liveGeneration).toBeNull()
  })

  it('checks the selected checkout before trusting another surviving worktree session', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    const lookups = api.getPreviewSession.mock.calls.length
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    await store.refresh(TAB)
    expect(api.resolvePreviewIdentity).toHaveBeenLastCalledWith(REPOSITORY, PULL_REQUEST, REVISION)
    expect(api.getPreviewSession).toHaveBeenCalledTimes(lookups)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
  })

  it('keeps a vanished checkout unavailable after its guest has stopped', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.liveGeneration).toBeNull()
    const lookups = api.getPreviewSession.mock.calls.length
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: { ...session(1), phase: 'stopped', guestRunning: false } })
    await store.refresh(TAB)
    expect(api.getPreviewSession).toHaveBeenCalledTimes(lookups)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
  })

  it('retains the stop generation when repository loss interrupts teardown', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    await store.refresh(TAB)
    api.stopPreview.mockRejectedValueOnce(new Error('guest stop interrupted'))
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    expect(store.records[TAB]?.liveGeneration).toBe(2)
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenLastCalledWith(identity, 2)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    expect(store.records[TAB]?.liveGeneration).toBeNull()
  })

  it('tears down a start that completes after repository loss', async () => {
    const started = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const pending = store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    await store.refresh(TAB)
    started.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
  })

  it('treats an absent session as known idle while retaining storage failures as unavailable', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'storage' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'absent' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status.kind).toBe('configured')
  })

  it('confirms an idle preview after its opening lookup reports absence', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).not.toHaveBeenCalled()
  })

  it('retains a typed start refusal after confirmed absence', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'absent' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    expect(store.records[TAB]?.status.kind).toBe('unavailable')
    api.getPreviewSession.mockRejectedValueOnce(new Error('session lookup failed'))
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    expect(api.getPreviewSession).toHaveBeenCalledTimes(4)
  })

  it.each(['repository_path_unavailable', 'repository_not_found'] as const)('classifies a start IPC repository loss by %s', async code => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockRejectedValueOnce(new PreviewApiError({
      code, message: 'unrelated diagnostic',
    }))
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
  })

  it.each(['validation', 'credential', 'refused', 'store', 'ipc'] as const)(
    'retains a typed %s start refusal without requiring a guest stop', async code => {
      const store = usePreviewStore()
      await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
      const stopped = { ...session(1), phase: 'stopped' as const, guestRunning: false }
      store.records[TAB]!.status = { kind: 'configured', session: stopped }
      api.startPreview.mockRejectedValueOnce(new PreviewApiError({ code, message: 'start refused' }))
      await store.start(TAB, REPOSITORY)
      expect(store.records[TAB]?.startError?.code).toBe(code)
      expect(store.records[TAB]?.startPendingConfirmation).toBe(false)
      expect(await store.stop(TAB)).toBe(true)
      expect(api.stopPreview).not.toHaveBeenCalled()
    },
  )

  it('recovers and stops an unknown guest after a rejected start', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(false)
  })

  it('classifies an ungranted repository as authorization during open, refresh, and start', async () => {
    const store = usePreviewStore()
    api.resolvePreviewIdentity.mockRejectedValueOnce(new PreviewApiError({
      code: 'repository_not_in_session', message: 'grant denied',
    }))
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.status).toEqual({ kind: 'authorization' })
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION, true)
    api.getPreviewSession.mockRejectedValueOnce(new PreviewApiError({
      code: 'repository_not_in_session', message: 'grant denied',
    }))
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'authorization' })
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION, true)
    api.startPreview.mockRejectedValueOnce(new PreviewApiError({
      code: 'repository_not_in_session', message: 'grant denied',
    }))
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.status).toEqual({ kind: 'authorization' })
  })

  it('does not classify a start failure by its message', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockRejectedValueOnce(new PreviewApiError({
      code: 'ipc', message: 'repository unavailable',
    }))
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    expect(store.records[TAB]?.startError?.code).toBe('ipc')
  })

  it('ignores a session lookup refusal while start returns a running session', async () => {
    const started = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const pending = store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    started.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(store.records[TAB]?.status.kind).toBe('configured')
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: session(1) })
  })

  it('keeps a start refusal after an overlapping failed session lookup', async () => {
    const started = deferred<{ kind: 'unavailable'; value: 'repository' }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const pending = store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    await store.refresh(TAB)
    started.resolve({ kind: 'unavailable', value: 'repository' })
    await pending
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'absent' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
  })

  it('keeps a newer unavailable lookup when an older absent lookup settles last', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const older = deferred<{ kind: 'absent' }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
      .mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    const pending = store.refresh(TAB)
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'storage' })
    older.resolve({ kind: 'absent' })
    await pending
    expect(store.records[TAB]?.sessionLookups).toBe(0)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'storage' })
  })

  it('loads a detected revision draft without starting or approving it', async () => {
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'unavailable', value: 'configuration' })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: { ...settings, localAuthorization: null } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(api.readPreviewConfigurationSource).toHaveBeenCalledWith(REPOSITORY, identity)
    expect(api.savePreviewProposal).toHaveBeenCalledOnce()
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()
    expect(api.startPreview).not.toHaveBeenCalled()
    expect(store.records[TAB]?.source).toBe('detected')
    expect(store.records[TAB]?.status.kind).toBe('configured')
  })

  it('keeps a detected proposal when another writer changes configuration before the initial read', async () => {
    const proposal = { ...settings.proposal, projectRoot: 'web' }
    const intervening = { ...settings.proposal, projectRoot: 'app' }
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'draft', value: {
      source: 'detected', context: { branchName: null, worktreeIdentity: null },
      layers: [{ scope: { kind: 'repository' }, proposal }], proposal,
    } })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'unavailable', value: 'configuration' })
    api.savePreviewProposal.mockResolvedValueOnce(SAVED_DIGEST)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: intervening, proposalSha256: NEXT_DIGEST, localAuthorization: null,
    } })

    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)

    expect(store.records[TAB]?.draftText).toBe(JSON.stringify(proposal, null, 2))
    expect(store.records[TAB]?.settings?.proposal).toEqual(intervening)
    expect(store.records[TAB]?.status).toEqual({ kind: 'conflict' })
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()
  })

  it('keeps the initial proposal when the post-save read belongs to another review', async () => {
    const proposal = { ...settings.proposal, projectRoot: 'web' }
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'draft', value: {
      source: 'detected', context: { branchName: null, worktreeIdentity: null },
      layers: [{ scope: { kind: 'repository' }, proposal }], proposal,
    } })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'unavailable', value: 'configuration' })
    api.savePreviewProposal.mockResolvedValueOnce(SAVED_DIGEST)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, identity: { ...identity, revision: NEXT_REVISION }, proposal,
      proposalSha256: SAVED_DIGEST, localAuthorization: null,
    } })

    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)

    expect(store.records[TAB]?.draftText).toBe(JSON.stringify(proposal, null, 2))
    expect(store.records[TAB]?.status).toEqual({ kind: 'conflict' })
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()
  })

  it('rejects a post-save read for a different review even when the digest matches', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const proposal = { ...settings.proposal, projectRoot: 'web' }
    store.editDraft(TAB, JSON.stringify(proposal))
    api.savePreviewProposal.mockResolvedValueOnce(SAVED_DIGEST)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, identity: { ...identity, revision: NEXT_REVISION }, proposal,
      proposalSha256: SAVED_DIGEST, localAuthorization: null,
    } })

    await store.saveDetectedDraft(TAB)

    expect(store.records[TAB]?.status).toEqual({ kind: 'conflict' })
    expect(store.records[TAB]?.draftText).toBe(JSON.stringify(proposal))
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()
  })

  it('shows a malformed checked-in file as a rejection', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'rejected', value: 'invalidConfiguration' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.status).toEqual({ kind: 'rejected', reason: 'invalidConfiguration' })
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
  })

  it('keeps a malformed checked-in file rejection after session polling fails', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'rejected', value: 'invalidConfiguration' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.getPreviewSession.mockRejectedValueOnce(new Error('session unavailable'))
    await store.refresh(TAB)
    expect(api.getPreviewSession).toHaveBeenCalledWith(identity)
    expect(store.records[TAB]?.status).toEqual({ kind: 'rejected', reason: 'invalidConfiguration' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'rejected', reason: 'invalidConfiguration' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'absent' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'rejected', reason: 'invalidConfiguration' })
  })

  it('shows a missing project root as unavailable', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'unavailable', value: 'projectRoot' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'projectRoot' })
    expect(api.getPreviewConfiguration).not.toHaveBeenCalled()
  })

  it('keeps a missing project root unavailable through an empty poll and loads after retry', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'unavailable', value: 'projectRoot' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.identity).toEqual(identity)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'projectRoot' })

    await store.refresh(TAB)
    expect(api.getPreviewSession).toHaveBeenCalledWith(identity)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'projectRoot' })
    expect(store.records[TAB]?.settings).toBeNull()

    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION, true)
    expect(api.readPreviewConfigurationSource).toHaveBeenCalledTimes(2)
    expect(store.records[TAB]?.source).toBe('detected')
    expect(store.records[TAB]?.settings?.identity).toEqual(identity)
    expect(store.records[TAB]?.status.kind).toBe('configured')
  })

  it('keeps a missing project root unavailable when session polling fails or finds a session', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'unavailable', value: 'projectRoot' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.getPreviewSession.mockRejectedValueOnce(new Error('session unavailable'))
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'projectRoot' })

    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'projectRoot' })
  })

  it('rejects an empty detection result without saving a proposal', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'rejected', value: 'noProjectDetected' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.status).toEqual({ kind: 'rejected', reason: 'noProjectDetected' })
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
  })

  it('saves a local edit and approves the stored digest only on reviewer action', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.editDraft(TAB, JSON.stringify({ ...settings.proposal, projectRoot: 'web' }))
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: { ...settings.proposal, projectRoot: 'web' }, localAuthorization: null,
    } })
    await store.saveDetectedDraft(TAB)
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal: { ...settings.proposal, projectRoot: 'web' } }],
      { branchName: null, worktreeIdentity: null }, DIGEST)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).toHaveBeenCalledWith(identity, DIGEST)
  })

  it('keeps the reviewed proposal and blocks approval when the stored proposal changed before the click', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.approvePreviewConfiguration.mockRejectedValueOnce({ ipcError: { code: 'preview_proposal_stale' } })

    await store.approve(TAB)

    expect(api.approvePreviewConfiguration).toHaveBeenCalledWith(identity, DIGEST)
    expect(store.records[TAB]?.settings?.proposalSha256).toBe(DIGEST)
    expect(store.records[TAB]?.status).toEqual({ kind: 'conflict' })
    expect(store.records[TAB]?.error).toBeNull()
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).toHaveBeenCalledOnce()
  })

  it('publishes one approval failure from the store action', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.approvePreviewConfiguration.mockRejectedValueOnce(new Error('approval unavailable'))
    await store.approve(TAB)
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.approvalFailed)).toHaveLength(1)
  })

  it('keeps the editor draft and blocks approval when another writer saves before the post-save read', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const proposal = { ...settings.proposal, projectRoot: 'web' }
    const intervening = { ...settings.proposal, projectRoot: 'app' }
    store.editDraft(TAB, JSON.stringify(proposal))
    api.savePreviewProposal.mockResolvedValueOnce(SAVED_DIGEST)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: intervening, proposalSha256: NEXT_DIGEST, localAuthorization: null,
    } })

    await store.saveDetectedDraft(TAB)

    expect(store.records[TAB]?.draftText).toBe(JSON.stringify(proposal))
    expect(store.records[TAB]?.settings?.proposal).toEqual(intervening)
    expect(store.records[TAB]?.draftRevision).toBeGreaterThan(store.records[TAB]!.savedDraftRevision)
    expect(store.records[TAB]?.status).toEqual({ kind: 'conflict' })
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()

    api.savePreviewProposal.mockResolvedValueOnce(SAVED_DIGEST)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal, proposalSha256: SAVED_DIGEST, localAuthorization: null,
    } })
    await store.saveDetectedDraft(TAB)
    expect(api.savePreviewProposal).toHaveBeenLastCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }],
      { branchName: null, worktreeIdentity: null }, NEXT_DIGEST)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    expect(store.records[TAB]?.draftRevision).toBe(store.records[TAB]?.savedDraftRevision)
  })

  it('blocks approval while a save of unchanged draft text is pending', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const pendingSave = deferred<string>()
    api.savePreviewProposal.mockReturnValueOnce(pendingSave.promise)
    const saving = store.saveDetectedDraft(TAB)

    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()

    pendingSave.resolve(DIGEST)
    await saving
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
  })

  it('preserves an edit made while a detected draft save is pending and blocks approval until saved', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const savedProposal = { ...settings.proposal, projectRoot: 'web' }
    const newerProposal = { ...settings.proposal, projectRoot: 'app' }
    store.editDraft(TAB, JSON.stringify(savedProposal))
    const pendingSave = deferred<string>()
    api.savePreviewProposal.mockReturnValueOnce(pendingSave.promise)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: savedProposal, localAuthorization: null,
    } })

    const saving = store.saveDetectedDraft(TAB)
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal: savedProposal }],
      { branchName: null, worktreeIdentity: null }, DIGEST)
    store.editDraft(TAB, JSON.stringify(newerProposal))
    pendingSave.resolve(DIGEST)
    await saving

    expect(store.records[TAB]?.draftText).toBe(JSON.stringify(newerProposal))
    expect(store.records[TAB]?.settings?.proposal).toEqual(savedProposal)
    expect(store.records[TAB]?.draftRevision).toBeGreaterThan(store.records[TAB]!.savedDraftRevision)
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()

    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: newerProposal, localAuthorization: null,
    } })
    await store.saveDetectedDraft(TAB)
    expect(store.records[TAB]?.draftRevision).toBe(store.records[TAB]?.savedDraftRevision)
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).toHaveBeenCalledOnce()
  })

  it('keeps newer settings when an older overlapping save read completes later', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const oldProposal = { ...settings.proposal, projectRoot: 'web' }
    const newProposal = { ...settings.proposal, projectRoot: 'app' }
    const oldRead = deferred<{ kind: 'settings'; value: PreviewSettings }>()
    const initialReads = api.getPreviewConfiguration.mock.calls.length
    api.getPreviewConfiguration.mockReturnValueOnce(oldRead.promise)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: newProposal, localAuthorization: null,
    } })

    store.editDraft(TAB, JSON.stringify(oldProposal))
    const oldSave = store.saveDetectedDraft(TAB)
    await vi.waitFor(() => expect(api.getPreviewConfiguration).toHaveBeenCalledTimes(initialReads + 1))
    store.editDraft(TAB, JSON.stringify(newProposal))
    const newSave = store.saveDetectedDraft(TAB)
    await newSave
    expect(store.records[TAB]?.savingDraft).toBe(false)
    oldRead.resolve({ kind: 'settings', value: { ...settings, proposal: oldProposal, localAuthorization: null } })
    await oldSave

    expect(store.records[TAB]?.settings?.proposal).toEqual(newProposal)
    expect(store.records[TAB]?.draftText).toBe(JSON.stringify(newProposal, null, 2))
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    expect(store.records[TAB]?.error).toBeNull()
    expect(store.records[TAB]?.savingDraft).toBe(false)
  })

  it('ignores an older overlapping save read failure after a newer save', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const oldProposal = { ...settings.proposal, projectRoot: 'web' }
    const newProposal = { ...settings.proposal, projectRoot: 'app' }
    const oldRead = deferred<{ kind: 'settings'; value: PreviewSettings }>()
    const initialReads = api.getPreviewConfiguration.mock.calls.length
    api.getPreviewConfiguration.mockReturnValueOnce(oldRead.promise)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: newProposal, localAuthorization: null,
    } })

    store.editDraft(TAB, JSON.stringify(oldProposal))
    const oldSave = store.saveDetectedDraft(TAB)
    await vi.waitFor(() => expect(api.getPreviewConfiguration).toHaveBeenCalledTimes(initialReads + 1))
    store.editDraft(TAB, JSON.stringify(newProposal))
    await store.saveDetectedDraft(TAB)
    oldRead.reject(new Error('old configuration read failed'))
    await oldSave

    expect(store.records[TAB]?.settings?.proposal).toEqual(newProposal)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    expect(store.records[TAB]?.error).toBeNull()
    expect(store.records[TAB]?.savingDraft).toBe(false)
  })

  it('skips an older overlapping save before reading its configuration', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const oldProposal = { ...settings.proposal, projectRoot: 'web' }
    const newProposal = { ...settings.proposal, projectRoot: 'app' }
    const oldWrite = deferred<string>()
    const initialReads = api.getPreviewConfiguration.mock.calls.length
    api.savePreviewProposal.mockReturnValueOnce(oldWrite.promise)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: newProposal, localAuthorization: null,
    } })

    store.editDraft(TAB, JSON.stringify(oldProposal))
    const oldSave = store.saveDetectedDraft(TAB)
    store.editDraft(TAB, JSON.stringify(newProposal))
    await store.saveDetectedDraft(TAB)
    oldWrite.resolve(DIGEST)
    await oldSave

    expect(api.getPreviewConfiguration).toHaveBeenCalledTimes(initialReads + 1)
    expect(store.records[TAB]?.settings?.proposal).toEqual(newProposal)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    expect(store.records[TAB]?.error).toBeNull()
  })

  it('keeps a draft unsaved when edits return to the saved text during an in-flight save', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const proposal = { ...settings.proposal, projectRoot: 'web' }
    const draftText = JSON.stringify(proposal, null, 2)
    store.editDraft(TAB, draftText)
    const pendingSave = deferred<string>()
    api.savePreviewProposal.mockReturnValueOnce(pendingSave.promise)
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal, localAuthorization: null,
    } })

    const saving = store.saveDetectedDraft(TAB)
    store.editDraft(TAB, JSON.stringify({ ...settings.proposal, projectRoot: 'app' }))
    store.editDraft(TAB, draftText)
    pendingSave.resolve(DIGEST)
    await saving

    expect(store.records[TAB]?.draftText).toBe(draftText)
    expect(store.records[TAB]?.draftRevision).toBeGreaterThan(store.records[TAB]!.savedDraftRevision)
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()
  })

  it('refreshes the expected digest after a superseded draft write without approving it', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const draft = { ...settings.proposal, projectRoot: 'web' }
    const intervening = { ...settings.proposal, projectRoot: 'app' }
    store.records[TAB]!.error = 'previous error'
    store.editDraft(TAB, JSON.stringify(draft))
    api.savePreviewProposal.mockRejectedValueOnce({ ipcError: { code: 'preview_draft_stale' } })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: intervening, proposalSha256: NEXT_DIGEST, localAuthorization: null,
    } })

    await store.saveDetectedDraft(TAB)
    expect(store.records[TAB]?.settings?.proposal).toEqual(intervening)
    expect(store.records[TAB]?.draftText).toBe(JSON.stringify(draft))
    expect(store.records[TAB]?.error).toBeNull()
    expect(store.records[TAB]?.status.kind).toBe('configured')
    expect(store.records[TAB]?.draftRevision).toBeGreaterThan(store.records[TAB]!.savedDraftRevision)
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()

    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: draft, localAuthorization: null,
    } })
    await store.saveDetectedDraft(TAB)
    expect(api.savePreviewProposal).toHaveBeenLastCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal: draft }],
      { branchName: null, worktreeIdentity: null }, NEXT_DIGEST)
  })

  it('accepts a corrected detected draft after local validation rejects it', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.editDraft(TAB, '{')
    await store.saveDetectedDraft(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'rejected', reason: 'invalidConfiguration' })
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.invalidDraft)).toHaveLength(1)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()

    store.editDraft(TAB, JSON.stringify(settings.proposal))
    await store.saveDetectedDraft(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    expect(api.savePreviewProposal).toHaveBeenCalledOnce()
  })

  it('exports a detected draft into a new repository configuration file', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(await store.exportDraft(TAB, REPOSITORY)).toBe('schema_version: 1\n')
    expect(api.writePreviewConfiguration).toHaveBeenCalledWith(REPOSITORY, settings.proposal)
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()
  })

  it('reports an existing configuration file without replacing it', async () => {
    api.writePreviewConfiguration.mockResolvedValueOnce({ kind: 'rejected', value: 'exportExists' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(await store.exportDraft(TAB, REPOSITORY)).toBeNull()
    expect(store.records[TAB]?.status).toEqual({ kind: 'rejected', reason: 'exportExists' })
  })

  it('requires fresh approval when the review head changes', async () => {
    const nextIdentity = { ...identity, revision: NEXT_REVISION }
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'identity', value: nextIdentity })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'unavailable', value: 'configuration' })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, identity: nextIdentity, localAuthorization: null,
    } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
    expect(store.records[TAB]?.settings?.localAuthorization).toBeNull()
    await store.start(TAB, REPOSITORY)
    expect(api.startPreview).not.toHaveBeenCalled()
  })

  it('drops an absent lookup started before a typed start refusal and stops the recovered guest', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const older = deferred<{ kind: 'absent' }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
    const pending = store.refresh(TAB)
    api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'session' })
    await store.start(TAB, REPOSITORY)
    older.resolve({ kind: 'absent' })
    await pending
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'session' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('drops an absent lookup started before a rejected start and stops the recovered guest', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const older = deferred<{ kind: 'absent' }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
    const pending = store.refresh(TAB)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    older.resolve({ kind: 'absent' })
    await pending
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'session' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('keeps the opening lookup from clearing an unconfirmed rejected start', async () => {
    const opening = deferred<{ kind: 'absent' }>()
    api.getPreviewSession.mockReturnValueOnce(opening.promise)
    const store = usePreviewStore()
    const pendingOpen = store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    await vi.waitFor(() => expect(api.getPreviewSession).toHaveBeenCalledTimes(1))
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    opening.resolve({ kind: 'absent' })
    await pendingOpen
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'session' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('closes after fresh absence confirmation while an older opening lookup is pending', async () => {
    const opening = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(opening.promise)
    const store = usePreviewStore()
    const pendingOpen = store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    await vi.waitFor(() => expect(api.getPreviewSession).toHaveBeenCalledTimes(1))
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'absent' })
    expect(await store.stop(TAB)).toBe(true)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(false)
    expect(api.getPreviewSession).toHaveBeenCalledTimes(2)
    opening.resolve({ kind: 'session', value: session(1) })
    await pendingOpen
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
  })

  it('drops an absent lookup started before a mismatched start response', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const older = deferred<{ kind: 'absent' }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
    const pending = store.refresh(TAB)
    api.startPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), identity: { ...identity, revision: NEXT_REVISION },
    } })
    await store.start(TAB, REPOSITORY)
    older.resolve({ kind: 'absent' })
    await pending
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'session' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
  })

  it('drops a session lookup started before a rejected start and stops the newer guest', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const older = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
    const pending = store.refresh(TAB)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    older.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'session' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
    expect(api.stopPreview.mock.calls.length).toBeGreaterThan(0)
    expect(api.stopPreview).not.toHaveBeenCalledWith(identity, 1)
  })

  it('drops an older session lookup that settles while a newer start is pending', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const older = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
    const pendingLookup = store.refresh(TAB)
    const started = deferred<{ kind: 'unavailable'; value: 'session' }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const pendingStart = store.start(TAB, REPOSITORY)
    older.resolve({ kind: 'session', value: session(1) })
    await pendingLookup
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: null })
    started.resolve({ kind: 'unavailable', value: 'session' })
    await pendingStart
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
  })

  it('rechecks a stopped prior generation after a lookup settles during an uncertain start', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: { ...session(1), phase: 'stopped', guestRunning: false } }
    const started = deferred<{ kind: 'unavailable'; value: 'session' }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const pendingStart = store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopped', guestRunning: false,
    } })
    await store.refresh(TAB)
    started.resolve({ kind: 'unavailable', value: 'session' })
    await pendingStart
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.getPreviewSession).toHaveBeenCalledTimes(3)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
    expect(api.stopPreview).not.toHaveBeenCalledWith(identity, 1)
  })

  it('keeps an uncertain start retryable while lookups still report its stopped predecessor', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: { ...session(1), phase: 'stopped', guestRunning: false } }
    const started = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const pendingStart = store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopped', guestRunning: false,
    } })
    await store.refresh(TAB)
    started.reject(new Error('start response lost'))
    await pendingStart
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(api.stopPreview).not.toHaveBeenCalled()
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopped', guestRunning: false,
    } })
    await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
    expect(store.records[TAB]?.revision).toBe(REVISION)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
  })

  it('drops an unavailable lookup started before a rejected start', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const older = deferred<{ kind: 'unavailable'; value: 'storage' }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
    const pending = store.refresh(TAB)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    older.resolve({ kind: 'unavailable', value: 'storage' })
    await pending
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'session' })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('loads configuration without executing until the reviewer starts preview', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.settings?.identity).toEqual(identity)
    expect(api.startPreview).not.toHaveBeenCalled()
    await store.start(TAB, REPOSITORY)
    expect(api.startPreview).toHaveBeenCalledWith({ repositoryPath: REPOSITORY, identity })
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: session(1) })
  })

  it('tracks the Before session lookup until its running guest is known', async () => {
    const lookup = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(lookup.promise)
    const store = usePreviewStore()
    const pending = store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    await vi.waitFor(() => expect(api.getPreviewSession).toHaveBeenCalledTimes(1))
    expect(store.records[TAB]?.settings?.identity).toEqual(identity)
    expect(store.records[TAB]?.status.kind).toBe('configured')
    expect(store.records[TAB]?.sessionLookups).toBe(1)
    lookup.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(store.records[TAB]?.sessionLookups).toBe(0)
    expect(store.records[TAB]?.status).toMatchObject({ kind: 'configured', session: { guestRunning: true } })
  })

  it('keeps Before pending until every overlapping session lookup settles', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const first = deferred<{ kind: 'unavailable'; value: 'session' }>()
    const second = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const firstPending = store.refresh(TAB)
    const secondPending = store.refresh(TAB)
    expect(store.records[TAB]?.sessionLookups).toBe(2)
    first.resolve({ kind: 'unavailable', value: 'session' })
    await firstPending
    expect(store.records[TAB]?.sessionLookups).toBe(1)
    second.resolve({ kind: 'session', value: session(1) })
    await secondPending
    expect(store.records[TAB]?.sessionLookups).toBe(0)
    expect(store.records[TAB]?.status).toMatchObject({ kind: 'configured', session: { guestRunning: true } })
  })

  it('reports a missing repository as unavailable without an IPC request', async () => {
    const store = usePreviewStore()
    await store.open(TAB, null, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    expect(api.resolvePreviewIdentity).not.toHaveBeenCalled()
  })

  it('reports an identity lookup failure as repository unavailable', async () => {
    api.resolvePreviewIdentity.mockRejectedValueOnce(new Error('repository unavailable'))
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'repository' })
    expect(api.readPreviewConfigurationSource).not.toHaveBeenCalled()
  })

  it('drops a late identity response after the review revision changes', async () => {
    const first = deferred<{ kind: 'identity'; value: PreviewIdentity }>()
    api.resolvePreviewIdentity.mockReturnValueOnce(first.promise)
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'identity', value: { ...identity, revision: NEXT_REVISION } })
    const store = usePreviewStore()
    const pending = store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
    first.resolve({ kind: 'identity', value: identity })
    await pending
    expect(store.records[TAB]?.identity?.revision).toBe(NEXT_REVISION)
    expect(api.getPreviewConfiguration).toHaveBeenCalledTimes(1)
  })

  it('drops a late running response after the session stops', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: session(1) }
    const late = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(late.promise)
    const pending = store.refresh(TAB)
    store.records[TAB]!.status = { kind: 'configured', session: { ...session(1), phase: 'stopped' } }
    late.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: { ...session(1), phase: 'stopped' } })
  })

  it('adopts a newer session generation for the same repository, PR, and revision', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: session(1) }
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: session(2) })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: session(2) })
  })

  it('drops a session from another review revision', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: session(1) }
    api.getPreviewSession.mockResolvedValueOnce({
      kind: 'session', value: { ...session(2), identity: { ...identity, revision: NEXT_REVISION } },
    })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'configured', session: session(1) })
  })

  it('cancels a start after its session id becomes available', async () => {
    const started = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const pending = store.start(TAB, REPOSITORY)
    expect(await store.stop(TAB)).toBe(false)
    started.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('confirms a stopped guest before allowing approval changes', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: session(1) }
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(store.records[TAB]?.status).toMatchObject({ kind: 'configured', session: { phase: 'stopped' } })
  })

  it('rejects a stop that leaves the guest running', async () => {
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'failed', guestRunning: true, snapshotResidue: true,
    } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: session(1) }
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.status).toMatchObject({ kind: 'configured', session: { guestRunning: true } })
  })

  it('rejects a nonterminal stop result', async () => {
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopping', guestRunning: false,
    } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: session(1) }
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.status).toMatchObject({ kind: 'configured', session: { phase: 'stopping' } })
  })

  it('requires an explicit guest stop confirmation', async () => {
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopped', guestRunning: null,
    } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: session(1) }
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.status).toMatchObject({ kind: 'configured', session: { phase: 'stopped' } })
  })

  it('preserves a typed unavailable stop result', async () => {
    api.stopPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'workspace' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.status = { kind: 'configured', session: session(1) }
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.status.kind).toBe('unavailable')
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'workspace' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.status).toEqual({ kind: 'unavailable', reason: 'workspace' })
  })
})
