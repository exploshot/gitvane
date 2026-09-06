import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick } from 'vue'

import { DIFF_VALIDATION } from '@/constants/diffValidation'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { useWorktreeInspection } from '@/composables/useWorktreeInspection'
import { useRepositoryStore } from '@/stores/repository'
import type { WorktreeRow } from '@/composables/useWorktrees'
import type { DiffFile, IpcError, Result } from '@/types/generated/bindings'

const { getDiff, getWorktreeState } = vi.hoisted(() => ({ getDiff: vi.fn(), getWorktreeState: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getDiff, getWorktreeState } }))
enableAutoUnmount(afterEach)
beforeEach(() => { getDiff.mockReset(); getWorktreeState.mockReset(); localStorage.clear() })
const tree = { path: '/worktree', branchName: 'feature', headOid: 'sha', locked: false, prunable: false }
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
  it('loads deferred status only for the inspected worktree before choosing its diff', async () => {
    const { store, inspection } = setup()
    const expected = row().state
    store.worktreeRows[0].state = null
    getWorktreeState.mockResolvedValue({ status: 'ok', data: expected })
    getDiff.mockResolvedValue({ status: 'ok', data: [diffFile] })
    expect(getWorktreeState).not.toHaveBeenCalled()
    await inspection.inspect('/worktree')
    expect(getWorktreeState).toHaveBeenCalledOnce()
    expect(getWorktreeState).toHaveBeenCalledWith('/repo', '/worktree')
    expect(getDiff).toHaveBeenCalledWith('/worktree', { kind: 'workdirToIndex' })
    expect(store.worktreeRows[0].state).toEqual(expected)
    expect(inspection.error.value).toBeNull()
  })
  it('reads a known checkout without changing the active repository or staging', async () => {
    const { store, inspection } = setup()
    getDiff.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await inspection.inspect('/worktree')
    expect(getDiff).toHaveBeenCalledWith('/worktree', { kind: 'workdirToIndex' })
    expect(inspection.files.value.length).toBeGreaterThan(0)
    expect(inspection.selectedFile.value).toEqual(diffFile)
    expect(store.repoPath).toBe('/repo')
    expect(store.diffFiles).toEqual([])
    expect(store.stagingPending).toEqual({})
  })
  it.each(['missing', 'unavailable'] as const)('refuses a %s worktree before IPC', async mode => {
    const { store, inspection } = setup()
    if (mode === 'unavailable') {
      store.worktreeRows[0].state = null
      store.worktreeRows[0].error = { code: 'worktree', message: 'Worktree is unavailable' }
    }
    await inspection.inspect(mode === 'missing' ? '/unknown' : '/worktree')
    expect(getDiff).not.toHaveBeenCalled()
    expect(getWorktreeState).not.toHaveBeenCalled()
    expect(inspection.error.value?.code).toBe('worktree')
  })
  it.each(['reload', 'removed', 'close'] as const)('rejects stale results after %s', async action => {
    const { store, inspection } = setup()
    const pending = deferred()
    getDiff.mockReturnValue(pending.promise)
    const load = inspection.inspect('/worktree')
    if (action === 'reload') store.loadGeneration += 1
    else if (action === 'removed') store.worktreeRows = []
    else inspection.close()
    await nextTick()
    pending.resolve({ status: 'ok', data: [diffFile] })
    await load
    expect(getDiff).toHaveBeenCalledTimes(1)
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
    getDiff.mockReturnValue(pending.promise)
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
    getDiff.mockReturnValue(pending.promise)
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
    getDiff.mockReturnValueOnce(old.promise).mockResolvedValueOnce({ status: 'ok', data: [] })
    const first = inspection.inspect('/worktree')
    inspection.comparison.value = 'indexToHead'
    await inspection.load()
    old.resolve({ status: 'ok', data: [diffFile] })
    await first
    expect(getDiff).toHaveBeenCalledTimes(2)
    expect(inspection.comparison.value).toBe('indexToHead')
    expect(inspection.files.value).toEqual([])
  })
  it('keeps the file selected while a background diff refresh is pending', async () => {
    const { inspection } = setup()
    const second = { ...diffFile, newPath: 'second.ts', oldPath: 'second.ts' }
    getDiff.mockResolvedValueOnce({ status: 'ok', data: [diffFile, second] })
    await inspection.inspect('/worktree')
    const pending = deferred()
    getDiff.mockReturnValueOnce(pending.promise)
    const refresh = inspection.load(true)
    expect(inspection.files.value).toHaveLength(2)
    inspection.selectedPath.value = 'second.ts'
    pending.resolve({ status: 'ok', data: [diffFile, second] })
    await refresh
    expect(inspection.selectedFile.value).toEqual(second)
  })
  it('reports a refresh invalidating an inspection during cooperative validation', async () => {
    const { store, inspection } = setup()
    const hunk = diffFile.hunks[0]
    const line = { ...hunk.lines[0], rawContent: Array<number>(DIFF_VALIDATION.workPerYield * 2).fill(97) }
    getDiff.mockResolvedValue({ status: 'ok', data: [{ ...diffFile, hunks: [{ ...hunk, lines: [line] }] }] })
    const refresh = new Promise<void>(resolve => setTimeout(() => { store.worktreeGeneration += 1; resolve() }, 0))
    await inspection.inspect('/worktree')
    await refresh
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(inspection.path.value).toBe('/worktree')
    expect(inspection.files.value).toEqual([])
    expect(inspection.error.value?.code).toBe('worktree')
    expect(inspection.loading.value).toBe(false)
  })

})
