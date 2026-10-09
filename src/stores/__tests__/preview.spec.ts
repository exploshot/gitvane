import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { usePreviewStore } from '@/stores/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { PreviewIdentity, PreviewSession, PreviewSettings } from '@/types/generated/bindings'

const api = vi.hoisted(() => ({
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
  const promise = new Promise<T>((done) => { resolve = done })
  return { promise, resolve }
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
  api.readPreviewConfigurationSource.mockResolvedValue({ kind: 'draft', value: { source: 'detected', context: { branchName: null, worktreeIdentity: null }, layers: [], proposal: settings.proposal } })
  api.savePreviewProposal.mockResolvedValue(undefined)
  api.approvePreviewConfiguration.mockResolvedValue(undefined)
  api.exportPreviewConfiguration.mockResolvedValue('schema_version: 1\n')
  api.writePreviewConfiguration.mockResolvedValue({ kind: 'exported' })
  api.getPreviewSession.mockResolvedValue({ kind: 'unavailable', value: 'session' })
  api.startPreview.mockResolvedValue({ kind: 'session', value: session(1) })
  api.stopPreview.mockResolvedValue({ kind: 'session', value: { ...session(1), phase: 'stopped' } })
})

describe('preview store', () => {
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
    expect(store.records[TAB]?.unavailable).toBeNull()
  })

  it('shows a malformed checked-in file as a rejection', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'rejected', value: 'invalidConfiguration' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.rejection).toBe('invalidConfiguration')
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
  })

  it('shows a missing project root as unavailable', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'unavailable', value: 'projectRoot' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.unavailable).toBe('projectRoot')
    expect(api.getPreviewConfiguration).not.toHaveBeenCalled()
  })

  it('keeps a missing project root unavailable through an empty poll and loads after retry', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'unavailable', value: 'projectRoot' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.identity).toEqual(identity)
    expect(store.records[TAB]?.unavailable).toBe('projectRoot')

    await store.refresh(TAB)
    expect(api.getPreviewSession).toHaveBeenCalledWith(identity)
    expect(store.records[TAB]?.unavailable).toBe('projectRoot')
    expect(store.records[TAB]?.settings).toBeNull()

    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION, true)
    expect(api.readPreviewConfigurationSource).toHaveBeenCalledTimes(2)
    expect(store.records[TAB]?.source).toBe('detected')
    expect(store.records[TAB]?.settings?.identity).toEqual(identity)
    expect(store.records[TAB]?.unavailable).toBeNull()
  })

  it('keeps a missing project root unavailable when session polling fails or finds a session', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'unavailable', value: 'projectRoot' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    api.getPreviewSession.mockRejectedValueOnce(new Error('session unavailable'))
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBe('projectRoot')

    api.getPreviewSession.mockResolvedValueOnce({ kind: 'session', value: session(1) })
    await store.refresh(TAB)
    expect(store.records[TAB]?.unavailable).toBe('projectRoot')
    expect(store.records[TAB]?.session).toBeNull()
  })

  it('rejects an empty detection result without saving a proposal', async () => {
    api.readPreviewConfigurationSource.mockResolvedValueOnce({ kind: 'rejected', value: 'noProjectDetected' })
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.rejection).toBe('noProjectDetected')
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
  })

  it('saves a local edit and approves the stored digest only on reviewer action', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    store.records[TAB]!.draftText = JSON.stringify({ ...settings.proposal, projectRoot: 'web' })
    api.getPreviewConfiguration.mockResolvedValueOnce({ kind: 'settings', value: {
      ...settings, proposal: { ...settings.proposal, projectRoot: 'web' }, localAuthorization: null,
    } })
    await store.saveDetectedDraft(TAB)
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal: { ...settings.proposal, projectRoot: 'web' } }],
      { branchName: null, worktreeIdentity: null })
    expect(api.approvePreviewConfiguration).not.toHaveBeenCalled()
    await store.approve(TAB)
    expect(api.approvePreviewConfiguration).toHaveBeenCalledWith(identity)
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
    expect(store.records[TAB]?.rejection).toBe('exportExists')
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

  it('loads configuration without executing until the reviewer starts preview', async () => {
    const store = usePreviewStore()
    await store.open(TAB, REPOSITORY, PULL_REQUEST, REVISION)
    expect(store.records[TAB]?.settings?.identity).toEqual(identity)
    expect(api.startPreview).not.toHaveBeenCalled()
    await store.start(TAB, REPOSITORY)
    expect(api.startPreview).toHaveBeenCalledWith({ repositoryPath: REPOSITORY, identity })
    expect(store.records[TAB]?.session?.generation).toBe(1)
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
    await store.stop(TAB)
    started.resolve({ kind: 'session', value: session(1) })
    await pending
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })
})
