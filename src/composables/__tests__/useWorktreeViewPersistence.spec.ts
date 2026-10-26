import { effectScope, nextTick, ref } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import { isWorktreeViewState, normalizeWorktreeViewState, useWorktreeViewPersistence } from '@/composables/useWorktreeViewPersistence'
import { clearGraphSeedFilters } from '@/composables/graphSeedFilter'
import { clearGraphPins } from '@/composables/graphPin'
import { EXPLORER_EXPANSION_MAX_KEY_BYTES, EXPLORER_EXPANSION_MAX_KEYS } from '@/constants/explorer'
import { VIEW_STATE_COPY, VIEW_STATE_REMOTE_CACHE_MAX_ENTRIES, VIEW_STATE_RESTORE_READY_TIMEOUT_MS, VIEW_STATE_SAVE_DELAY_MS } from '@/constants/worktreeViewPersistence'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import type { WorktreeViewState } from '@/types/generated/bindings'
import { useMessagesStore } from '@/stores/messages'
import { useWorktreeViewPersistenceStore } from '@/stores/worktreeViewPersistence'

const { getWorktreeViewState, patchWorktreeViewState } = vi.hoisted(() => ({ getWorktreeViewState: vi.fn(), patchWorktreeViewState: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getWorktreeViewState, patchWorktreeViewState } }))
const scopes: ReturnType<typeof effectScope>[] = []
function fixture(path = '/repo'): WorktreeViewState {
  return { worktreePath: path, surface: 'history', search: '', explorerQuery: '', graphReveal: null,
    selectedSha: null, workingPath: null, workingRowKey: null, workingComparison: 'workdirToIndex', inspection: null,
    graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0, explorerSections: {},
    layout: { explorerWidth: 220, inspectorWidth: 360, diffHeight: 360, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false } }
}
function setup(initiallyReady = true) {
  const key = ref<string | null>('repo-1')
  const path = ref<string | null>('/repo')
  const ready = ref(initiallyReady)
  const failed = ref(false)
  const state = ref(fixture())
  const restore = vi.fn(async (saved: WorktreeViewState): Promise<string | null> => { state.value = saved; return null })
  const scope = effectScope(); scopes.push(scope)
  const persistence = scope.run(() => useWorktreeViewPersistence({ key, path, ready, failed, capture: () => state.value, restore }))!
  return { key, path, ready, failed, state, restore, persistence, scope }
}
async function settle() { await Promise.resolve(); await Promise.resolve(); await nextTick(); await Promise.resolve() }
beforeEach(() => {
  setActivePinia(createPinia())
  clearGraphSeedFilters(); clearGraphPins(); vi.useFakeTimers(); vi.resetAllMocks()
  getWorktreeViewState.mockResolvedValue({ status: 'ok', data: { state: null, recovery: null } })
  patchWorktreeViewState.mockResolvedValue({ status: 'ok', data: null })
})
afterEach(async () => { for (const scope of scopes.splice(0)) scope.stop(); await settle(); vi.useRealTimers() })

describe('worktree view patches', () => {
  it('resumes the original restore without another read or job after readiness times out', async () => {
    let finish!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const { ready, persistence, restore } = setup()
    await settle()
    const task = persistence.restoreTask.value
    expect(task).not.toBeNull()
    ready.value = false
    finish({ status: 'ok', data: { state: fixture(), recovery: null } })
    await settle()
    expect(persistence.restoring.value).toBe(true)
    await vi.advanceTimersByTimeAsync(VIEW_STATE_RESTORE_READY_TIMEOUT_MS)
    expect(persistence.restoring.value).toBe(false)
    expect(persistence.restoreTask.value).toBe(task)
    expect(persistence.restoreFailure.value).toBeNull()
    expect(restore).not.toHaveBeenCalled()
    expect(getWorktreeViewState).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.filter(item => item.key === 'workspace-view:restore:/repo')).toHaveLength(0)
    ready.value = true
    await vi.waitFor(() => expect(restore).toHaveBeenCalledOnce())
    expect(getWorktreeViewState).toHaveBeenCalledTimes(1)
    expect(persistence.restoreTask.value).toBe(task)
    expect(persistence.restoring.value).toBe(false)
    expect(persistence.restoreFailure.value).toBeNull()
    ready.value = false
    ready.value = true
    await settle()
    expect(getWorktreeViewState).toHaveBeenCalledTimes(1)
    expect(persistence.restoreTask.value).toBe(task)
    expect(restore).toHaveBeenCalledOnce()
  })

  it('keeps recovery details private while retaining a selection notice', async () => {
    getWorktreeViewState.mockResolvedValue({ status: 'ok', data: { state: fixture(), recovery: { message: 'Corrupt row removed at /repo/.git/worktrees/topic' } } })
    const { restore, persistence } = setup()
    restore.mockResolvedValue('Saved commit is unavailable')
    await vi.waitFor(() => expect(persistence.notice.value).toBe('Saved commit is unavailable'))
    expect(persistence.notice.value).toBe('Saved commit is unavailable')
    expect(persistence.error.value).toBe('The saved workspace view needed repair and was restored where possible.')
    persistence.clearNotice()
    expect(persistence.notice.value).toBeNull()
    expect(persistence.error.value).not.toContain('/repo')
  })

  it.each([
    [{ code: 'store_unavailable', message: '' }, 'store_unavailable'],
    ['invalid layout argument', 'invalid layout argument'],
    [new Error(''), 'No error details were returned.'],
  ])('keeps useful patch failure details and retries the retained edit', async (reason, expected) => {
    const { state, persistence } = setup(); await settle()
    patchWorktreeViewState.mockRejectedValueOnce(reason)
    state.value.search = 'retained view'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(persistence.error.value).toContain(expected)
    await persistence.retry()
    expect(patchWorktreeViewState).toHaveBeenLastCalledWith({ worktreePath: '/repo', changes: { search: 'retained view' } })
    expect(persistence.error.value).toBeNull()
  })

  it('counts a repeated save failure when the retained patch retry also fails', async () => {
    const { state, persistence } = setup(); await settle()
    patchWorktreeViewState.mockRejectedValueOnce(new Error('disk unavailable'))
      .mockRejectedValueOnce(new Error('disk unavailable'))
    state.value.search = 'retained view'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    const messages = useMessagesStore()
    const first = messages.items.filter(item => item.key === 'workspace-view:save:/repo')
    expect(first).toHaveLength(1)
    expect(first[0]?.count).toBe(1)
    await persistence.retry()
    const repeated = messages.items.filter(item => item.key === 'workspace-view:save:/repo')
    expect(repeated).toHaveLength(1)
    expect(repeated[0]?.count).toBe(2)
    expect(persistence.error.value).toContain('disk unavailable')
  })

  it('saves only the edited section before the initial read finishes and preserves other stored sections on hydration', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(done => { resolve = done }))
    const { state, persistence } = setup(); await settle()
    persistence.interact()
    state.value.explorerSections = { 'section:stashes': false }
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(patchWorktreeViewState).toHaveBeenCalledWith({ worktreePath: '/repo', changes: { explorerSections: { 'section:stashes': false } } })
    resolve({ status: 'ok', data: { state: { ...fixture(), explorerSections: { 'section:tags': false } }, recovery: null } })
    await settle()
    expect(state.value.explorerSections).toEqual({ 'section:tags': false, 'section:stashes': false })
  })

  it('does not save defaults while a read is pending without an interaction', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(done => { resolve = done }))
    const { state } = setup(); await settle()
    state.value.search = 'temporary default'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(patchWorktreeViewState).not.toHaveBeenCalled()
    resolve({ status: 'ok', data: { state: { ...fixture(), search: 'saved' }, recovery: null } })
    await settle()
    expect(state.value.search).toBe('saved')
  })

  it('retains and reports an oversized inactive tab patch for retry', async () => {
    const { state, key, path, persistence } = setup(); await settle()
    patchWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: {
      code: 'store', message: 'worktree view state exceeds its storage budget',
    } })
    state.value.search = 'edited A'
    key.value = 'repo-2'; path.value = '/other'; state.value = fixture('/other')
    await settle()
    await persistence.flush()
    expect(persistence.error.value).toBeNull()
    expect(useMessagesStore().items.filter(item => item.text.includes('exceeds its storage budget'))).toHaveLength(1)
    await persistence.retry()
    expect(patchWorktreeViewState).toHaveBeenLastCalledWith({ worktreePath: '/repo', changes: { search: 'edited A' } })
    expect(persistence.error.value).toBeNull()
  })

  it('flushes a later edit made while the close flush waits for an earlier patch', async () => {
    getWorktreeViewState.mockImplementationOnce(() => new Promise(() => {}))
    let finish!: (value: unknown) => void
    patchWorktreeViewState.mockImplementationOnce(() => new Promise(done => { finish = done }))
    const { state, persistence } = setup(); await settle()
    persistence.interact()
    state.value.explorerSections = { 'section:tags': false }
    const close = useWorktreeViewPersistenceStore().flushOnClose()
    await settle()
    state.value.explorerSections = { 'section:tags': false, 'section:stashes': false }
    finish({ status: 'ok', data: null })
    await close
    expect(patchWorktreeViewState).toHaveBeenNthCalledWith(2, { worktreePath: '/repo', changes: { explorerSections: { 'section:stashes': false } } })
  })

  it('reports a close flush failure without cancelling close, including after the view unmounts', async () => {
    const { state, scope } = setup(); await settle()
    patchWorktreeViewState.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'Disk full' } })
    state.value.search = 'unsaved'
    scope.stop()
    await settle()
    await expect(useWorktreeViewPersistenceStore().flushOnClose()).resolves.toBeUndefined()
    expect(patchWorktreeViewState).toHaveBeenCalledTimes(2)
    const failures = useMessagesStore().items.filter(item => item.text.includes('Disk full'))
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(2)
    patchWorktreeViewState.mockResolvedValue({ status: 'ok', data: null })
    await useWorktreeViewPersistenceStore().flushOnClose()
  })

  it('switches tabs without a second read to merge the old tab edit', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(done => { resolve = done }))
    const { state, key, path, persistence } = setup(); await settle()
    persistence.interact()
    state.value.search = 'A edit'
    key.value = 'repo-2'; path.value = '/other'; state.value = fixture('/other')
    await settle()
    expect(patchWorktreeViewState).toHaveBeenCalledWith({ worktreePath: '/repo', changes: { search: 'A edit' } })
    expect(getWorktreeViewState.mock.calls.filter(([readPath]) => readPath === '/repo')).toHaveLength(1)
    resolve({ status: 'ok', data: { state: fixture(), recovery: null } })
  })

  it('accepts a defaulted legacy section map and rejects malformed values', () => {
    const legacy = fixture() as Omit<WorktreeViewState, 'explorerSections'> & { explorerSections?: Record<string, boolean> }
    delete legacy.explorerSections
    expect(normalizeWorktreeViewState(legacy)?.explorerSections).toEqual({})
    expect(normalizeWorktreeViewState({ ...fixture(), graphScrollAnchor: undefined, graphScrollTop: 840 })?.graphScrollAnchor).toBeNull()
    expect(normalizeWorktreeViewState({ ...fixture(), explorerSections: { 'section:tags': 'false' } })).toBeNull()
    expect(normalizeWorktreeViewState({ ...fixture(), explorerSections: { ['x'.repeat(EXPLORER_EXPANSION_MAX_KEY_BYTES + 1)]: true } })).toBeNull()
    const tooMany = Object.fromEntries(Array.from({ length: EXPLORER_EXPANSION_MAX_KEYS + 1 }, (_, index) => [`section:${index}`, false]))
    expect(normalizeWorktreeViewState({ ...fixture(), explorerSections: tooMany })).toBeNull()
  })

  it('rejects malformed state and oversized scroll coordinates', () => {
    const valid = fixture()
    expect(isWorktreeViewState(valid)).toBe(true)
    expect(isWorktreeViewState({ ...valid, graphScrollAnchor: -1 })).toBe(false)
    expect(isWorktreeViewState({ ...valid, graphScrollAnchor: { sha: '', offset: 0 } })).toBe(false)
    expect(isWorktreeViewState({ ...valid, graphScrollAnchor: { sha: 'abc', offset: COMMIT_ROW_HEIGHT_PX } })).toBe(false)
    expect(isWorktreeViewState({ ...valid, diffScrollTop: Number.MAX_SAFE_INTEGER })).toBe(false)
    expect(isWorktreeViewState({ ...valid, inspection: { path: '/repo', comparison: 'invalid', selectedPath: null } })).toBe(false)
    expect(isWorktreeViewState({ ...valid, layout: null })).toBe(false)
  })

  it('keeps remote view edits in memory without local patch IPC', async () => {
    const { state, key, path, restore } = setup(); await settle()
    key.value = 'remote'; path.value = 'remote://session/grant'; state.value = fixture(path.value)
    await settle()
    state.value.search = 'remote query'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    key.value = 'local'; path.value = '/other'; state.value = fixture('/other')
    await settle()
    key.value = 'remote'; path.value = 'remote://session/grant'; state.value = fixture(path.value)
    await settle()
    expect(restore).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'remote query' }), expect.any(Function))
    expect(patchWorktreeViewState).not.toHaveBeenCalled()
  })

  it('bounds remote view memory and evicts the least recently used repository', async () => {
    const { state, key, path, restore } = setup(); await settle()
    const remotePaths = Array.from({ length: VIEW_STATE_REMOTE_CACHE_MAX_ENTRIES + 1 }, (_, index) => `remote://session/${index}`)
    expect(remotePaths.length).toBeGreaterThanOrEqual(VIEW_STATE_REMOTE_CACHE_MAX_ENTRIES + 1)
    const activateRemote = async (remotePath: string, index: number) => {
      key.value = `remote-${index}`
      path.value = remotePath
      state.value = fixture(remotePath)
      await settle()
    }
    for (const [index, remotePath] of remotePaths.slice(0, 2).entries()) {
      await activateRemote(remotePath, index)
      state.value.search = `saved-${index}`
      await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    }
    await activateRemote(remotePaths[0]!, 0)
    for (const [index, remotePath] of remotePaths.slice(2).entries()) {
      const remoteIndex = index + 2
      await activateRemote(remotePath, remoteIndex)
      state.value.search = `saved-${remoteIndex}`
      await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    }
    await activateRemote(remotePaths[0]!, 0)
    await activateRemote(remotePaths[1]!, 1)
    const restoredSearches = restore.mock.calls.map(([saved]) => saved.search)
    expect(restoredSearches.length).toBeGreaterThanOrEqual(2)
    expect(restoredSearches).toContain('saved-0')
    expect(restoredSearches).not.toContain('saved-1')
    expect(patchWorktreeViewState).not.toHaveBeenCalled()
  })
})
