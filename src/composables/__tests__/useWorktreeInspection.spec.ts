import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { customRef, defineComponent, nextTick } from 'vue'

import { DIFF_VALIDATION } from '@/constants/diffValidation'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { useWorktreeInspection } from '@/composables/useWorktreeInspection'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'
import type { WorktreeRow } from '@/composables/useWorktrees'
import type { DiffFile, IpcError, Result } from '@/types/generated/bindings'

const { listDiffFiles, getDiffFile, getDiffFileStats, getWorktreeState } = vi.hoisted(() => ({ listDiffFiles: vi.fn(), getDiffFile: vi.fn(), getDiffFileStats: vi.fn(), getWorktreeState: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { listDiffFiles, getDiffFile, getDiffFileStats, getWorktreeState } }))
enableAutoUnmount(afterEach)
beforeEach(() => { listDiffFiles.mockReset(); getDiffFileStats.mockReset(); getDiffFileStats.mockImplementation((_repo: string, _target: unknown, paths: string[]) => Promise.resolve({ status: 'ok', data: paths.map(path => ({ kind: 'ready', path, additions: 1, deletions: 0, binary: false })) })); getDiffFile.mockReset(); getDiffFile.mockImplementation((_repo: string, _target: unknown, path: string) => Promise.resolve({ status: 'ok', data: path === 'after.ts' ? diffFile : { ...diffFile, oldPath: path, newPath: path } })); getWorktreeState.mockReset(); localStorage.clear() })
const tree = { path: '/worktree', branchName: 'feature', headOid: 'sha', locked: false, lockReason: null, prunable: false }
function row(): WorktreeRow {
  return { worktree: tree, state: { worktree: tree, isCurrent: false,
    status: { head: 'feature', headSha: 'sha', detached: false, entries: [{ path: 'after.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' }] } }, error: null }
}
function setup() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const store = useRepositoryStore()
  store.$patch({ repoPath: '/repo', worktreeRows: [row()] })
  let inspection!: ReturnType<typeof useWorktreeInspection>
  mount(defineComponent({ setup() { inspection = useWorktreeInspection(); return () => null } }), { global: { plugins: [pinia] } })
  return { store, inspection }
}
function deferred() {
  let resolve!: (result: Result<DiffFile[], IpcError>) => void
  const promise = new Promise<Result<DiffFile[], IpcError>>(done => { resolve = done })
  return { resolve, promise }
}

describe('worktree inspection', () => {
  it('falls back to the main worktree when the selected worktree disappears', async () => {
    const { store, inspection } = setup()
    const refresh = vi.spyOn(store, 'loadWorktrees').mockResolvedValue(undefined)
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    await inspection.inspect(tree.path)
    expect(inspection.path.value).toBe(tree.path)
    store.worktreeRows = []
    store.worktreeLoadState = 'ready'
    await nextTick()
    expect(inspection.path.value).toBeNull()
    expect(store.repoPath).toBe('/repo')
    expect(refresh).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

  it('refreshes the worktree list after a missing-worktree diff response without publishing a failure', async () => {
    const { store, inspection } = setup()
    const refresh = vi.spyOn(store, 'loadWorktrees').mockResolvedValue(undefined)
    listDiffFiles.mockResolvedValue({ status: 'error', error: {
      code: 'worktree_not_a_working_tree', message: 'Worktree was removed',
    } })
    await inspection.inspect(tree.path)
    await nextTick()
    expect(inspection.path.value).toBeNull()
    expect(store.repoPath).toBe('/repo')
    expect(refresh).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

  it('loads deferred status only for the inspected worktree before choosing its diff', async () => {
    const { store, inspection } = setup()
    const expected = row().state
    store.worktreeRows[0].state = null
    getWorktreeState.mockResolvedValue({ status: 'ok', data: expected })
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    expect(getWorktreeState).not.toHaveBeenCalled()
    await inspection.inspect('/worktree')
    expect(getWorktreeState).toHaveBeenCalledOnce()
    expect(getWorktreeState).toHaveBeenCalledWith('/repo', '/worktree')
    expect(listDiffFiles).toHaveBeenCalledWith('/worktree', { kind: 'workdirToIndex' }, null)
    expect(store.worktreeRows[0].state).toEqual(expected)
    expect(inspection.error.value).toBeNull()
  })
  it('publishes one message for a missing deferred worktree state', async () => {
    const { store, inspection } = setup()
    store.worktreeRows[0].state = null
    vi.spyOn(store, 'loadWorktrees').mockResolvedValue(undefined)
    getWorktreeState.mockResolvedValue({ status: 'error', error: {
      code: 'worktree_not_a_working_tree', message: 'Worktree was removed',
    } })
    await inspection.inspect('/worktree')
    await nextTick()
    expect(getWorktreeState).toHaveBeenCalledOnce()
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe('Worktree was removed')
  })
  it('reads a known checkout without changing the active repository or staging', async () => {
    const { store, inspection } = setup()
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await inspection.inspect('/worktree')
    expect(listDiffFiles).toHaveBeenCalledWith('/worktree', { kind: 'workdirToIndex' }, null)
    expect(inspection.files.value.length).toBeGreaterThan(0)
    expect(inspection.selectedFile.value).toEqual(diffFile)
    expect(store.repoPath).toBe('/repo')
    expect(store.diffFiles).toEqual([])
    expect(store.stagingPending).toEqual({})
  })
  it('publishes one message when a diff listing fails', async () => {
    const { store, inspection } = setup()
    listDiffFiles.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Diff unavailable' } })
    await inspection.inspect('/worktree')
    expect(inspection.error.value?.message).toBe('Diff unavailable')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe('Diff unavailable')
    expect(useMessagesStore().items[0]?.failure?.repository).toBe('/repo')
    store.$patch({ repoPath: '/other', loadGeneration: store.loadGeneration + 1 })
    await nextTick()
    const published = useMessagesStore().items.filter(item => item.text === 'Diff unavailable')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })
  it.each(['returned', 'rejected'] as const)('leaves a %s superseded list unloaded until the next result', async outcome => {
    const { inspection } = setup()
    const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older list was superseded' }
    if (outcome === 'returned') listDiffFiles.mockResolvedValueOnce({ status: 'error', error: failure })
    else listDiffFiles.mockRejectedValueOnce(failure)
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [diffFile] })

    await inspection.inspect('/worktree')
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(inspection.loadedFor.value).toBeNull()
    expect(inspection.entries.value).toEqual([])
    expect(inspection.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)

    await inspection.load()
    expect(listDiffFiles).toHaveBeenCalledTimes(2)
    expect(inspection.loadedFor.value).not.toBeNull()
    expect(inspection.entries.value).toHaveLength(1)
    expect(inspection.selectedFile.value).toEqual(diffFile)
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it.each(['returned', 'rejected'] as const)('preserves a loaded list after a %s superseded refresh', async outcome => {
    const { inspection } = setup()
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [diffFile] })
    await inspection.inspect('/worktree')
    const previousEntries = inspection.entries.value
    const previousFile = inspection.selectedFile.value
    const previousScope = inspection.loadedFor.value
    const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older refresh was superseded' }
    if (outcome === 'returned') listDiffFiles.mockResolvedValueOnce({ status: 'error', error: failure })
    else listDiffFiles.mockRejectedValueOnce(failure)

    await inspection.load(true)

    expect(listDiffFiles).toHaveBeenCalledTimes(2)
    expect(previousScope).not.toBeNull()
    expect(inspection.loadedFor.value).toBe(previousScope)
    expect(inspection.entries.value).toBe(previousEntries)
    expect(inspection.selectedFile.value).toBe(previousFile)
    expect(inspection.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it.each(['missing', 'unavailable'] as const)('refuses a %s worktree before IPC', async mode => {
    const { store, inspection } = setup()
    if (mode === 'unavailable') {
      store.worktreeRows[0].state = null
      store.worktreeRows[0].error = { code: 'worktree', message: 'Worktree is unavailable' }
    }
    await inspection.inspect(mode === 'missing' ? '/unknown' : '/worktree')
    expect(listDiffFiles).not.toHaveBeenCalled()
    expect(getWorktreeState).not.toHaveBeenCalled()
    expect(inspection.path.value).toBeNull()
  })
  it('refuses a prunable worktree before IPC', async () => {
    const { store, inspection } = setup()
    const prunableTree = { ...tree, prunable: true }
    store.worktreeRows[0].worktree = prunableTree
    store.worktreeRows[0].state = { ...row().state!, worktree: prunableTree }
    await inspection.inspect('/worktree')
    expect(listDiffFiles).not.toHaveBeenCalled()
    expect(getWorktreeState).not.toHaveBeenCalled()
    expect(inspection.path.value).toBeNull()
  })
  it.each(['reload', 'removed', 'close'] as const)('rejects stale results after %s', async action => {
    const { store, inspection } = setup()
    const pending = deferred()
    listDiffFiles.mockReturnValue(pending.promise)
    const load = inspection.inspect('/worktree')
    if (action === 'reload') store.loadGeneration += 1
    else if (action === 'removed') store.worktreeRows = []
    else inspection.close()
    await nextTick()
    pending.resolve({ status: 'ok', data: [diffFile] })
    await load
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(inspection.files.value).toEqual([])
    expect(inspection.loading.value).toBe(false)
  })
  it('rejects a response that arrives after a switch away and back to the same tab', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const store = useRepositoryStore()
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', worktreeRows: [row()] })
    store.registerTab('tab-b')
    const tabB = store.tabStates['tab-b']
    if (tabB === undefined) throw new Error('Missing parked tab-b state')
    tabB.repoPath = '/repo'
    tabB.worktreeRows = [row()]
    let inspection!: ReturnType<typeof useWorktreeInspection>
    mount(defineComponent({ setup() { inspection = useWorktreeInspection(); return () => null } }), { global: { plugins: [pinia] } })

    const pending = deferred()
    listDiffFiles.mockReturnValue(pending.promise)
    const load = inspection.inspect('/worktree')
    await nextTick()
    store.activateTab('tab-b')
    store.activateTab('tab-a')
    pending.resolve({ status: 'ok', data: [diffFile] })
    await load

    expect(inspection.files.value).toEqual([])
    expect(inspection.loading.value).toBe(false)
  })
  it('rejects a response whose continuation is already queued when a tab switch changes the epoch', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const store = useRepositoryStore()
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', worktreeRows: [row()] })
    store.registerTab('tab-b')
    const tabB = store.tabStates['tab-b']
    if (tabB === undefined) throw new Error('Missing parked tab-b state')
    tabB.repoPath = '/repo'
    tabB.worktreeRows = [row()]
    let inspection!: ReturnType<typeof useWorktreeInspection>
    mount(defineComponent({ setup() { inspection = useWorktreeInspection(); return () => null } }), { global: { plugins: [pinia] } })

    const pending = deferred()
    listDiffFiles.mockReturnValue(pending.promise)
    const load = inspection.inspect('/worktree')
    await nextTick()
    pending.resolve({ status: 'ok', data: [diffFile] })
    store.activateTab('tab-b')
    store.activateTab('tab-a')
    await load

    expect(inspection.files.value).toEqual([])
    expect(inspection.loading.value).toBe(false)
  })
  it('keeps the newer comparison when responses finish out of order', async () => {
    const { inspection } = setup()
    const old = deferred()
    listDiffFiles.mockReturnValueOnce(old.promise).mockResolvedValueOnce({ status: 'ok', data: [] })
    const first = inspection.inspect('/worktree')
    inspection.comparison.value = 'indexToHead'
    await inspection.load()
    old.resolve({ status: 'ok', data: [diffFile] })
    await first
    expect(listDiffFiles).toHaveBeenCalledTimes(2)
    expect(inspection.comparison.value).toBe('indexToHead')
    expect(inspection.files.value).toEqual([])
  })
  it('keeps the same selected body and counts visible while refreshed metadata and body are pending', async () => {
    const { store, inspection } = setup()
    const unchangedEntry = { ...diffFile, identity: 'after-content' }
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [unchangedEntry] })
    await inspection.inspect('/worktree')
    const previousFile = inspection.selectedFile.value
    const previousCounts = inspection.counts.stats.value
    const listing = deferred()
    listDiffFiles.mockReturnValueOnce(listing.promise)
    let resolveBody!: (result: Result<DiffFile, IpcError>) => void
    getDiffFile.mockReturnValueOnce(new Promise<Result<DiffFile, IpcError>>(resolve => { resolveBody = resolve }))
    store.worktreeGeneration += 1
    expect(inspection.counts.stats.value).toBe(previousCounts)
    expect(inspection.counts.updating.value.has('after.ts')).toBe(true)
    const refresh = inspection.load(true)
    expect(inspection.selectedFile.value).toBe(previousFile)
    expect(inspection.counts.stats.value).toBe(previousCounts)
    listing.resolve({ status: 'ok', data: [unchangedEntry] })
    await flushPromises()
    expect(getDiffFile).toHaveBeenCalledTimes(2)
    expect(inspection.selectedFile.value).toBe(previousFile)
    expect(inspection.loading.value).toBe(true)
    expect(inspection.counts.stats.value['after.ts']).toBe(previousCounts['after.ts'])
    const changed = { ...diffFile, binary: true, hunks: [] }
    resolveBody({ status: 'ok', data: changed })
    await refresh
    expect(inspection.selectedFile.value).toEqual(changed)
    expect(inspection.loading.value).toBe(false)
    expect(inspection.counts.stats.value['after.ts']).toMatchObject({ binary: true, additions: 0, deletions: 0 })
    expect(inspection.counts.updating.value.has('after.ts')).toBe(false)
  })
  it('clears a retained body when its refreshed body fails and keeps the file list usable', async () => {
    const { inspection } = setup()
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await inspection.inspect('/worktree')
    getDiffFile.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'File is unavailable' } })
    await inspection.load(true)
    expect(inspection.files.value).toEqual([])
    expect(inspection.entries.value).toHaveLength(1)
    expect(inspection.error.value?.message).toContain('after.ts')
    await inspection.selectFile('after.ts')
    expect(inspection.selectedFile.value).toEqual(diffFile)
    expect(inspection.error.value).toBeNull()
  })
  it('does not retain a previous comparison body or counts when refresh requests preservation', async () => {
    const { inspection } = setup()
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [diffFile] })
    await inspection.inspect('/worktree')
    const listing = deferred()
    listDiffFiles.mockReturnValueOnce(listing.promise)
    inspection.comparison.value = 'indexToHead'
    const refresh = inspection.load(true)
    expect(inspection.selectedFile.value).toBeUndefined()
    expect(inspection.counts.stats.value).toEqual({})
    listing.resolve({ status: 'ok', data: [] })
    await refresh
    expect(inspection.files.value).toEqual([])
  })
  it('applies refreshed metadata and resumes counts after the user selects another file during the refresh', async () => {
    const { inspection } = setup()
    const second = { ...diffFile, newPath: 'second.ts', oldPath: 'second.ts' }
    const added = { ...diffFile, newPath: 'added.ts', oldPath: null }
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [diffFile, second] })
    await inspection.inspect('/worktree')
    const pending = deferred()
    listDiffFiles.mockReturnValueOnce(pending.promise)
    const refresh = inspection.load(true)
    expect(inspection.entries.value).toHaveLength(2)
    await inspection.selectFile('second.ts')
    expect(inspection.selectedFile.value).toEqual(second)
    expect(inspection.loading.value).toBe(true)
    pending.resolve({ status: 'ok', data: [second, added] })
    await refresh
    await new Promise<void>(resolve => setTimeout(resolve, 0))
    expect(inspection.entries.value.map(entry => entry.newPath)).toEqual(['second.ts', 'added.ts'])
    expect(inspection.selectedPath.value).toBe('second.ts')
    expect(inspection.selectedFile.value).toEqual(second)
    expect(inspection.loading.value).toBe(false)
    expect(getDiffFileStats).toHaveBeenCalledWith('/worktree', { kind: 'workdirToIndex' }, ['added.ts'])
    expect(inspection.counts.stats.value['added.ts']).toMatchObject({ kind: 'ready', additions: 1, deletions: 0 })
  })
  it('invalidates a pending file body when refreshed metadata becomes empty', async () => {
    const { inspection } = setup()
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [diffFile] })
    await inspection.inspect('/worktree')
    const listing = deferred()
    listDiffFiles.mockReturnValueOnce(listing.promise)
    const refresh = inspection.load(true)
    let resolve!: (result: Result<DiffFile, IpcError>) => void
    getDiffFile.mockReturnValueOnce(new Promise<Result<DiffFile, IpcError>>(done => { resolve = done }))
    const selected = inspection.selectFile('after.ts')
    listing.resolve({ status: 'ok', data: [] })
    await refresh
    expect(inspection.loading.value).toBe(false)
    resolve({ status: 'ok', data: diffFile })
    await selected
    expect(inspection.entries.value).toEqual([])
    expect(inspection.files.value).toEqual([])
    expect(inspection.selectedPath.value).toBeNull()
    expect(inspection.counts.stats.value).toEqual({})
  })
  it('reports a refresh invalidating an inspection during cooperative validation', async () => {
    const { store, inspection } = setup()
    const hunk = diffFile.hunks[0]
    const line = { ...hunk.lines[0], rawContent: Array<number>(DIFF_VALIDATION.workPerYield * 2).fill(97) }
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    getDiffFile.mockResolvedValue({ status: 'ok', data: { ...diffFile, hunks: [{ ...hunk, lines: [line] }] } })
    const refresh = new Promise<void>(resolve => setTimeout(() => { store.worktreeGeneration += 1; resolve() }, 0))
    await inspection.inspect('/worktree')
    await refresh
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(inspection.path.value).toBeNull()
    expect(inspection.files.value).toEqual([])
    expect(inspection.loading.value).toBe(false)
  })

})

function tabbedInspection() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const workspace = useWorkspaceStore()
  const store = useRepositoryStore()
  const first = workspace.openRepositoryTab('/repo')
  store.$patch({ repoPath: '/repo', worktreeRows: [row()] })
  const second = workspace.openRepositoryTab('/other')
  store.$patch({ repoPath: '/other', worktreeRows: [row()] })
  workspace.activateTab(first)
  let inspection!: ReturnType<typeof useWorktreeInspection>
  mount(defineComponent({ setup() { inspection = useWorktreeInspection(); return () => null } }), { global: { plugins: [pinia] } })
  return { workspace, store, first, second, inspection }
}

describe('tab-scoped worktree inspection', () => {
  it('restores a saved staged comparison and file after hydrating lazy worktree status', async () => {
    const { inspection, store } = tabbedInspection()
    store.worktreeRows[0].state = null
    const selected = { ...diffFile, newPath: 'selected.ts', oldPath: 'selected.ts' }
    getWorktreeState.mockResolvedValue({ status: 'ok', data: row().state })
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, selected] })
    await inspection.inspect('/worktree', { comparison: 'indexToHead', selectedPath: 'selected.ts' })
    expect(getWorktreeState).toHaveBeenCalledWith('/repo', '/worktree')
    expect(listDiffFiles).toHaveBeenCalledWith('/worktree', { kind: 'indexToHead' }, null)
    expect(inspection.entries.value).toHaveLength(2)
    expect(inspection.files.value).toHaveLength(1)
    expect(inspection.selectedFile.value).toEqual(selected)
    expect(inspection.comparison.value).toBe('indexToHead')
  })

  it('preserves independent inspection selections and comparisons across A to B to A', async () => {
    const { workspace, first, second, inspection } = tabbedInspection()
    const selected = { ...diffFile, newPath: 'selected.ts', oldPath: 'selected.ts' }
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, selected] })
    await inspection.inspect('/worktree', { comparison: 'indexToHead', selectedPath: 'selected.ts' })
    workspace.activateTab(second)
    await nextTick()
    expect(inspection.path.value).toBeNull()
    await inspection.inspect('/worktree')
    expect(inspection.selectedPath.value).toBe('after.ts')
    expect(inspection.comparison.value).toBe('workdirToIndex')
    workspace.activateTab(first)
    await nextTick()
    expect(inspection.path.value).toBe('/worktree')
    expect(inspection.entries.value).toHaveLength(2)
    expect(inspection.files.value).toHaveLength(1)
    expect(inspection.selectedFile.value).toEqual(selected)
    expect(inspection.comparison.value).toBe('indexToHead')
    expect(workspace.inspectionViewFor(second)?.selectedPath).toBe('after.ts')
    expect(listDiffFiles).toHaveBeenCalledTimes(2)
  })

  it('resumes a parked pending refresh without replacing its chosen staged comparison or file', async () => {
    const { workspace, first, second, inspection } = tabbedInspection()
    const selected = { ...diffFile, newPath: 'selected.ts', oldPath: 'selected.ts' }
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, selected] })
    await inspection.inspect('/worktree', { comparison: 'indexToHead', selectedPath: 'selected.ts' })
    const pending = deferred()
    listDiffFiles.mockReturnValueOnce(pending.promise)
    const refreshing = inspection.load(true)
    workspace.activateTab(second)
    await nextTick()
    expect(workspace.inspectionViewFor(first)?.pending).toBe(true)
    pending.resolve({ status: 'ok', data: [] })
    await refreshing
    workspace.activateTab(first)
    await flushPromises()
    expect(inspection.comparison.value).toBe('indexToHead')
    expect(inspection.selectedFile.value).toEqual(selected)
    expect(inspection.entries.value).toHaveLength(2)
    expect(inspection.files.value).toHaveLength(1)
    expect(listDiffFiles).toHaveBeenLastCalledWith('/worktree', { kind: 'indexToHead' }, null)
  })

  it('does not resurrect closed inspection state when an old request settles or its repository reopens', async () => {
    const { workspace, first, second, inspection } = tabbedInspection()
    const pending = deferred()
    listDiffFiles.mockReturnValueOnce(pending.promise)
    const inspecting = inspection.inspect('/worktree')
    workspace.closeTab(first)
    await nextTick()
    pending.resolve({ status: 'ok', data: [diffFile] })
    await inspecting
    expect(workspace.activeTabId).toBe(second)
    expect(workspace.inspectionViewFor(first)).toBeNull()
    expect(inspection.path.value).toBeNull()
    const reopened = workspace.openRepositoryTab('/repo')
    await nextTick()
    expect(reopened).not.toBe(first)
    expect(workspace.inspectionViewFor(reopened)).toBeNull()
    expect(inspection.path.value).toBeNull()
    expect(inspection.files.value).toHaveLength(0)
  })
})


describe('lazy worktree file bodies', () => {
  it('retains counts when repository getters notify without changing their values', async () => {
    const { store, inspection } = setup()
    let notify!: () => void
    const repositoryPath = customRef<string>((track, trigger) => {
      notify = trigger
      return { get() { track(); return '/repo' }, set() { trigger() } }
    })
    store.$patch({ repoPath: repositoryPath as unknown as string })
    const second = { ...diffFile, newPath: 'second.ts', oldPath: 'second.ts' }
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, second] })
    await inspection.inspect('/worktree')
    await new Promise<void>(resolve => setTimeout(resolve, 0))
    expect(Object.keys(inspection.counts.stats.value)).toHaveLength(2)
    const knownCounts = inspection.counts.stats.value
    const calls = getDiffFileStats.mock.calls.length
    notify()
    await nextTick()
    expect(inspection.counts.stats.value).toBe(knownCounts)
    expect(getDiffFileStats).toHaveBeenCalledTimes(calls)
    inspection.comparison.value = 'indexToHead'
    expect(inspection.counts.stats.value).toEqual({})
    await inspection.load()
    await new Promise<void>(resolve => setTimeout(resolve, 0))
    expect(Object.keys(inspection.counts.stats.value)).toHaveLength(2)
    expect(getDiffFileStats).toHaveBeenLastCalledWith('/worktree', { kind: 'indexToHead' }, ['second.ts'])
  })

  it('lists 851 changed files and requests only the selected body', async () => {
    const { inspection } = setup()
    const entries = Array.from({ length: 851 }, (_, index) => ({ oldPath: null, newPath: `vendor/file-${index}.ts`, status: 'added' as const }))
    listDiffFiles.mockResolvedValue({ status: 'ok', data: entries })
    await inspection.inspect('/worktree')
    expect(inspection.entries.value).toEqual(entries)
    expect(getDiffFile).toHaveBeenCalledOnce()
    expect(getDiffFile).toHaveBeenCalledWith('/worktree', { kind: 'workdirToIndex' }, 'vendor/file-0.ts', null)
    expect(inspection.files.value).toHaveLength(1)
    await inspection.selectFile('vendor/file-850.ts')
    expect(listDiffFiles).toHaveBeenCalledOnce()
    expect(getDiffFile).toHaveBeenCalledTimes(2)
    expect(getDiffFile).toHaveBeenLastCalledWith('/worktree', { kind: 'workdirToIndex' }, 'vendor/file-850.ts', null)
    expect(inspection.selectedFile.value?.newPath).toBe('vendor/file-850.ts')
    expect(inspection.files.value).toHaveLength(1)
  })

  it('keeps the file list navigable after one oversized body fails and clears the previous body immediately', async () => {
    const { inspection } = setup()
    const second = { oldPath: null, newPath: 'large.ts', status: 'added' as const }
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, second] })
    await inspection.inspect('/worktree')
    let resolve!: (result: Result<DiffFile, IpcError>) => void
    getDiffFile.mockReturnValueOnce(new Promise<Result<DiffFile, IpcError>>(done => { resolve = done }))
    const loading = inspection.selectFile('large.ts')
    expect(inspection.selectedPath.value).toBe('large.ts')
    expect(inspection.selectedFile.value).toBeUndefined()
    resolve({ status: 'error', error: { code: 'ipc', message: 'Git command result exceeds the payload budget' } })
    await loading
    expect(inspection.error.value?.message).toContain('large.ts')
    expect(inspection.entries.value).toHaveLength(2)
    expect(inspection.loading.value).toBe(false)
    await inspection.selectFile('after.ts')
    expect(inspection.selectedFile.value).toEqual(diffFile)
    expect(inspection.error.value).toBeNull()
    expect(listDiffFiles).toHaveBeenCalledOnce()
  })

  it('discards a late body after another file has been selected', async () => {
    const { inspection } = setup()
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, { ...diffFile, newPath: 'second.ts' }] })
    let resolve!: (result: Result<DiffFile, IpcError>) => void
    getDiffFile.mockReturnValueOnce(new Promise<Result<DiffFile, IpcError>>(done => { resolve = done }))
    const first = inspection.inspect('/worktree')
    await flushPromises()
    await inspection.selectFile('second.ts')
    resolve({ status: 'ok', data: diffFile })
    await first
    expect(inspection.selectedPath.value).toBe('second.ts')
    expect(inspection.selectedFile.value?.newPath).toBe('second.ts')
    expect(inspection.files.value).toHaveLength(1)
  })
})

describe('remote worktree inspection', () => {
  const PARENT_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_parent'
  const CHILD_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_child'
  const REMOTE_WT_PATH = '/remote/worktree'

  function remoteSetup() {
    const pinia = createPinia()
    setActivePinia(pinia)
    const store = useRepositoryStore()
    const connections = useRemoteConnectionsStore()
    const workspace = useWorkspaceStore()

    const remoteTree = { path: REMOTE_WT_PATH, branchName: 'feature-remote', headOid: 'sha-remote', locked: false, lockReason: null, prunable: false }
    const remoteRow: WorktreeRow = {
      worktree: remoteTree,
      state: {
        worktree: remoteTree,
        isCurrent: false,
        status: { head: 'feature-remote', headSha: 'sha-remote', detached: false, entries: [{ path: 'after.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' }] },
      },
      error: null,
    }

    connections.$patch({
      connections: {
        [PARENT_ENDPOINT]: {
          endpoint: PARENT_ENDPOINT, host: 'box', user: 'ada', port: 22, path: '/home/ada/repo',
          label: 'repo', sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
          daemonVersion: '1', resourceBundleStatus: 'available', health: { status: 'connected' },
        },
        [CHILD_ENDPOINT]: {
          endpoint: CHILD_ENDPOINT, host: 'box', user: 'ada', port: 22, path: REMOTE_WT_PATH,
          label: 'wt', sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
          daemonVersion: '1', resourceBundleStatus: 'available', health: { status: 'connected' },
        },
      },
    })
    store.$patch({ repoPath: PARENT_ENDPOINT, worktreeRows: [remoteRow] })
    let inspection!: ReturnType<typeof useWorktreeInspection>
    mount(defineComponent({ setup() { inspection = useWorktreeInspection(); return () => null } }), { global: { plugins: [pinia] } })
    return { store, connections, workspace, inspection }
  }

  it('resolves remote worktree to catalog endpoint for listDiffFiles, getDiffFile and counts, without getWorktreeState', async () => {
    const { inspection } = remoteSetup()
    vi.useFakeTimers()
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, { ...diffFile, newPath: 'second.ts' }] })
    await inspection.inspect(REMOTE_WT_PATH)
    await vi.runOnlyPendingTimersAsync()
    vi.useRealTimers()

    expect(getWorktreeState).not.toHaveBeenCalled()
    expect(listDiffFiles).toHaveBeenCalledWith(CHILD_ENDPOINT, { kind: 'workdirToIndex' }, null)
    expect(inspection.operationPath.value).toBe(CHILD_ENDPOINT)
    expect(inspection.path.value).toBe(REMOTE_WT_PATH)
    expect(getDiffFile).toHaveBeenCalledWith(CHILD_ENDPOINT, { kind: 'workdirToIndex' }, 'after.ts', null)
    expect(getDiffFileStats).toHaveBeenCalledWith(CHILD_ENDPOINT, { kind: 'workdirToIndex' }, ['second.ts'])
    expect(inspection.error.value).toBeNull()
  })

  it('refuses an ungranted remote worktree before IPC without calling getWorktreeState or listDiffFiles', async () => {
    const { store, inspection } = remoteSetup()
    const UNGRANTED_PATH = '/remote/ungranted'
    const ungrantedTree = { path: UNGRANTED_PATH, branchName: 'ungranted', headOid: 'sha-un', locked: false, lockReason: null, prunable: false }
    store.worktreeRows.push({
      worktree: ungrantedTree,
      state: { worktree: ungrantedTree, isCurrent: false, status: { head: 'ungranted', headSha: 'sha-un', detached: false, entries: [] } },
      error: null,
    })

    await inspection.inspect(UNGRANTED_PATH)

    expect(getWorktreeState).not.toHaveBeenCalled()
    expect(listDiffFiles).not.toHaveBeenCalled()
    expect(inspection.operationPath.value).toBeNull()
    expect(inspection.error.value).toEqual({ code: 'worktree', message: WORKTREE_COPY.remoteMissing })
  })

  it('keeps a same-spelled ready local tab isolated from granted and refused remote inspection', async () => {
    const { store, connections, workspace, inspection } = remoteSetup()
    const localTab = workspace.openRepositoryTab(REMOTE_WT_PATH)
    store.$patch({ repoPath: REMOTE_WT_PATH, loadState: 'ready' })
    const remoteTab = workspace.openRepositoryTab(PARENT_ENDPOINT)
    const remoteTree = { ...tree, path: REMOTE_WT_PATH }
    store.$patch({ repoPath: PARENT_ENDPOINT, worktreeRows: [{ ...row(), worktree: remoteTree,
      state: { ...row().state!, worktree: remoteTree } }] })
    await nextTick()
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await inspection.inspect(REMOTE_WT_PATH)
    expect(listDiffFiles).toHaveBeenCalledOnce()
    expect(listDiffFiles).toHaveBeenCalledWith(CHILD_ENDPOINT, { kind: 'workdirToIndex' }, null)
    expect(getDiffFile).toHaveBeenCalledWith(CHILD_ENDPOINT, { kind: 'workdirToIndex' }, 'after.ts', null)
    connections.forget(CHILD_ENDPOINT)
    listDiffFiles.mockClear()
    getDiffFile.mockClear()
    await inspection.inspect(REMOTE_WT_PATH)
    expect(listDiffFiles).not.toHaveBeenCalled()
    expect(getDiffFile).not.toHaveBeenCalled()
    expect(getWorktreeState).not.toHaveBeenCalled()
    expect(inspection.operationPath.value).toBeNull()
    expect(inspection.error.value).toEqual({ code: 'worktree', message: WORKTREE_COPY.remoteMissing })
    expect(workspace.activeTabId).toBe(remoteTab)
    expect(store.resolveTab(localTab)?.state.loadState).toBe('ready')
    expect(store.resolveTab(localTab)?.state.repoPath).toBe(REMOTE_WT_PATH)
  })

  it('loads deferred remote status through the already-granted target endpoint', async () => {
    const { store, inspection } = remoteSetup()
    const expected = store.worktreeRows[0].state
    store.worktreeRows[0].state = null
    getWorktreeState.mockResolvedValue({ status: 'ok', data: expected })
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await inspection.inspect(REMOTE_WT_PATH)
    expect(getWorktreeState).toHaveBeenCalledOnce()
    expect(getWorktreeState).toHaveBeenCalledWith(CHILD_ENDPOINT, REMOTE_WT_PATH)
    expect(listDiffFiles).toHaveBeenCalledWith(CHILD_ENDPOINT, { kind: 'workdirToIndex' }, null)
    expect(inspection.error.value).toBeNull()
  })

  it.each(['retired', 'replaced'] as const)('rejects listing completion after its catalog authority is %s', async change => {
    const { connections, inspection } = remoteSetup()
    const pending = deferred()
    listDiffFiles.mockReturnValue(pending.promise)
    const load = inspection.inspect(REMOTE_WT_PATH)
    expect(listDiffFiles).toHaveBeenCalledOnce()
    if (change === 'retired') connections.forget(CHILD_ENDPOINT)
    else {
      connections.connections[PARENT_ENDPOINT].incarnation = 'new-incarnation-12345'
      connections.connections[CHILD_ENDPOINT].incarnation = 'new-incarnation-12345'
    }
    pending.resolve({ status: 'ok', data: [diffFile] })
    await load
    expect(getDiffFile).not.toHaveBeenCalled()
    expect(getDiffFileStats).not.toHaveBeenCalled()
    expect(inspection.entries.value).toHaveLength(0)
    expect(inspection.files.value).toHaveLength(0)
  })

  it('discards an in-flight file and never resumes counts after target retirement', async () => {
    const { connections, inspection } = remoteSetup()
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, { ...diffFile, newPath: 'second.ts' }] })
    let settle!: (result: Result<DiffFile, IpcError>) => void
    getDiffFile.mockReturnValue(new Promise<Result<DiffFile, IpcError>>(resolve => { settle = resolve }))
    const load = inspection.inspect(REMOTE_WT_PATH)
    await flushPromises()
    expect(getDiffFile).toHaveBeenCalledOnce()
    expect(getDiffFile).toHaveBeenCalledWith(CHILD_ENDPOINT, { kind: 'workdirToIndex' }, 'after.ts', null)
    connections.forget(CHILD_ENDPOINT)
    settle({ status: 'ok', data: diffFile })
    await load
    expect(inspection.operationPath.value).toBeNull()
    expect(inspection.files.value).toHaveLength(0)
    expect(inspection.counts.stats.value).toEqual({})
    expect(getDiffFileStats).not.toHaveBeenCalled()
  })

  it('in-flight parent switch discards pending listing and never starts new queries for old or new parent', async () => {
    const { store, inspection } = remoteSetup()
    const pending = deferred()
    listDiffFiles.mockReturnValue(pending.promise)

    const load = inspection.inspect(REMOTE_WT_PATH)
    await nextTick()

    store.$patch({ repoPath: '/other/local', loadGeneration: store.loadGeneration + 1 })
    expect(inspection.operationPath.value).toBeNull()
    pending.resolve({ status: 'ok', data: [diffFile] })
    await load

    expect(listDiffFiles).toHaveBeenCalledOnce()
    expect(listDiffFiles).toHaveBeenCalledWith(CHILD_ENDPOINT, { kind: 'workdirToIndex' }, null)
    expect(getDiffFile).not.toHaveBeenCalled()
    expect(getDiffFileStats).not.toHaveBeenCalled()
    expect(inspection.files.value).toEqual([])
  })
})
