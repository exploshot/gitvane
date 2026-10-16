import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { JobId } from '@/types/generated/bindings'
import { HISTORY_PURGE_COPY, HISTORY_PURGE_POLL_INTERVAL_MS } from '@/constants/historyPurge'
import { IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'

const commands = vi.hoisted(() => ({
  purgeHistory: vi.fn(), undoHistoryPurge: vi.fn(), finalizeHistoryPurge: vi.fn(), listHistoryPurges: vi.fn(),
  getJobProgress: vi.fn(), cancelJob: vi.fn(), issueJobSequence: vi.fn(), pushRefspec: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useHistoryPurgeStore } = await import('@/stores/historyPurge')
const { useRepositoryStore } = await import('@/stores/repository')
const { useBackgroundTasksStore } = await import('@/stores/backgroundTasks')
const { useMessagesStore } = await import('@/stores/messages')

const REPO = '/work/example'
const OTHER_REPO = '/work/other'
const PREVIEW = {
  purgeId: 'preview', commitsScanned: 5, commitsRewritten: 2, commitsDropped: 1,
  planFingerprint: 'preview-plan-fingerprint',
  blobsRemoved: 1, blobsRedacted: 0, refsUpdated: [], signaturesDropped: 0,
  remotesContaining: [],
}
const IPC_ERROR = { code: 'validation', message: 'IPC refused the operation' }

function expectPublishedError(message: string): void {
  const entries = useMessagesStore().items.filter(item => item.severity === 'error' && item.text === message)
  expect(entries).toHaveLength(1)
  expect(entries[0]?.count).toBe(1)
}

async function confirmedPurge() {
  commands.purgeHistory.mockResolvedValueOnce({ status: 'ok', data: PREVIEW })
  const store = useHistoryPurgeStore()
  store.open(REPO, ['.env'])
  expect(await store.preview()).toBe(true)
  store.continueToConfirmation()
  store.confirmationName = 'example'
  return store
}

async function completedPurge() {
  const store = await confirmedPurge()
  commands.purgeHistory.mockResolvedValueOnce({ status: 'ok', data: PREVIEW })
  expect(await store.purge()).toBe(true)
  return store
}

beforeEach(() => {
  vi.resetAllMocks()
  let sequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
  setActivePinia(createPinia())
  vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
})

describe('history purge wizard state', () => {
  it('dismisses a failed preview after the same preview succeeds', async () => {
    const store = useHistoryPurgeStore()
    store.open(REPO, ['.env'])
    commands.purgeHistory.mockResolvedValueOnce({ status: 'error', error: IPC_ERROR })
      .mockResolvedValueOnce({ status: 'ok', data: PREVIEW })
    expect(await store.preview()).toBe(false)
    expectPublishedError(IPC_ERROR.message)
    expect(await store.preview()).toBe(true)
    expect(useMessagesStore().items.some(item => item.text === IPC_ERROR.message)).toBe(false)
  })

  it('keeps audited filenames with glob characters exact through the purge request', () => {
    const store = useHistoryPurgeStore()
    store.open(REPO)
    store.addAuditedPaths(['assets/*.bin'])
    expect(store.request(true).paths).toEqual([{ kind: 'exact', path: Array.from(new TextEncoder().encode('assets/*.bin')) }])
    store.pathsText = 'other*.bin'
    expect(store.request(true).paths).toEqual([
      { kind: 'glob', pattern: Array.from(new TextEncoder().encode('other*.bin')) },
      { kind: 'exact', path: Array.from(new TextEncoder().encode('assets/*.bin')) },
    ])
    store.removeAuditedPath('assets/*.bin')
    expect(store.request(true).paths).toEqual([{ kind: 'glob', pattern: Array.from(new TextEncoder().encode('other*.bin')) }])
  })
  it('adds an audited literal beside an existing identical glob', () => {
    const store = useHistoryPurgeStore()
    store.open(REPO, ['*.bin'])
    store.addAuditedPaths(['*.bin'])
    const bytes = Array.from(new TextEncoder().encode('*.bin'))
    expect(store.pathsText).toBe('*.bin')
    expect(store.exactAuditPaths).toEqual(['*.bin'])
    expect(store.request(true).paths).toEqual([
      { kind: 'glob', pattern: bytes },
      { kind: 'exact', path: bytes },
    ])
    store.removeAuditedPath('*.bin')
    expect(store.request(true).paths).toEqual([{ kind: 'glob', pattern: bytes }])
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
    store.addToGitignore = true
    expect(store.request(true).addToGitignore).toBe(true)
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
    expect(commands.purgeHistory).toHaveBeenCalledWith(REPO, expect.objectContaining({
      dryRun: false, expectedPlanFingerprint: PREVIEW.planFingerprint,
    }), expect.objectContaining({ queryKey: expect.any(String), sequence: 2 }))
    expect(store.step).toBe('result')
  })

  it('previews a secret replacement without a path', async () => {
    commands.purgeHistory.mockResolvedValue({ status: 'ok', data: PREVIEW })
    const store = useHistoryPurgeStore()
    store.open(REPO)
    store.secretsText = 'token=secret'
    expect(store.validInput).toBe(true)
    expect(await store.preview()).toBe(true)
    expect(commands.purgeHistory).toHaveBeenCalledWith(REPO, expect.objectContaining({
      paths: [], replaceText: [{ kind: 'literal', bytes: Array.from(new TextEncoder().encode('token=secret')) }], dryRun: true,
    }), expect.anything())
  })

  it('publishes a repository refresh failure once after a completed purge', async () => {
    vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(false)
    const store = await confirmedPurge()
    commands.purgeHistory.mockResolvedValueOnce({ status: 'ok', data: PREVIEW })

    expect(await store.purge()).toBe(true)
    const failures = useMessagesStore().items.filter(item => item.severity === 'error')
    expect(failures).toHaveLength(1)
    expect(failures[0]).toEqual(expect.objectContaining({
      key: `history-purge:refresh:${REPO}`,
      source: HISTORY_PURGE_COPY.title,
      text: HISTORY_PURGE_COPY.refreshed,
    }))
  })

  it('silently settles a rejected superseded purge job', async () => {
    const store = await confirmedPurge()
    useMessagesStore().clear()
    commands.purgeHistory.mockRejectedValueOnce({ code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older purge was superseded' })

    expect(await store.purge()).toBe(false)
    expect(commands.purgeHistory).toHaveBeenCalledTimes(2)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useBackgroundTasksStore().tasks).toContainEqual(expect.objectContaining({ kind: 'history-purge', outcome: 'cancelled' }))
  })

  it.each(['returned', 'rejected'] as const)('keeps a %s superseded push silent', async outcome => {
    const remote = { remote: 'origin', branch: 'main', refName: 'refs/remotes/origin/main', oldRemoteOid: 'a'.repeat(40) }
    const store = useHistoryPurgeStore()
    store.open(REPO)
    store.report = { ...PREVIEW, remotesContaining: [remote] }
    useMessagesStore().clear()
    const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older push was superseded' }
    if (outcome === 'returned') commands.pushRefspec.mockResolvedValueOnce({ status: 'error', error: failure })
    else commands.pushRefspec.mockRejectedValueOnce(failure)

    expect(await store.pushRemote(remote)).toBe(false)
    expect(commands.pushRefspec).toHaveBeenCalledOnce()
    expect(store.pushedRefs).toHaveLength(0)
    expect(store.pushPending).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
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
    expect(useBackgroundTasksStore().tasks).toContainEqual(expect.objectContaining({ kind: 'history-purge', outcome: 'finished' }))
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
    await flushPromises()
    expect(store.purgeJob).not.toBeNull()
    store.close()
    expect(store.repoPath).toBeNull()
    expect(store.purgeJob).not.toBeNull()
    store.open(REPO)
    expect(store.repoPath).toBe(REPO)
    expect(store.step).toBe('confirm')
    const task = useBackgroundTasksStore().tasks.find(candidate => candidate.kind === 'history-purge')
    expect(task).toBeDefined()
    expect(task?.outcome).toBeNull()
    useBackgroundTasksStore().cancel(task!.id)
    await flushPromises()
    expect(commands.cancelJob).toHaveBeenCalledWith({ job: store.purgeJob, reason: 'requestedByUser' })
    const messageCount = useMessagesStore().items.length
    finish?.({ status: 'error', error: { code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'Cancelled' } })
    expect(await running).toBe(false)
    expect(store.report).toBeNull()
    expect(useBackgroundTasksStore().tasks).toContainEqual(expect.objectContaining({ kind: 'history-purge', outcome: 'cancelled' }))
    expect(useMessagesStore().items).toHaveLength(messageCount + 1)
    expectPublishedError('Cancelled')
  })

  it('publishes a failed cancellation once through Background jobs', async () => {
    let finish: ((value: unknown) => void) | undefined
    commands.purgeHistory.mockImplementationOnce(async () => ({ status: 'ok', data: PREVIEW }))
      .mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    commands.cancelJob.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const store = await confirmedPurge()
    const running = store.purge()
    await flushPromises()
    const task = useBackgroundTasksStore().tasks.find(candidate => candidate.kind === 'history-purge')
    expect(task).toBeDefined()
    useBackgroundTasksStore().report(task!.id, 2, 4)
    useBackgroundTasksStore().cancel(task!.id)
    await flushPromises()
    const runningTask = useBackgroundTasksStore().tasks.find(candidate => candidate.id === task!.id)
    expect(runningTask?.outcome).toBeNull()
    expect(runningTask?.progress).toEqual({ completed: 2, total: 4 })
    expect(runningTask?.cancel).not.toBeNull()
    const failures = useMessagesStore().items.filter(item => item.severity === 'error')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.text).toBe(IPC_ERROR.message)
    expect(useBackgroundTasksStore().failures).toContainEqual(expect.objectContaining({ message: IPC_ERROR.message }))
    finish?.({ status: 'error', error: { code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'Cancelled' } })
    expect(await running).toBe(false)
    expect(useBackgroundTasksStore().tasks).toContainEqual(expect.objectContaining({ id: task!.id, outcome: 'cancelled' }))
  })

  it('restores a completed background purge until undo acknowledges it', async () => {
    let finish: ((value: unknown) => void) | undefined
    const store = await confirmedPurge()
    commands.purgeHistory.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    commands.undoHistoryPurge.mockResolvedValue({ status: 'ok', data: PREVIEW })
    const running = store.purge()
    await flushPromises()
    store.close()
    expect(store.repoPath).toBeNull()
    finish?.({ status: 'ok', data: PREVIEW })
    expect(await running).toBe(true)
    store.open(REPO)
    expect(store.step).toBe('result')
    expect(store.report).toEqual(PREVIEW)
    expect(await store.undo()).toBe(true)
    expect(store.report).toBeNull()
    store.open(REPO)
    expect(store.step).toBe('paths')
  })

  it('starts fresh input at the same path without restoring an earlier report', async () => {
    const store = await completedPurge()
    store.open(REPO, ['new-secret.txt'])
    expect(store.step).toBe('paths')
    expect(store.pathsText).toBe('new-secret.txt')
    expect(store.report).toBeNull()
    store.close()
    store.open(REPO)
    expect(store.step).toBe('paths')
    expect(store.report).toBeNull()
  })

  it('keeps the path step when preview IPC returns an error', async () => {
    commands.purgeHistory.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const store = useHistoryPurgeStore()
    store.open(REPO, ['.env'])
    expect(await store.preview()).toBe(false)
    expectPublishedError(IPC_ERROR.message)
    expect(store.previewReport).toBeNull()
    expect(store.step).toBe('paths')
  })

  it('keeps confirmation and the original report when rewrite IPC returns an error', async () => {
    const store = await confirmedPurge()
    commands.purgeHistory.mockResolvedValueOnce({ status: 'error', error: IPC_ERROR })
    expect(await store.purge()).toBe(false)
    expectPublishedError(IPC_ERROR.message)
    expect(store.step).toBe('confirm')
    expect(store.report).toBeNull()
    expect(store.busy).toBe(false)
    expect(store.purgeJob).toBeNull()
  })

  it('retains the rewritten report when undo IPC returns an error', async () => {
    const store = await completedPurge()
    commands.undoHistoryPurge.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    expect(await store.undo()).toBe(false)
    expectPublishedError(IPC_ERROR.message)
    expect(store.report).toEqual(PREVIEW)
    expect(store.repoPath).toBe(REPO)
    expect(useRepositoryStore().refreshRepository).toHaveBeenCalledTimes(1)
  })

  it('keeps a newer repository wizard open after an earlier undo completes', async () => {
    let resolveUndo!: (value: { status: 'ok'; data: typeof PREVIEW }) => void
    commands.undoHistoryPurge.mockImplementationOnce(() => new Promise(resolve => { resolveUndo = resolve }))
    const store = await completedPurge()
    const undoing = store.undo()
    store.open(OTHER_REPO)
    store.report = { ...PREVIEW, purgeId: 'other' }

    resolveUndo({ status: 'ok', data: PREVIEW })
    expect(await undoing).toBe(false)
    expect(store.repoPath).toBe(OTHER_REPO)
    expect(store.report?.purgeId).toBe('other')
    expect(store.step).toBe('paths')
    expect(useRepositoryStore().refreshRepository).toHaveBeenCalledTimes(1)
  })

  it('keeps a reopened session at the same path after an earlier undo completes', async () => {
    let resolveUndo!: (value: { status: 'ok'; data: typeof PREVIEW }) => void
    commands.undoHistoryPurge.mockImplementationOnce(() => new Promise(resolve => { resolveUndo = resolve }))
    const store = await completedPurge()
    const undoing = store.undo()
    store.open(REPO)
    store.report = { ...PREVIEW, purgeId: 'reopened' }

    resolveUndo({ status: 'ok', data: PREVIEW })
    expect(await undoing).toBe(false)
    expect(store.repoPath).toBe(REPO)
    expect(store.report?.purgeId).toBe('reopened')
  })

  it('retains the rewritten report when finalize IPC returns an error', async () => {
    const store = await completedPurge()
    store.finalizeConfirmed = true
    commands.finalizeHistoryPurge.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    expect(await store.finalize()).toBe(false)
    expectPublishedError(IPC_ERROR.message)
    expect(store.report).toEqual(PREVIEW)
    expect(store.repoPath).toBe(REPO)
  })

  it('keeps a newer repository wizard open after an earlier finalize completes', async () => {
    let resolveFinalize!: (value: { status: 'ok'; data: null }) => void
    commands.finalizeHistoryPurge.mockImplementationOnce(() => new Promise(resolve => { resolveFinalize = resolve }))
    const store = await completedPurge()
    store.finalizeConfirmed = true
    const finalizing = store.finalize()
    store.open(OTHER_REPO)
    store.report = { ...PREVIEW, purgeId: 'other' }

    resolveFinalize({ status: 'ok', data: null })
    expect(await finalizing).toBe(false)
    expect(store.repoPath).toBe(OTHER_REPO)
    expect(store.report?.purgeId).toBe('other')
    expect(store.step).toBe('paths')
  })

  it('does not replace saved manifests when list IPC returns an error', async () => {
    const store = useHistoryPurgeStore()
    store.open(REPO)
    commands.listHistoryPurges.mockResolvedValueOnce({ status: 'ok', data: [{
      purgeId: 'saved', refs: [], request: store.request(false), timestampUnixSeconds: 1, signedCommitCount: 0,
    }] }).mockResolvedValueOnce({ status: 'error', error: IPC_ERROR })
    expect(await store.list(REPO)).toBe(true)
    expect(await store.list(REPO)).toBe(false)
    expectPublishedError(IPC_ERROR.message)
    expect(store.purges.map(purge => purge.purgeId)).toEqual(['saved'])
  })

  it('keeps the purge cancellable when cancel IPC returns an error', async () => {
    let finish: ((value: unknown) => void) | undefined
    const store = await confirmedPurge()
    commands.purgeHistory.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    commands.cancelJob.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const running = store.purge()
    await flushPromises()
    expect(store.purgeJob).not.toBeNull()
    const task = useBackgroundTasksStore().tasks.find(candidate => candidate.kind === 'history-purge')
    if (task === undefined) throw new Error('history purge task missing')
    const messagesBefore = useMessagesStore().items.length
    expect(await store.cancelPurge(task.id)).toBe(false)
    expect(useMessagesStore().items.length).toBe(messagesBefore + 1)
    expect(store.cancelling).toBe(false)
    finish?.({ status: 'error', error: IPC_ERROR })
    expect(await running).toBe(false)
  })

  it('reports progress IPC errors without dropping the running purge', async () => {
    let finish: ((value: unknown) => void) | undefined
    const store = await confirmedPurge()
    commands.purgeHistory.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    commands.getJobProgress.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    vi.useFakeTimers()
    try {
      const running = store.purge()
      await vi.advanceTimersByTimeAsync(HISTORY_PURGE_POLL_INTERVAL_MS)
      expect(commands.getJobProgress).toHaveBeenCalledTimes(1)
      expectPublishedError(IPC_ERROR.message)
      expect(store.purgeJob).not.toBeNull()
      finish?.({ status: 'error', error: IPC_ERROR })
      expect(await running).toBe(false)
    } finally {
      vi.useRealTimers()
    }
  })

  it('publishes each progress failure once until a successful poll resets it', async () => {
    let finish: ((value: unknown) => void) | undefined
    const store = await confirmedPurge()
    commands.purgeHistory.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const first = { code: 'ipc', message: 'Progress unavailable' }
    const second = { code: 'validation', message: 'Progress invalid' }
    const progress = { status: 'ok', data: { completedUnits: 2, totalUnits: 5 } }
    commands.getJobProgress.mockResolvedValueOnce({ status: 'error', error: first })
      .mockResolvedValueOnce({ status: 'error', error: first })
      .mockResolvedValueOnce(progress)
      .mockResolvedValueOnce({ status: 'error', error: first })
      .mockResolvedValueOnce({ status: 'error', error: second })
      .mockResolvedValueOnce({ status: 'error', error: first })
      .mockRejectedValueOnce(new Error('Progress bridge closed'))
      .mockRejectedValueOnce(new Error('Progress bridge closed'))
    vi.useFakeTimers()
    try {
      const running = store.purge()
      await vi.advanceTimersByTimeAsync(0)
      expect(store.purgeJob).not.toBeNull()
      const counts = [1, 1, 0, 1, 2, 2, 3, 3]
      for (const expected of counts) {
        await vi.advanceTimersByTimeAsync(HISTORY_PURGE_POLL_INTERVAL_MS)
        const messages = useMessagesStore().items.filter(item => item.key.startsWith('history-purge:progress:'))
        expect(messages).toHaveLength(expected === 0 ? 0 : 1)
        if (expected > 0) expect(messages[0]?.count).toBe(expected)
      }
      expect(commands.getJobProgress).toHaveBeenCalledTimes(counts.length)
      finish?.({ status: 'ok', data: PREVIEW })
      expect(await running).toBe(true)
    } finally {
      vi.useRealTimers()
    }
  })

  it('publishes job stream progress on the Background task', async () => {
    let finish: ((value: unknown) => void) | undefined
    const store = await confirmedPurge()
    commands.purgeHistory.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    commands.getJobProgress.mockResolvedValue({ status: 'ok', data: {
      job: store.purgeJob, phase: { kind: 'running' }, completedUnits: 3, totalUnits: 7,
    } })
    vi.useFakeTimers()
    try {
      const running = store.purge()
      await vi.advanceTimersByTimeAsync(HISTORY_PURGE_POLL_INTERVAL_MS)
      const task = useBackgroundTasksStore().tasks.find(candidate => candidate.kind === 'history-purge')
      expect(task?.progress).toEqual({ completed: 3, total: 7 })
      finish?.({ status: 'ok', data: PREVIEW })
      expect(await running).toBe(true)
    } finally {
      vi.useRealTimers()
    }
  })

  it('suppresses job_not_found when progress polling races purge completion', async () => {
    let finish: ((value: unknown) => void) | undefined
    const store = await confirmedPurge()
    commands.purgeHistory.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    commands.getJobProgress.mockResolvedValue({ status: 'error', error: {
      code: 'job_not_found', message: 'Job completed before progress was read',
    } })
    vi.useFakeTimers()
    try {
      const running = store.purge()
      await vi.advanceTimersByTimeAsync(HISTORY_PURGE_POLL_INTERVAL_MS)
      expect(commands.getJobProgress).toHaveBeenCalledWith(store.purgeJob)
      expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(0)
      expect(store.purgeJob).not.toBeNull()
      finish?.({ status: 'ok', data: PREVIEW })
      expect(await running).toBe(true)
      expect(store.step).toBe('result')
      expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(0)
      expect(store.purgeJob).toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })
})
