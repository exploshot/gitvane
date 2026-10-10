import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { usePreviewStore } from '@/stores/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { IpcApiError } from '@/api/ipcResult'
import type { IpcError, PreviewIdentity, PreviewSession, PreviewSettings, PreviewUnavailable } from '@/types/generated/bindings'

const api = vi.hoisted(() => ({
  resolvePreviewIdentity: vi.fn(),
  getPreviewConfiguration: vi.fn(),
  getPreviewSession: vi.fn(),
  startPreview: vi.fn(),
  stopPreview: vi.fn(),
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
const settings = { identity, proposal: { image: 'sha256:fixture' }, localAuthorization: { proposalSha256: 'digest' } } as PreviewSettings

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
  api.resolvePreviewIdentity.mockResolvedValue({ kind: 'identity', value: identity })
  api.getPreviewConfiguration.mockResolvedValue({ kind: 'settings', value: settings })
  api.getPreviewSession.mockResolvedValue({ kind: 'absent' })
  api.startPreview.mockResolvedValue({ kind: 'session', value: session(1) })
  api.stopPreview.mockResolvedValue({ kind: 'session', value: { ...session(1), phase: 'stopped', guestRunning: false } })
})

describe('preview store', () => {
  it('classifies repository loss during identity, configuration, and session loading', async () => {
    const methods = ['resolvePreviewIdentity', 'getPreviewConfiguration', 'getPreviewSession'] as const
    for (const method of methods) {
      const store = usePreviewStore()
      const tab = `${TAB}:${method}`
      api[method].mockRejectedValueOnce(new IpcApiError({ code: 'repository_not_in_session', message: 'Grant lost' }))
      await store.open(tab, REPOSITORY, PULL_REQUEST, REVISION)
      expect(store.records[tab]?.unavailable).toBe('repository')
      expect(store.records[tab]?.error).toBeNull()
    }
  })

  it('preserves repository guidance across a later unrelated session failure', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.getPreviewSession.mockRejectedValueOnce(new IpcApiError({ code: 'repository_not_in_session', message: 'Grant lost' }))
    await store.refresh(TAB)
    api.getPreviewSession.mockRejectedValueOnce(new Error('Transport failed'))
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBe('repository')
    expect(store.records[TAB]?.error).toBeNull()
  })

  it('treats an absent session as known idle while retaining storage failures as unavailable', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.session).toBeNull()
    expect(store.records[TAB]?.unavailable).toBeNull()
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.session).toBeNull()
    expect(store.records[TAB]?.unavailable).toBe('storage')
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'absent' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBeNull()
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
    expect(store.records[TAB]?.unavailable).toBe('repository')
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'absent' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBe('repository')
    expect(store.records[TAB]?.startPendingConfirmation).toBe(false)
    api.getPreviewSession.mockRejectedValueOnce(new Error('session lookup failed'))
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBe('repository')
    expect(api.getPreviewSession).toHaveBeenCalledTimes(3)
  })

  it('closes a stopped predecessor after a definitive repository refusal without a new generation', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = { ...session(1), phase: 'stopped', guestRunning: false }
    api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(false)
    expect(store.records[TAB]?.startBaselineGeneration).toBeNull()
    expect(store.records[TAB]?.unavailable).toBe('repository')
    expect(await store.stop(TAB)).toBe(true)
    expect(api.getPreviewSession).toHaveBeenCalledTimes(1)
    expect(api.stopPreview).not.toHaveBeenCalled()
    const nextIdentity = { ...identity, revision: NEXT_REVISION }
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'identity', value: nextIdentity })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: { ...settings, identity: nextIdentity } })
    await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
    expect(store.records[TAB]?.revision).toBe(NEXT_REVISION)
    expect(store.records[TAB]?.identity).toEqual(nextIdentity)
  })

  it.each(['pullRequest', 'configuration', 'authorization'] satisfies PreviewUnavailable[])(
    'closes a stopped predecessor after a definitive %s start refusal', async refusal => {
      const store = usePreviewStore()
      await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
      store.records[TAB]!.session = { ...session(1), phase: 'stopped', guestRunning: false }
      api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: refusal })
      await store.start(TAB, REPOSITORY)
      expect(store.records[TAB]?.unavailable).toBe(refusal)
      expect(store.records[TAB]?.startPendingConfirmation).toBe(false)
      expect(store.records[TAB]?.startBaselineGeneration).toBeNull()
      expect(await store.stop(TAB)).toBe(true)
      expect(api.getPreviewSession).toHaveBeenCalledTimes(1)
      expect(api.stopPreview).not.toHaveBeenCalled()
      const nextIdentity = { ...identity, revision: NEXT_REVISION }
      api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'identity', value: nextIdentity })
      api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: { ...settings, identity: nextIdentity } })
      await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
      expect(store.records[TAB]?.identity).toEqual(nextIdentity)
    },
  )

  const typedStartRefusals: Array<{ code: IpcError['code']; repositoryUnavailable: boolean }> = [
    { code: 'validation', repositoryUnavailable: false },
    { code: 'credential', repositoryUnavailable: false },
    { code: 'refused', repositoryUnavailable: false },
    { code: 'store', repositoryUnavailable: false },
    { code: 'ipc', repositoryUnavailable: false },
    { code: 'repository_not_found', repositoryUnavailable: true },
    { code: 'repository_path_unavailable', repositoryUnavailable: true },
    { code: 'repository_not_in_session', repositoryUnavailable: true },
  ]

  it.each(typedStartRefusals)(
    'closes a stopped predecessor after a typed $code start error', async ({ code, repositoryUnavailable }) => {
      const store = usePreviewStore()
      await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
      store.records[TAB]!.session = { ...session(1), phase: 'stopped', guestRunning: false }
      const error: IpcError = { code, message: `start refused: ${code}` }
      api.startPreview.mockRejectedValueOnce(new IpcApiError(error))
      await store.start(TAB, REPOSITORY)
      expect(store.records[TAB]?.startError).toEqual(error)
      expect(store.records[TAB]?.startPendingConfirmation).toBe(false)
      expect(store.records[TAB]?.startBaselineGeneration).toBeNull()
      expect(store.records[TAB]?.unavailable).toBe(repositoryUnavailable ? 'repository' : null)
      expect(store.records[TAB]?.error).toBe(repositoryUnavailable ? null : error.message)
      expect(await store.stop(TAB)).toBe(true)
      expect(api.getPreviewSession).toHaveBeenCalledTimes(1)
      expect(api.stopPreview).not.toHaveBeenCalled()
      const nextIdentity = { ...identity, revision: NEXT_REVISION }
      api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'identity', value: nextIdentity })
      api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: { ...settings, identity: nextIdentity } })
      await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
      expect(store.records[TAB]?.identity).toEqual(nextIdentity)
    },
  )

  it('drops a session refusal observed while a typed start refusal is pending', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const started = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const pendingStart = store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBeNull()
    const error: IpcError = { code: 'validation', message: 'invalid preview request' }
    started.reject(new IpcApiError(error))
    await pendingStart
    expect(store.records[TAB]?.startError).toEqual(error)
    expect(store.records[TAB]?.unavailable).toBeNull()
    expect(store.records[TAB]?.error).toBe(error.message)
  })

  it('drops an older absent lookup after a typed start refusal completes', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const stopped = { ...session(1), phase: 'stopped' as const, guestRunning: false }
    store.records[TAB]!.session = stopped
    const older = deferred<{ kind: 'absent' }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
    const pendingLookup = store.refresh(TAB)
    const error: IpcError = { code: 'validation', message: 'invalid preview request' }
    api.startPreview.mockRejectedValueOnce(new IpcApiError(error))
    await store.start(TAB, REPOSITORY)
    older.resolve({ kind: 'absent' })
    await pendingLookup
    expect(store.records[TAB]?.startError).toEqual(error)
    expect(store.records[TAB]?.session).toEqual(stopped)
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).not.toHaveBeenCalled()
  })

  it('retains a typed refusal for its stopped predecessor and clears it for a later generation', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const stopped = { ...session(1), phase: 'stopped' as const, guestRunning: false }
    store.records[TAB]!.session = stopped
    const error: IpcError = { code: 'credential', message: 'preview authorization refused' }
    api.startPreview.mockRejectedValueOnce(new IpcApiError(error))
    await store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: stopped })
    await store.refresh(TAB)
    expect(store.records[TAB]?.startError).toEqual(error)
    expect(store.records[TAB]?.error).toBe(error.message)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.startError).toBeNull()
    expect(store.records[TAB]?.error).toBeNull()
    expect(store.records[TAB]?.session?.generation).toBe(2)
  })

  it.each(['revision', 'session', 'workspace', 'guest', 'storage'] satisfies PreviewUnavailable[])(
    'requires a newer lookup after an ambiguous %s start outcome', async refusal => {
      const store = usePreviewStore()
      await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
      store.records[TAB]!.session = { ...session(1), phase: 'stopped', guestRunning: false }
      api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: refusal })
      await store.start(TAB, REPOSITORY)
      expect(store.records[TAB]?.unavailable).toBe(refusal)
      expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
      api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
      api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
        ...session(2), phase: 'stopped', guestRunning: false,
      } })
      expect(await store.stop(TAB)).toBe(true)
      expect(api.getPreviewSession).toHaveBeenCalledTimes(2)
      expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
    },
  )

  it('keeps a workspace start refusal retryable until a newer guest stops', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = { ...session(1), phase: 'stopped', guestRunning: false }
    api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'workspace' })
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(store.records[TAB]?.unavailable).toBe('workspace')
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
  })

  it('stops a guest left starting after a post-launch session update failure', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = { ...session(1), phase: 'stopped', guestRunning: false }
    api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'session' })
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'starting', guestRunning: true,
    } })
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(2), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.getPreviewSession).toHaveBeenCalledTimes(2)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 2)
    expect(store.records[TAB]?.session?.phase).toBe('stopped')
    expect(store.records[TAB]?.stopPendingConfirmation).toBe(false)
  })

  it('stops a live guest returned by a lookup after a typed start refusal', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'session' })
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('keeps a typed start refusal while a later session lookup is unavailable', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'workspace' })
    await store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.unavailable).toBe('workspace')
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
  })

  it('keeps a typed start refusal when the confirming lookup rejects', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'workspace' })
    await store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockRejectedValueOnce(new Error('lookup failed'))
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.unavailable).toBe('workspace')
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
  })

  it('rechecks the expected identity after a mismatched start response', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), identity: { ...identity, revision: NEXT_REVISION },
    } })
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('drops a session lookup refusal while start is pending and accepts the running result', async () => {
    const started = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const pending = store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBeNull()
    started.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(store.records[TAB]?.unavailable).toBeNull()
    expect(store.records[TAB]?.session?.generation).toBe(1)
  })

  it('keeps a newer unavailable lookup when an older absent lookup settles last', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const older = deferred<{ kind: 'absent' }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
      .mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    const pending = store.refresh(TAB)
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBe('storage')
    older.resolve({ kind: 'absent' })
    await pending
    expect(store.records[TAB]?.sessionLookups).toBe(0)
    expect(store.records[TAB]?.unavailable).toBe('storage')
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
    expect(store.records[TAB]?.unavailable).toBe('session')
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
    expect(store.records[TAB]?.unavailable).toBe('session')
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
    expect(store.records[TAB]?.unavailable).toBe('session')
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
    expect(store.records[TAB]?.session).toBeNull()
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
    expect(store.records[TAB]?.unavailable).toBe('session')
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
    expect(store.records[TAB]?.session).toBeNull()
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
    expect(store.records[TAB]?.session).toBeNull()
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
    store.records[TAB]!.session = { ...session(1), phase: 'stopped', guestRunning: false }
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
    store.records[TAB]!.session = { ...session(1), phase: 'stopped', guestRunning: false }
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
    expect(store.records[TAB]?.unavailable).toBe('session')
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
    expect(store.records[TAB]?.session?.generation).toBe(1)
  })

  it('tracks the Before session lookup until its running guest is known', async () => {
    const lookup = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(lookup.promise)
    const store = usePreviewStore()
    const pending = store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    await vi.waitFor(() => expect(api.getPreviewSession).toHaveBeenCalledTimes(1))
    expect(store.records[TAB]?.settings?.identity).toEqual(identity)
    expect(store.records[TAB]?.loading).toBe(true)
    expect(store.records[TAB]?.sessionLookups).toBe(1)
    lookup.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(store.records[TAB]?.sessionLookups).toBe(0)
    expect(store.records[TAB]?.session?.guestRunning).toBe(true)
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
    expect(store.records[TAB]?.session?.guestRunning).toBe(true)
  })

  it('reports a missing repository as unavailable without an IPC request', async () => {
    const store = usePreviewStore()
    await store.open(TAB, null, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.unavailable).toBe('repository')
    expect(api.resolvePreviewIdentity).not.toHaveBeenCalled()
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
    store.records[TAB]!.session = session(1)
    const late = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(late.promise)
    const pending = store.refresh(TAB)
    store.records[TAB]!.session = { ...session(1), phase: 'stopped' }
    late.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(store.records[TAB]?.session?.phase).toBe('stopped')
    expect(store.records[TAB]?.session?.generation).toBe(1)
  })

  it('adopts a newer session generation for the same repository, PR, and revision', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(2) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.session?.generation).toBe(2)
    expect(store.records[TAB]?.unavailable).toBeNull()
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.session?.generation).toBe(2)
  })

  it('drops a session from another review revision', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    api.getPreviewSession.mockResolvedValueOnce({
      kind: 'session', value: { ...session(2), identity: { ...identity, revision: NEXT_REVISION } },
    })
    await store.refresh(TAB)
    expect(store.records[TAB]?.session?.generation).toBe(1)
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
    store.records[TAB]!.session = session(1)
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(store.records[TAB]?.session?.phase).toBe('stopped')
  })

  it('rejects a stop that leaves the guest running', async () => {
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'failed', guestRunning: true, snapshotResidue: true,
    } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.session?.guestRunning).toBe(true)
  })

  it('rejects a nonterminal stop result', async () => {
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopping', guestRunning: false,
    } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.session?.phase).toBe('stopping')
  })

  it('requires an explicit guest stop confirmation', async () => {
    api.stopPreview.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopped', guestRunning: null,
    } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.session?.phase).toBe('stopped')
  })

  it('preserves a typed unavailable stop result', async () => {
    api.stopPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'workspace' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.session?.generation).toBe(1)
    expect(store.records[TAB]?.unavailable).toBe('workspace')
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBe('workspace')
    expect(store.records[TAB]?.session?.generation).toBe(1)
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledTimes(2)
    expect(store.records[TAB]?.stopPendingConfirmation).toBe(false)
  })

  it('keeps a running guest available for stop after an unavailable session poll', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'workspace' })
    await store.refresh(TAB)
    expect(store.records[TAB]?.session?.guestRunning).toBe(true)
    expect(store.records[TAB]?.unavailable).toBe('workspace')
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('keeps a running guest available for stop after a rejected session poll', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    api.getPreviewSession.mockRejectedValueOnce(new Error('lookup failed'))
    await store.refresh(TAB)
    expect(store.records[TAB]?.session?.generation).toBe(1)
    expect(store.records[TAB]?.unavailable).toBe('session')
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('recovers a guest from a rejected start before allowing comparison stop', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.unavailable).toBe('session')
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.session?.guestRunning).toBe(true)
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('looks up and stops an unconfirmed guest immediately after a rejected start', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    const lookup = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.getPreviewSession.mockReturnValueOnce(lookup.promise)
    const pendingStop = store.stop(TAB)
    expect(api.getPreviewSession).toHaveBeenCalledTimes(2)
    expect(api.stopPreview).not.toHaveBeenCalled()
    lookup.resolve({ kind: 'session', value: session(1) })
    expect(await pendingStop).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(false)
  })

  it('keeps an unconfirmed rejected start retryable when the session lookup is unavailable', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'storage' })
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.startPendingConfirmation).toBe(true)
    expect(store.records[TAB]?.unavailable).toBe('storage')
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('accepts a confirmed stopped session after a rejected start without stopping it again', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: {
      ...session(1), phase: 'stopped', guestRunning: false,
    } })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).not.toHaveBeenCalled()
  })

  it('confirms absence before replacing a revision after a rejected start', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.startPreview.mockRejectedValueOnce(new Error('start response lost'))
    await store.start(TAB, REPOSITORY)
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'identity', value: {
      ...identity, revision: NEXT_REVISION,
    } })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, identity: { ...identity, revision: NEXT_REVISION },
    } })
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'unavailable', value: 'session' })
      .mockResolvedValueOnce({ kind: 'absent' })
    await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
    expect(store.records[TAB]?.revision).toBe(REVISION)
    await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
    expect(store.records[TAB]?.revision).toBe(NEXT_REVISION)
    expect(store.records[TAB]?.identity?.revision).toBe(NEXT_REVISION)
  })

  it('confirms a failed opening lookup before treating its unknown session as idle', async () => {
    api.getPreviewSession.mockRejectedValueOnce(new Error('opening lookup failed'))
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.unavailableFromSessionLookup).toBe(true)
    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
  })

  it('settles a cancelled start that the backend explicitly refused', async () => {
    const started = deferred<{ kind: 'unavailable'; value: 'workspace' }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const pending = store.start(TAB, REPOSITORY)
    expect(await store.stop(TAB)).toBe(false)
    started.resolve({ kind: 'unavailable', value: 'workspace' })
    await pending
    expect(store.records[TAB]?.unavailable).toBe('workspace')
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).not.toHaveBeenCalled()
  })

  it('retries a rejected stop after an absent poll without losing its generation', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    api.stopPreview.mockRejectedValueOnce(new Error('stop failed'))
    expect(await store.stop(TAB)).toBe(false)
    expect(store.records[TAB]?.stopPendingConfirmation).toBe(true)
    await store.refresh(TAB)
    expect(store.records[TAB]?.session?.generation).toBe(1)
    expect(await store.stop(TAB)).toBe(true)
    expect(api.stopPreview).toHaveBeenCalledTimes(2)
  })

  it('drops an older session poll after a newer stop attempt finishes unavailable', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    const older = deferred<{ kind: 'absent' }>()
    api.getPreviewSession.mockReturnValueOnce(older.promise)
    const pending = store.refresh(TAB)
    api.stopPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'workspace' })
    expect(await store.stop(TAB)).toBe(false)
    older.resolve({ kind: 'absent' })
    await pending
    expect(store.records[TAB]?.session?.generation).toBe(1)
    expect(store.records[TAB]?.unavailable).toBe('workspace')
  })

  it('keeps an unresolved guest when retrying preview configuration', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.session = session(1)
    api.stopPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'workspace' })
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION, true)
    expect(store.records[TAB]?.session?.generation).toBe(1)
    expect(store.records[TAB]?.stopPendingConfirmation).toBe(true)
    expect(api.resolvePreviewIdentity).toHaveBeenCalledTimes(1)
  })

  it('opens the new review revision after a pending start confirms stopping', async () => {
    const started = deferred<{ kind: 'session'; value: PreviewSession }>()
    api.startPreview.mockReturnValueOnce(started.promise)
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'identity', value: identity })
      .mockResolvedValueOnce({ kind: 'identity', value: { ...identity, revision: NEXT_REVISION } })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: settings })
      .mockResolvedValueOnce({ kind: 'settings', value: { ...settings, identity: { ...identity, revision: NEXT_REVISION } } })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    const pendingStart = store.start(TAB, REPOSITORY)
    await store.open(TAB, REPOSITORY, PULL_REQUEST, NEXT_REVISION)
    started.resolve({ kind: 'session', value: session(1) })
    await pendingStart
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(store.records[TAB]?.revision).toBe(NEXT_REVISION)
    expect(store.records[TAB]?.identity?.revision).toBe(NEXT_REVISION)
  })
})
