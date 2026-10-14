import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import { summaries } from '@/stores/__tests__/lazyDiffFixtures'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import type { DiffFile, DiffFileSummary, IpcError, RepositoryStatus, Result } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listDiffFiles: vi.fn(), getDiffFile: vi.fn(), cancelJob: vi.fn(), stageHunk: vi.fn(),
  getRepositoryStatus: vi.fn(), getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryChangeToken: vi.fn(),
  issueJobSequence: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

function body(path: string): DiffFile {
  return { ...diffFile, oldPath: path, newPath: path,
    hunks: diffFile.hunks.map(hunk => ({ ...hunk, selection: { id: `selection:${path}`, lines: { kind: 'wholeHunk' } } })) }
}
function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: Error) => void
  const promise = new Promise<T>((success, failure) => { resolve = success; reject = failure })
  return { promise, resolve, reject }
}
function openStore() {
  const store = useRepositoryStore()
  store.$patch({ repoPath: '/repo', loadState: 'ready', commitGraph: [childCommit, rootCommit] })
  return store
}

let jobSequence = 0

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  jobSequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: {} })
  commands.getDiffFile.mockImplementation(async (_repo, _target, path: string) => ({ status: 'ok', data: body(path) }))
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: childCommit.sha })
})

describe('NGG-135 selected-file diff loading', () => {
  it('completes a hunk mutation before its full status and diff scans settle', async () => {
    const file = body('first')
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([file]) })
    const store = openStore()
    await store.loadDiff()
    const status = deferred<Result<RepositoryStatus, IpcError>>()
    const listing = deferred<Result<DiffFileSummary[], IpcError>>()
    commands.getRepositoryStatus.mockReturnValueOnce(status.promise)
    commands.listDiffFiles.mockReturnValueOnce(listing.promise)
    commands.stageHunk.mockResolvedValue({ status: 'ok', data: null })

    await store.mutateHunk('selection:first', 'stage')

    expect(commands.stageHunk).toHaveBeenCalledOnce()
    expect(store.status).toBeNull()
    expect(store.diffLoadState).toBe('loading')
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.length).toBeGreaterThanOrEqual(2)
    expect(tasks.tasks.map(task => task.kind)).toContain('refresh')
    expect(tasks.tasks.map(task => task.kind)).toContain('diff')
    status.resolve({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
    listing.resolve({ status: 'ok', data: summaries([file]) })
    await flushPromises()
    expect(store.diffLoadState).toBe('ready')
    expect(store.status).not.toBeNull()
    expect(tasks.tasks).toHaveLength(0)
  })

  it.each(['working', 'history'] as const)('keeps a large %s summary collection separate from one hydrated body', async kind => {
    const entries: DiffFileSummary[] = Array.from({ length: 5_000 }, (_, index) => ({ oldPath: `file-${index}.txt`, newPath: `file-${index}.txt`, status: 'modified' }))
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: entries })
    const store = openStore()
    if (kind === 'working') await store.loadDiff()
    else await store.selectCommit(childCommit.sha)
    const collection = kind === 'working' ? store.diffFileSummaries : store.commitDiffFileSummaries
    expect(collection).toHaveLength(entries.length)
    expect(collection.length).toBeGreaterThan(1_000)
    expect(collection.every(entry => !('hunks' in entry))).toBe(true)
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    if (kind === 'working') await store.selectDiffPath('file-4999.txt')
    else await store.selectPath('file-4999.txt')
    const cached = kind === 'working' ? store.diffFiles : store.commitDiffFiles
    expect(cached).toHaveLength(1)
    expect(cached[0]?.newPath).toBe('file-4999.txt')
    expect(commands.getDiffFile).toHaveBeenCalledTimes(2)
  })

  it.each(['success', 'error', 'rejection'] as const)('ignores stale selected-file %s without changing the newer selection', async outcome => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([body('first'), body('second')]) })
    const store = openStore()
    await store.loadDiff()
    const old = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(old.promise)
    const pending = store.selectDiffPath('first')
    await flushPromises()
    const current = store.selectDiffPath('second')
    if (outcome === 'success') old.resolve({ status: 'ok', data: body('first') })
    else if (outcome === 'error') old.resolve({ status: 'error', error: { code: 'diff', message: 'obsolete' } })
    else old.reject(new Error('obsolete'))
    await Promise.all([pending, current])
    expect(store.diffFiles).toHaveLength(1)
    expect(store.workingDiffPath).toBe('second')
    expect(store.diffFiles[0]?.newPath).toBe('second')
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffError).toBeNull()
  })

  it('preserves a newer file choice made while summaries are refreshing', async () => {
    const entries = summaries([body('first'), body('second')])
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: entries })
    const store = openStore()
    await store.loadDiff()
    const pending = deferred<Result<DiffFileSummary[], IpcError>>()
    commands.listDiffFiles.mockReturnValueOnce(pending.promise)
    const refreshing = store.loadDiff(true)
    const selected = store.selectDiffPath('second')
    pending.resolve({ status: 'ok', data: entries })
    await Promise.all([refreshing, selected])
    expect(store.diffFileSummaries).toHaveLength(2)
    expect(store.workingDiffPath).toBe('second')
    expect(store.diffFiles).toHaveLength(1)
    expect(store.diffFiles[0]?.newPath).toBe('second')
  })

  it.each([
    ['working', 'response'], ['working', 'rejection'],
    ['history', 'response'], ['history', 'rejection'],
  ] as const)('names the selected file in a %s %s failure', async (kind, outcome) => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([body('large/vendor.js')]) })
    if (outcome === 'response') commands.getDiffFile.mockResolvedValue({ status: 'error', error: { code: 'diff', message: 'payload budget exceeded' } })
    else commands.getDiffFile.mockRejectedValue(new Error('connection closed'))
    const store = openStore()
    if (kind === 'working') await store.loadDiff()
    else await store.selectCommit(childCommit.sha)
    const error = kind === 'working' ? store.diffError : store.commitDiffError
    const collection = kind === 'working' ? store.diffFileSummaries : store.commitDiffFileSummaries
    expect(collection).toHaveLength(1)
    expect(error).toEqual({ code: outcome === 'response' ? 'diff' : 'ipc',
      message: `large/vendor.js: ${outcome === 'response' ? 'payload budget exceeded' : 'connection closed'}` })
  })

  it.each(['response', 'rejection', 'validation'] as const)('publishes each failed working-file hydration %s attempt once', async outcome => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([body('wanted')]) })
    if (outcome === 'response') commands.getDiffFile.mockResolvedValue({ status: 'error', error: { code: 'diff', message: 'Body unavailable' } })
    else if (outcome === 'rejection') commands.getDiffFile.mockRejectedValue(new Error('Body unavailable'))
    else commands.getDiffFile.mockResolvedValue({ status: 'ok', data: body('other') })
    const store = openStore()
    const messages = useMessagesStore()

    await store.loadDiff()
    expect(store.diffError).not.toBeNull()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)

    await store.selectDiffPath('wanted')
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(2)
  })

  it('keeps the mounted diff hydration task from publishing the store failure twice', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([body('wanted')]) })
    commands.getDiffFile.mockResolvedValue({ status: 'error', error: { code: 'diff', message: 'Body unavailable' } })
    const store = openStore()
    const panel = mount(GcRepositoryDiffPanel, { props: {
      path: 'wanted', repoPath: '/repo', comparison: 'Working tree to index', focused: false,
      hydrationStatus: { state: true, error: null },
    } })

    await store.loadDiff()
    await panel.setProps({ hydrationStatus: { state: false, error: store.diffError?.message ?? null } })
    await flushPromises()

    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe(store.diffError?.message)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    panel.unmount()
  })

  it('rejects a hydrated file with a different path and keeps its summary selectable', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([body('wanted')]) })
    commands.getDiffFile.mockResolvedValue({ status: 'ok', data: body('other') })
    const store = openStore()
    await store.loadDiff()
    expect(store.diffFileSummaries).toHaveLength(1)
    expect(store.diffFiles).toHaveLength(0)
    expect(store.diffError?.code).toBe('validation')
    commands.getDiffFile.mockResolvedValue({ status: 'ok', data: body('wanted') })
    await store.selectDiffPath('wanted')
    expect(store.diffFiles).toHaveLength(1)
    expect(store.diffLoadState).toBe('ready')
  })

  it('keeps an in-flight selected body bound to its original tab and invalidates it on repository reload', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([body('wanted')]) })
    const pendingBody = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(pendingBody.promise)
    const store = openStore()
    store.registerTab('first')
    store.registerTab('second')
    const pending = store.loadDiff()
    await flushPromises()
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    store.activateTab('second')
    store.repoPath = '/other'
    pendingBody.resolve({ status: 'ok', data: body('wanted') })
    await pending
    expect(store.diffFiles).toHaveLength(0)
    expect(store.tabStates.first?.diffFiles).toHaveLength(1)
    store.activateTab('first')
    const stale = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(stale.promise)
    const selected = store.selectDiffPath('wanted')
    await store.loadRepository('/replacement')
    stale.resolve({ status: 'ok', data: body('wanted') })
    await selected
    expect(store.repoPath).toBe('/replacement')
    expect(store.diffFiles).toHaveLength(0)
    expect(store.diffFileSummaries).toHaveLength(0)
    expect(store.diffLoadState).toBe('idle')
  })

  it('stages only the hydrated selected hunk and rehydrates that selection after mutation', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([body('first'), body('second')]) })
    commands.stageHunk.mockResolvedValue({ status: 'ok', data: null })
    const store = openStore()
    await store.loadDiff()
    await store.selectDiffPath('second')
    await store.mutateHunk('selection:first', 'stage')
    expect(commands.stageHunk).not.toHaveBeenCalled()
    await store.mutateHunk('selection:second', 'stage')
    expect(commands.stageHunk).toHaveBeenCalledTimes(1)
    expect(commands.stageHunk).toHaveBeenCalledWith('/repo', { id: 'selection:second', lines: { kind: 'wholeHunk' } })
    await vi.waitFor(() => expect(store.diffFiles).toHaveLength(1))
    expect(store.diffFiles[0]?.newPath).toBe('second')
    expect(store.diffFileSummaries).toHaveLength(2)
  })
})
