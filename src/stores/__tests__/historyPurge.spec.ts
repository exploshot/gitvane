import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { JobId } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  purgeHistory: vi.fn(), undoHistoryPurge: vi.fn(), finalizeHistoryPurge: vi.fn(), listHistoryPurges: vi.fn(),
  getJobProgress: vi.fn(), cancelJob: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useHistoryPurgeStore } = await import('@/stores/historyPurge')
const { useRepositoryStore } = await import('@/stores/repository')

const REPO = '/work/example'
const PREVIEW = {
  purgeId: 'preview', commitsScanned: 5, commitsRewritten: 2, commitsDropped: 1,
  blobsRemoved: 1, blobsRedacted: 0, refsUpdated: [], signaturesDropped: 0,
  remotesContaining: [],
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
  vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
})

describe('history purge wizard state', () => {
  it('previews a secret replacement across all paths without removing a path', async () => {
    commands.purgeHistory.mockResolvedValue({ status: 'ok', data: PREVIEW })
    const store = useHistoryPurgeStore()
    store.open(REPO)
    store.secretsText = 'abc123'

    expect(store.validInput).toBe(true)
    expect(await store.preview()).toBe(true)
    expect(commands.purgeHistory).toHaveBeenCalledWith(REPO, expect.objectContaining({
      paths: [], replaceText: [{ kind: 'literal', bytes: Array.from(new TextEncoder().encode('abc123')) }],
    }), expect.anything())
  })

  it('encodes exact paths, directories, globs and literal secret bytes', () => {
    const store = useHistoryPurgeStore()
    store.open(REPO, ['.env', 'config/', '**/.env'])
    store.secretsText = ' key with spaces '
    store.allRefs = false
    store.refsText = 'refs/heads/main'
    const request = store.request(true)
    expect(request.paths.map(path => path.kind)).toEqual(['exact', 'directory', 'glob'])
    expect(request.paths[0]).toEqual({ kind: 'exact', path: Array.from(new TextEncoder().encode('.env')) })
    expect(request.paths[1]).toEqual({ kind: 'directory', path: Array.from(new TextEncoder().encode('config')) })
    expect(request.refs).toEqual({ kind: 'explicit', refs: ['refs/heads/main'] })
    expect(request.replaceText).toEqual([{ kind: 'literal', bytes: Array.from(new TextEncoder().encode(' key with spaces ')) }])
    expect(request.addToGitignore).toBe(false)
  })

  it('previews without mutating and requires the repository name before purge', async () => {
    commands.purgeHistory.mockResolvedValue({ status: 'ok', data: PREVIEW })
    const store = useHistoryPurgeStore()
    store.open(REPO, ['.env'])
    expect(store.step).toBe('paths')
    await store.preview()
    expect(commands.purgeHistory).toHaveBeenCalledWith(REPO, expect.objectContaining({ dryRun: true }), expect.objectContaining({ queryKey: expect.any(String), sequence: 1 }))
    expect(store.step).toBe('preview')
    store.continueToConfirmation()
    expect(store.step).toBe('confirm')
    expect(store.canConfirm).toBe(false)
    store.confirmationName = 'example'
    expect(store.canConfirm).toBe(true)
    await store.purge()
    expect(commands.purgeHistory).toHaveBeenCalledWith(REPO, expect.objectContaining({ dryRun: false }), expect.objectContaining({ queryKey: expect.any(String), sequence: 1 }))
    expect(store.step).toBe('result')
  })

  it('refuses a stale preview after paths change', async () => {
    commands.purgeHistory.mockResolvedValue({ status: 'ok', data: PREVIEW })
    const store = useHistoryPurgeStore()
    store.open(REPO, ['.env'])
    await store.preview()
    store.pathsText = 'secret.pem'
    expect(store.step).toBe('paths')
    expect(store.previewReport).toBeNull()
    expect(store.canConfirm).toBe(false)
  })

  it('does not finalize until separate confirmation', async () => {
    commands.purgeHistory.mockResolvedValue({ status: 'ok', data: PREVIEW })
    commands.finalizeHistoryPurge.mockResolvedValue({ status: 'ok', data: null })
    const store = useHistoryPurgeStore()
    store.open(REPO, ['.env'])
    await store.preview()
    store.continueToConfirmation()
    store.confirmationName = 'example'
    await store.purge()
    expect(await store.finalize()).toBe(false)
    expect(commands.finalizeHistoryPurge).not.toHaveBeenCalled()
    store.finalizeConfirmed = true
    expect(await store.finalize()).toBe(true)
    expect(commands.finalizeHistoryPurge).toHaveBeenCalledWith(REPO, PREVIEW.purgeId)
  })

  it('lists a saved purge and restores it for undo', async () => {
    const store = useHistoryPurgeStore()
    const manifest = { purgeId: 'saved', refs: [], request: store.request(false), timestampUnixSeconds: 1, signedCommitCount: 0 }
    commands.listHistoryPurges.mockResolvedValue({ status: 'ok', data: [manifest] })
    commands.undoHistoryPurge.mockResolvedValue({ status: 'ok', data: PREVIEW })
    store.open(REPO)
    expect(await store.list(REPO)).toBe(true)
    store.openExisting('saved')
    expect(store.step).toBe('result')
    expect(await store.undo()).toBe(true)
    expect(commands.undoHistoryPurge).toHaveBeenCalledWith(REPO, 'saved')
  })

  it('cancels the active purge job before the backend completes', async () => {
    let finish: ((value: unknown) => void) | undefined
    commands.purgeHistory.mockResolvedValueOnce({ status: 'ok', data: PREVIEW })
      .mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    commands.cancelJob.mockImplementation(async ({ job }: { job: JobId }) => ({ status: 'ok', data: {
      job, phase: { kind: 'cancelled', reason: 'requestedByUser', point: 'safePoint' }, completedUnits: 1, totalUnits: 5,
    } }))
    const store = useHistoryPurgeStore()
    store.open(REPO, ['.env'])
    await store.preview()
    store.continueToConfirmation()
    store.confirmationName = 'example'
    const running = store.purge()
    expect(store.purgeJob).not.toBeNull()
    store.close()
    expect(store.repoPath).toBe(REPO)
    expect(await store.cancelPurge()).toBe(true)
    expect(commands.cancelJob).toHaveBeenCalledWith({ job: store.purgeJob, reason: 'requestedByUser' })
    finish?.({ status: 'error', error: { code: 'cancelled', message: 'Cancelled' } })
    expect(await running).toBe(false)
    expect(store.report).toBeNull()
  })
})
