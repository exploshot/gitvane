import { installLazyFileResponses } from '@/stores/__tests__/lazyDiffFixtures'
import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { toRaw } from 'vue'

import { diffFile, mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { STAGING_COPY, STALE_HUNK_COPY, STALE_HUNK_ERROR_CODE, STALE_HUNK_REASON, stagingKey } from '@/constants/staging'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useWorkspaceStore } from '@/stores/workspace'
import type { IpcError, JobId, RepositoryStatus } from '@/types/generated/bindings'

const { commands } = vi.hoisted(() => ({ commands: {
  stageFile: vi.fn(), unstageFile: vi.fn(), stageHunk: vi.fn(),
  unstageHunk: vi.fn(), discardHunk: vi.fn(), ignoreFile: vi.fn(), getRepositoryStatus: vi.fn(), listDiffFiles: vi.fn(), getDiffFile: vi.fn(), getJobProgress: vi.fn(),
} }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const status: RepositoryStatus = {
  head: 'main', headSha: null, detached: false,
  entries: [{ path: 'after.ts', origPath: null, indexStatus: 'modified', worktreeStatus: 'modified' }],
}

function readyStore() {
  const store = useRepositoryStore()
  store.repoPath = '/repo'
  store.loadState = 'ready'
  store.status = structuredClone(status)
  store.diffLoadState = 'ready'
  store.diffFiles = structuredClone([diffFile])
  return store
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  installLazyFileResponses(commands.listDiffFiles, commands.getDiffFile)
  commands.stageFile.mockResolvedValue({ status: 'ok', data: null })
  commands.unstageFile.mockResolvedValue({ status: 'ok', data: null })
  commands.stageHunk.mockResolvedValue({ status: 'ok', data: null })
  commands.unstageHunk.mockResolvedValue({ status: 'ok', data: null })
  commands.discardHunk.mockResolvedValue({ status: 'ok', data: null })
  commands.ignoreFile.mockResolvedValue({ status: 'ok', data: null })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: status })
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
})

describe('NGG-80 staging', () => {
  it.each(['stage', 'unstage'] as const)('dispatches immutable selected-line indexes for %s', async verb => {
    const store = readyStore()
    if (verb === 'unstage') store.diffTarget = { kind: 'indexToHead' }
    const indices = [2]
    const pending = store.mutateHunk('opaque-selection', verb, null, { kind: 'lines', lineIndices: indices })
    indices.push(1)
    await pending
    expect(commands[verb === 'stage' ? 'stageHunk' : 'unstageHunk']).toHaveBeenCalledWith('/repo', {
      id: 'opaque-selection', lines: { kind: 'lines', lineIndices: [2] },
    })
  })

  it.each([[], [0], [1, 1], [4], [-1], [1.5]].map(indices => ({ indices })))('rejects invalid selected-line indexes $indices before IPC', async ({ indices }) => {
    const store = readyStore()
    await store.mutateHunk('opaque-selection', 'stage', null, { kind: 'lines', lineIndices: indices })
    expect(store.stagingError?.code).toBe('validation')
    expect(commands.stageHunk).not.toHaveBeenCalled()
    store.requestDiscard('opaque-selection', null, { kind: 'lines', lineIndices: indices })
    expect(store.discardConfirmation).toBeNull()
    expect(commands.discardHunk).not.toHaveBeenCalled()
  })

  it('confirms exactly the selected lines captured before a subsequent UI selection change', async () => {
    const store = readyStore()
    const indices = [1]
    store.requestDiscard('opaque-selection', null, { kind: 'lines', lineIndices: indices })
    indices.push(2)
    expect(commands.discardHunk).not.toHaveBeenCalled()
    await store.confirmDiscard()
    expect(commands.discardHunk).toHaveBeenCalledWith('/repo', {
      id: 'opaque-selection', lines: { kind: 'lines', lineIndices: [1] },
    })
  })

  it('does not stage while a repository command owns the mutation mutex', async () => {
    const store = readyStore()
    store.stagingPending['repository-command'] = true
    await store.mutateHunk('opaque-selection', 'stage', null, { kind: 'lines', lineIndices: [2] })
    expect(commands.stageHunk).not.toHaveBeenCalled()
    expect(store.stagingPending['repository-command']).toBe(true)
  })

  it('stage file sends the exact command payload', async () => {
    await readyStore().mutateFile('after.ts', 'stage')
    expect(commands.stageFile).toHaveBeenCalledTimes(1)
    expect(commands.stageFile).toHaveBeenCalledWith('/repo', 'after.ts')
  })

  it('completes file staging while the Background diff refresh is pending', async () => {
    let finishDiff!: (value: unknown) => void
    commands.listDiffFiles.mockReturnValue(new Promise(done => { finishDiff = done }))
    const store = readyStore()
    const completed = await store.mutateFile('after.ts', 'stage')
    expect(completed).toBe(true)
    expect(commands.stageFile).toHaveBeenCalledOnce()
    await vi.waitFor(() => expect(commands.listDiffFiles).toHaveBeenCalledOnce())
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
    finishDiff({ status: 'ok', data: [diffFile] })
    await vi.waitFor(() => expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(0))
  })

  it('completes default staging refresh while the Background diff refresh is pending', async () => {
    let finishDiff!: (value: unknown) => void
    commands.listDiffFiles.mockReturnValue(new Promise(done => { finishDiff = done }))
    commands.getJobProgress.mockImplementation(async (job: JobId) => ({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null,
    } }))
    const store = readyStore()
    const staging = store.ignoreFile('after.ts')
    await vi.waitFor(() => expect(commands.listDiffFiles).toHaveBeenCalledOnce())
    expect(await staging).toBe(true)
    expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
    finishDiff({ status: 'ok', data: [diffFile] })
    await vi.waitFor(() => expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(0))
  })

  it('moves a file optimistically and restores it when staging fails', async () => {
    let resolve!: (value: unknown) => void
    commands.stageFile.mockReturnValue(new Promise(done => { resolve = done }))
    const store = readyStore()
    store.status!.entries[0] = { ...store.status!.entries[0]!, indexStatus: 'unmodified', worktreeStatus: 'modified' }
    const pending = store.mutateFile('after.ts', 'stage')
    expect(store.status?.entries[0]?.indexStatus).toBe('modified')
    resolve({ status: 'error', error: { code: 'staging', message: 'Index locked' } })
    await pending
    expect(store.status?.entries[0]?.indexStatus).toBe('unmodified')
    expect(store.stagingError?.message).toBe('Index locked')
  })

  it('unstage file sends the exact command payload', async () => {
    await readyStore().mutateFile('after.ts', 'unstage')
    expect(commands.unstageFile).toHaveBeenCalledTimes(1)
    expect(commands.unstageFile).toHaveBeenCalledWith('/repo', 'after.ts')
  })

  it('stage hunk sends the selection id and explicit whole-hunk scope', async () => {
    await readyStore().mutateHunk('opaque-selection', 'stage')
    expect(commands.stageHunk).toHaveBeenCalledTimes(1)
    expect(commands.stageHunk).toHaveBeenCalledWith('/repo', { id: 'opaque-selection', lines: { kind: 'wholeHunk' as const } })
  })

  it('marks the repository unavailable when a status scan fails after staging a hunk', async () => {
    const store = readyStore()
    const refused = { code: 'repository_path_unavailable' as const, message: 'Repository path is unavailable.' }
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'error', error: refused })
    await store.mutateHunk('opaque-selection', 'stage')
    await vi.waitFor(() => expect(store.loadState).toBe('error'))
    expect(commands.stageHunk).toHaveBeenCalledOnce()
    expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
    expect(store.error).toEqual(refused)
    expect(store.stagingError).toEqual(refused)
  })

  it.each(['repository_path_unavailable', 'repository_not_in_session'] as const)(
    'marks the repository unavailable when status IPC rejects with %s after staging a hunk', async code => {
      const store = readyStore()
      const refused = { code, message: 'Repository is unavailable.' }
      commands.getRepositoryStatus.mockRejectedValueOnce(refused)

      await store.mutateHunk('opaque-selection', 'stage')

      await vi.waitFor(() => expect(store.loadState).toBe('error'))
      expect(commands.stageHunk).toHaveBeenCalledOnce()
      expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
      expect(store.error).toEqual(refused)
      expect(store.stagingError).toEqual(refused)
    })

  it('unstage hunk sends the selection id and explicit whole-hunk scope', async () => {
    const store = readyStore()
    store.diffTarget = { kind: 'indexToHead' }
    await store.mutateHunk('opaque-selection', 'unstage')
    expect(commands.unstageHunk).toHaveBeenCalledTimes(1)
    expect(commands.unstageHunk).toHaveBeenCalledWith('/repo', { id: 'opaque-selection', lines: { kind: 'wholeHunk' as const } })
  })

  it('preserves status and diff when unstage hunk IPC fails', async () => {
    const store = readyStore()
    store.diffTarget = { kind: 'indexToHead' }
    const error = { code: 'staging', message: 'Index locked' }
    commands.unstageHunk.mockResolvedValue({ status: 'error', error })
    await store.mutateHunk('opaque-selection', 'unstage')
    expect(commands.unstageHunk).toHaveBeenCalledWith('/repo', {
      id: 'opaque-selection', lines: { kind: 'wholeHunk' },
    })
    expect(store.stagingError).toEqual(error)
    expect(store.status).toEqual(status)
    expect(store.diffFiles).toEqual([diffFile])
    expect(store.diffLoadState).toBe('ready')
    expect(commands.getRepositoryStatus).not.toHaveBeenCalled()
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
  })

  it('discard sends the explicit whole-hunk scope after confirmation', async () => {
    const store = readyStore()
    store.requestDiscard('opaque-selection')
    expect(store.discardConfirmation?.path).toBe(diffFile.newPath)
    expect(store.discardConfirmation?.header).toBe(mixedHunk.header)
    expect(commands.discardHunk).not.toHaveBeenCalled()
    await store.confirmDiscard()
    expect(commands.discardHunk).toHaveBeenCalledTimes(1)
    expect(commands.discardHunk).toHaveBeenCalledWith('/repo', { id: 'opaque-selection', lines: { kind: 'wholeHunk' as const } })
  })

  it('discard without confirmation and cancellation issue zero IPC calls', async () => {
    const store = readyStore()
    await store.confirmDiscard()
    store.requestDiscard('opaque-selection')
    expect(store.discardConfirmation).not.toBeNull()
    store.cancelDiscard()
    await store.confirmDiscard()
    expect(commands.discardHunk).not.toHaveBeenCalled()
    expect(commands.getRepositoryStatus).not.toHaveBeenCalled()
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
  })

  it('failed mutation preserves prior status and diff and surfaces the typed error', async () => {
    const store = readyStore()
    const error = { code: 'staging', message: 'Stale selection' }
    commands.stageHunk.mockResolvedValue({ status: 'error', error })
    await store.mutateHunk('opaque-selection', 'stage')
    expect(commands.stageHunk).toHaveBeenCalledTimes(1)
    expect(store.stagingError).toEqual(error)
    expect(store.status?.entries.length).toBeGreaterThan(0)
    expect(store.status).toEqual(status)
    expect(store.diffFiles.length).toBeGreaterThan(0)
    expect(store.diffFiles).toEqual([diffFile])
    expect(store.diffLoadState).toBe('ready')
    expect(commands.getRepositoryStatus).not.toHaveBeenCalled()
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
  })

  it('narrows typed rejected IPC errors without losing their code', async () => {
    commands.stageFile.mockRejectedValue({ code: 'staging', message: 'Index locked' })
    const store = readyStore()
    await store.mutateFile('after.ts', 'stage')
    expect(store.stagingError).toEqual({ code: 'staging', message: 'Index locked' })
  })

  it('status and open diff both refetch after every successful mutation', async () => {
    const store = readyStore()
    await store.mutateFile('after.ts', 'stage')
    await store.mutateFile('after.ts', 'unstage')
    await store.mutateHunk('opaque-selection', 'stage')
    store.diffTarget = { kind: 'indexToHead' }
    await store.mutateHunk('opaque-selection', 'unstage')
    store.diffTarget = { kind: 'workdirToIndex' }
    store.requestDiscard('opaque-selection')
    await store.confirmDiscard()
    const mutationCount = commands.stageFile.mock.calls.length + commands.unstageFile.mock.calls.length
      + commands.stageHunk.mock.calls.length + commands.unstageHunk.mock.calls.length + commands.discardHunk.mock.calls.length
    expect(mutationCount).toBeGreaterThan(0)
    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(mutationCount)
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(mutationCount)
    expect(commands.getRepositoryStatus).toHaveBeenLastCalledWith('/repo', expect.objectContaining({ queryKey: expect.any(String) }))
    expect(commands.listDiffFiles).toHaveBeenLastCalledWith('/repo', { kind: 'workdirToIndex' }, expect.objectContaining({ queryKey: expect.any(String) }))
  })

  it('second click during a pending mutation does not issue another call', async () => {
    let resolve!: (value: unknown) => void
    commands.stageFile.mockReturnValue(new Promise((done) => { resolve = done }))
    const store = readyStore()
    const pending = store.mutateFile('after.ts', 'stage')
    expect(store.stagingPending[stagingKey('file', 'after.ts')]).toBe(true)
    await store.mutateFile('after.ts', 'stage')
    await store.mutateFile('after.ts', 'unstage')
    expect(commands.stageFile).toHaveBeenCalledTimes(1)
    expect(commands.unstageFile).not.toHaveBeenCalled()
    resolve({ status: 'ok', data: null })
    await pending
    expect(store.stagingPending[stagingKey('file', 'after.ts')]).toBeUndefined()
  })

  it('repository generation rejects late mutation results', async () => {
    let resolve!: (value: unknown) => void
    commands.stageFile.mockReturnValue(new Promise((done) => { resolve = done }))
    const store = readyStore()
    const pending = store.mutateFile('after.ts', 'stage')
    ++store.loadGeneration
    store.repoPath = '/other'
    resolve({ status: 'ok', data: null })
    await pending
    expect(commands.stageFile).toHaveBeenCalledTimes(1)
    expect(commands.getRepositoryStatus).not.toHaveBeenCalled()
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
  })

  it.each(['stage', 'unstage'] as const)('%s file returns the outcome so callers can surface the failure', async verb => {
    const store = readyStore()
    expect(store.status?.entries.some(entry => entry.path === 'after.ts')).toBe(true)
    expect(await store.mutateFile('after.ts', verb)).toBe(true)
    expect(store.stagingError).toBeNull()
    commands[verb === 'stage' ? 'stageFile' : 'unstageFile'].mockResolvedValue({ status: 'error', error: { code: 'staging', message: 'Index locked' } })
    expect(await store.mutateFile('after.ts', verb)).toBe(false)
    expect(store.stagingError).toEqual({ code: 'staging', message: 'Index locked' })
  })

  it('reports a typed busy refusal instead of a silent false while another mutation runs', async () => {
    let resolve!: (value: unknown) => void
    commands.stageFile.mockReturnValue(new Promise(done => { resolve = done }))
    const store = readyStore()
    expect(store.status?.entries.length).toBeGreaterThan(0)
    const pending = store.mutateFile('after.ts', 'stage')
    expect(store.stagingError).toBeNull()
    expect(await store.mutateFile('after.ts', 'unstage')).toBe(false)
    expect(store.stagingError).toEqual({ code: 'validation', message: STAGING_COPY.busy })
    expect(commands.unstageFile).not.toHaveBeenCalled()
    resolve({ status: 'ok', data: null })
    expect(await pending).toBe(true)
  })

  it('publishes a busy staging preflight once from the store', async () => {
    const store = readyStore()
    store.stagingPending[stagingKey('file', 'after.ts')] = true

    expect(await store.mutateFile('after.ts', 'stage')).toBe(false)

    expect(commands.stageFile).not.toHaveBeenCalled()
    expect(store.stagingError).toEqual({ code: 'validation', message: STAGING_COPY.busy })
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe('validation')
  })

  it('publishes an invalid file staging preflight once from the store', async () => {
    const store = readyStore()

    expect(await store.mutateFile('absent.ts', 'stage')).toBe(false)

    expect(commands.stageFile).not.toHaveBeenCalled()
    expect(store.stagingError).toEqual({ code: 'validation', message: STAGING_COPY.invalid })
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe('validation')
  })

  it.each(['hunk', 'ignore', 'discard'] as const)(
    'publishes an invalid %s preflight once from the store', async action => {
      const store = readyStore()

      if (action === 'hunk') await store.mutateHunk('absent-selection', 'stage')
      else if (action === 'ignore') await store.ignoreFile('absent.ts')
      else store.requestDiscard('absent-selection')

      expect(store.stagingError).toEqual({ code: 'validation', message: STAGING_COPY.invalid })
      expect(useBackgroundTasksStore().failures).toHaveLength(1)
      expect(useMessagesStore().items).toHaveLength(1)
      expect(useMessagesStore().items[0]?.count).toBe(1)
      expect(useMessagesStore().items[0]?.failure?.code).toBe('validation')
    },
  )

  it('does not roll optimistic status back onto a repository that changed under the mutation', async () => {
    let resolve!: (value: unknown) => void
    commands.stageFile.mockReturnValue(new Promise(done => { resolve = done }))
    const store = readyStore()
    store.status!.entries[0] = { ...store.status!.entries[0]!, indexStatus: 'unmodified', worktreeStatus: 'modified' }
    const pending = store.mutateFile('after.ts', 'stage')
    expect(store.status?.entries[0]?.indexStatus).toBe('modified')
    const replacement: RepositoryStatus = {
      head: 'other', headSha: null, detached: false,
      entries: [{ path: 'other.ts', origPath: null, indexStatus: 'added', worktreeStatus: 'unmodified' }],
    }
    ++store.loadGeneration
    store.repoPath = '/other'
    store.status = replacement
    resolve({ status: 'error', error: { code: 'staging', message: 'Index locked' } })
    expect(await pending).toBe(false)
    expect(toRaw(store.status)).toBe(replacement)
    expect(store.status?.entries.map(entry => entry.path)).toEqual(['other.ts'])
  })

  it('routes ignore through the staging guard and refetches on success', async () => {
    const store = readyStore()
    expect(store.status?.entries.some(entry => entry.path === 'after.ts')).toBe(true)
    expect(await store.ignoreFile('after.ts')).toBe(true)
    expect(commands.ignoreFile).toHaveBeenCalledWith('/repo', 'after.ts')
    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(await store.ignoreFile('absent.ts')).toBe(false)
    expect(store.stagingError).toEqual({ code: 'validation', message: STAGING_COPY.invalid })
    expect(commands.ignoreFile).toHaveBeenCalledTimes(1)
  })

  it('diff target changes invalidate discard confirmation', async () => {
    const store = readyStore()
    store.requestDiscard('opaque-selection')
    expect(store.discardConfirmation).not.toBeNull()
    store.setDiffTarget({ kind: 'indexToHead' })
    await store.confirmDiscard()
    expect(commands.discardHunk).not.toHaveBeenCalled()
  })
})

const STALE_ERROR = { code: STALE_HUNK_ERROR_CODE, message: 'stale' }
const BUSY_ERROR = { code: 'busy', message: 'busy' } satisfies IpcError
const FRESH_ID = 'fresh-selection'

function editedFile(id: string, changedContent = '<script>unsafe()</script>�\n') {
  return {
    ...diffFile,
    hunks: [{
      ...mixedHunk,
      selection: { id, lines: { kind: 'wholeHunk' as const } },
      header: '@@ -9,3 +9,3 @@',
      lines: mixedHunk.lines.map(line => line.origin === 'addition' ? { ...line, content: changedContent } : line),
    }],
  }
}

describe('NGG-2057 stale hunk refresh', () => {
  it.each(['stage', 'unstage'] as const)('refreshes the diff and retries %s once against the new snapshot', async verb => {
    const store = readyStore()
    if (verb === 'unstage') store.diffTarget = { kind: 'indexToHead' }
    const apply = commands[verb === 'stage' ? 'stageHunk' : 'unstageHunk']
    apply.mockResolvedValueOnce({ status: 'error', error: STALE_ERROR })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [editedFile(FRESH_ID)] })

    await store.mutateHunk('opaque-selection', verb)

    expect(apply).toHaveBeenCalledTimes(2)
    expect(apply).toHaveBeenNthCalledWith(1, '/repo', { id: 'opaque-selection', lines: { kind: 'wholeHunk' } })
    expect(apply).toHaveBeenNthCalledWith(2, '/repo', { id: FRESH_ID, lines: { kind: 'wholeHunk' } })
    expect(store.stagingError).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('retries the selected line after a separate change block is added in the same hunk', async () => {
    const store = readyStore()
    commands.stageHunk.mockResolvedValueOnce({ status: 'error', error: STALE_ERROR })
    const refreshed = editedFile(FRESH_ID)
    const hunk = refreshed.hunks[0]!
    const addition = { ...hunk.lines[2]!, newLineno: hunk.newStart, content: 'another change\n', rawContent: [110] }
    hunk.header = '@@ -8,3 +8,4 @@'
    hunk.newLines += 1
    hunk.lines = [addition, ...hunk.lines.map(line => line.newLineno === null ? line : { ...line, newLineno: line.newLineno + 1 })]
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [refreshed] })

    await store.mutateHunk('opaque-selection', 'stage', null, { kind: 'lines', lineIndices: [2] })

    expect(commands.stageHunk).toHaveBeenCalledTimes(2)
    expect(commands.stageHunk).toHaveBeenNthCalledWith(1, '/repo', { id: 'opaque-selection', lines: { kind: 'lines', lineIndices: [2] } })
    expect(commands.stageHunk).toHaveBeenLastCalledWith('/repo', { id: FRESH_ID, lines: { kind: 'lines', lineIndices: [3] } })
    expect(store.stagingError).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('refuses the selected line when its change block gains another line', async () => {
    const store = readyStore()
    commands.stageHunk.mockResolvedValueOnce({ status: 'error', error: STALE_ERROR })
    const refreshed = editedFile(FRESH_ID)
    const hunk = refreshed.hunks[0]!
    const addition = { ...hunk.lines[2]!, content: 'another change\n', rawContent: [110] }
    hunk.header = '@@ -8,3 +8,4 @@'
    hunk.newLines += 1
    hunk.lines = [...hunk.lines.slice(0, 2), addition, ...hunk.lines.slice(2).map(line =>
      line.newLineno === null ? line : { ...line, newLineno: line.newLineno + 1 })]
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [refreshed] })

    await store.mutateHunk('opaque-selection', 'stage', null, { kind: 'lines', lineIndices: [2] })

    expect(commands.stageHunk).toHaveBeenCalledTimes(1)
    expect(commands.stageHunk).toHaveBeenCalledWith('/repo', { id: 'opaque-selection', lines: { kind: 'lines', lineIndices: [2] } })
    expect(store.stagingError).toEqual({ code: STALE_HUNK_ERROR_CODE,
      message: STALE_HUNK_COPY[STALE_HUNK_REASON.hunkChanged](diffFile.newPath ?? '') })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe(STALE_HUNK_ERROR_CODE)
    expect(useMessagesStore().items[0]?.text).toBe(store.stagingError?.message)
  })

  it('never stages a selected line from an unrelated hunk after the source line changes', async () => {
    const store = readyStore()
    commands.stageHunk.mockResolvedValue({ status: 'error', error: STALE_ERROR })
    const edited = editedFile('edited-selection', 'rewritten\n')
    const unrelated = { ...mixedHunk, oldStart: 40, newStart: 40,
      selection: { id: 'unrelated-selection', lines: { kind: 'wholeHunk' as const } } }
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [{ ...edited, hunks: [...edited.hunks, unrelated] }] })

    await store.mutateHunk('opaque-selection', 'stage', null, { kind: 'lines', lineIndices: [2] })

    expect(commands.stageHunk).toHaveBeenCalledTimes(1)
    expect(store.stagingError).toEqual({ code: STALE_HUNK_ERROR_CODE,
      message: STALE_HUNK_COPY[STALE_HUNK_REASON.hunkChanged](diffFile.newPath ?? '') })
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('retries a stale discard against the refreshed hunk', async () => {
    const store = readyStore()
    commands.discardHunk.mockResolvedValueOnce({ status: 'error', error: STALE_ERROR })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [editedFile(FRESH_ID)] })
    store.requestDiscard('opaque-selection')

    await store.confirmDiscard()

    expect(commands.discardHunk).toHaveBeenCalledTimes(2)
    expect(commands.discardHunk).toHaveBeenLastCalledWith('/repo', { id: FRESH_ID, lines: { kind: 'wholeHunk' } })
    expect(store.stagingError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('reports a specific reason when the hunk itself was edited', async () => {
    const store = readyStore()
    commands.stageHunk.mockResolvedValue({ status: 'error', error: STALE_ERROR })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [editedFile(FRESH_ID, 'rewritten\n')] })

    await store.mutateHunk('opaque-selection', 'stage')

    expect(commands.stageHunk).toHaveBeenCalledTimes(1)
    expect(store.stagingError).toEqual({ code: STALE_HUNK_ERROR_CODE,
      message: STALE_HUNK_COPY[STALE_HUNK_REASON.hunkChanged](diffFile.newPath ?? '') })
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('surfaces a selection that stays stale after the one retry', async () => {
    const store = readyStore()
    commands.stageHunk.mockResolvedValue({ status: 'error', error: STALE_ERROR })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [editedFile(FRESH_ID)] })

    await store.mutateHunk('opaque-selection', 'stage')

    expect(commands.stageHunk).toHaveBeenCalledTimes(2)
    expect(store.stagingError?.message).toBe(STALE_HUNK_COPY[STALE_HUNK_REASON.persistent](diffFile.newPath ?? ''))
  })

  it('does not retry an unrelated staging error', async () => {
    const store = readyStore()
    commands.stageHunk.mockResolvedValue({ status: 'error', error: { code: 'staging', message: 'index locked' } })

    await store.mutateHunk('opaque-selection', 'stage')

    expect(commands.stageHunk).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
  })
})

describe('NGG-2057 busy repository lease', () => {
  it.each(['returned', 'rejected'] as const)('keeps a %s busy status refresh after staging in Background jobs', async outcome => {
    const store = readyStore()
    if (outcome === 'returned') commands.getRepositoryStatus.mockResolvedValue({ status: 'error', error: BUSY_ERROR })
    else commands.getRepositoryStatus.mockRejectedValue(BUSY_ERROR)

    expect(await store.mutateFile('after.ts', 'stage')).toBe(true)

    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(store.stagingError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    const failures = useBackgroundTasksStore().failures
    expect(failures).toHaveLength(1)
    expect(failures[0]?.message).toBe(BUSY_ERROR.message)
    expect(failures[0]?.retry).not.toBeNull()
  })

  it.each(['list', 'file'] as const)('retries a busy stale diff %s read without a staging failure', async kind => {
    const store = readyStore()
    const read = kind === 'list' ? commands.listDiffFiles : commands.getDiffFile
    let readsBeforeFreshApply = 0
    commands.stageHunk.mockImplementation(async (_repo: string, selection: { id: string }) => {
      if (selection.id !== FRESH_ID) return { status: 'error', error: STALE_ERROR }
      readsBeforeFreshApply = read.mock.calls.length
      return { status: 'ok', data: null }
    })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [editedFile(FRESH_ID)] })
    for (let attempt = 0; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      read.mockResolvedValueOnce({ status: 'error', error: BUSY_ERROR })
    }

    await store.mutateHunk('opaque-selection', 'stage')

    expect(readsBeforeFreshApply).toBe(TRANSIENT_READ_RETRY.attempts + 1)
    expect(commands.stageHunk).toHaveBeenCalledTimes(3)
    expect(commands.stageHunk).toHaveBeenLastCalledWith('/repo', { id: FRESH_ID, lines: { kind: 'wholeHunk' } })
    expect(store.stagingError).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps an exhausted stale diff busy lease in Background jobs', async () => {
    const store = readyStore()
    commands.stageHunk.mockResolvedValue({ status: 'error', error: STALE_ERROR })
    commands.listDiffFiles.mockResolvedValue({ status: 'error', error: BUSY_ERROR })

    await store.mutateHunk('opaque-selection', 'stage')

    expect(commands.stageHunk).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts ** 2)
    expect(store.stagingError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toMatchObject([{ message: STAGING_COPY.leaseBusy }])
  })

  it('retries a busy lease and succeeds without any failure', async () => {
    const store = readyStore()
    commands.stageHunk.mockResolvedValueOnce({ status: 'error', error: BUSY_ERROR })

    const pending = store.mutateHunk('opaque-selection', 'stage')
    await flushPromises()
    const waiting = useBackgroundTasksStore().running
    expect(waiting).toHaveLength(1)
    expect(waiting[0]?.detail).toBe(STAGING_COPY.waitingForLease)
    expect(useMessagesStore().items).toHaveLength(0)
    await pending

    expect(commands.stageHunk).toHaveBeenCalledTimes(2)
    expect(store.stagingError).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('reports an exhausted busy lease as a retryable Background job', async () => {
    const store = readyStore()
    commands.stageFile.mockResolvedValue({ status: 'error', error: BUSY_ERROR })

    expect(await store.mutateFile('after.ts', 'stage')).toBe(false)

    expect(commands.stageFile).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(store.stagingError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    const failures = useBackgroundTasksStore().failures
    expect(failures).toHaveLength(1)
    expect(failures[0]?.message).toBe(STAGING_COPY.leaseBusy)
    expect(failures[0]?.retry).not.toBeNull()
  })

  it('keeps a rejected busy lease in Background jobs', async () => {
    const store = readyStore()
    commands.stageFile.mockRejectedValue(BUSY_ERROR)

    expect(await store.mutateFile('after.ts', 'stage')).toBe(false)

    expect(commands.stageFile).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(store.stagingError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    const failures = useBackgroundTasksStore().failures
    expect(failures).toHaveLength(1)
    expect(failures[0]?.message).toBe(STAGING_COPY.leaseBusy)
    expect(failures[0]?.retry).not.toBeNull()
  })

  it('keeps an exhausted busy lease specific in a file staging batch', async () => {
    const workspace = useWorkspaceStore()
    const owner = workspace.openRepositoryTab('/repo')
    workspace.activateTab(owner)
    const store = readyStore()
    commands.stageFile.mockResolvedValue({ status: 'error', error: BUSY_ERROR })

    await store.mutateFiles(['after.ts'], 'stage')

    expect(commands.stageFile).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(store.stagingError).toBeNull()
    expect(store.stagingBatch.failures).toEqual([{ path: 'after.ts', message: STAGING_COPY.leaseBusy }])
    expect(useMessagesStore().items).toHaveLength(0)
    const failures = useBackgroundTasksStore().failures
    expect(failures).toHaveLength(1)
    expect(failures[0]?.message).toBe(STAGING_COPY.failureDetail('after.ts', STAGING_COPY.leaseBusy))
    expect(failures[0]?.retry).not.toBeNull()
  })
})
