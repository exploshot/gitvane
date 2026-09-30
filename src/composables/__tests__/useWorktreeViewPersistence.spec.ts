import { effectScope, nextTick, ref } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { clearGraphSeedFilters, graphSeedFilterFor, toggleHiddenGraphRef, toggleSoloGraphRef } from '@/composables/graphSeedFilter'
import { clearGraphPins, toggleGraphPin } from '@/composables/graphPin'
import { flushWorktreeViewsBeforeClose, isWorktreeViewState, normalizeWorktreeViewState, useWorktreeViewPersistence } from '@/composables/useWorktreeViewPersistence'
import { EXPLORER_EXPANSION_MAX_KEY_BYTES, EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES } from '@/constants/explorer'
import { VIEW_STATE_SAVE_DELAY_MS } from '@/constants/worktreeViewPersistence'
import type { WorktreeViewState } from '@/types/generated/bindings'

const { getWorktreeViewState, saveWorktreeViewState } = vi.hoisted(() => ({ getWorktreeViewState: vi.fn(), saveWorktreeViewState: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getWorktreeViewState, saveWorktreeViewState } }))
const scopes: ReturnType<typeof effectScope>[] = []
function fixture(path = '/repo'): WorktreeViewState {
  return { worktreePath: path, surface: 'history', search: '', explorerQuery: '', graphReveal: null,
    selectedSha: null, workingPath: null, workingRowKey: null, workingComparison: 'workdirToIndex', inspection: null,
    graphScrollTop: 120, diffScrollTop: 36, diffScrollLeft: 0,
    explorerSections: {},
    layout: { explorerWidth: 220, inspectorWidth: 320, diffHeight: 300, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false } }
}
function setup(initiallyReady = true) {
  const key = ref<string | null>('repo-1')
  const path = ref<string | null>('/repo')
  const ready = ref(initiallyReady)
  const state = ref(fixture())
  const restore = vi.fn(async (saved: WorktreeViewState): Promise<string | null> => { state.value = saved; return null })
  const scope = effectScope(); scopes.push(scope)
  const persistence = scope.run(() => useWorktreeViewPersistence({ key, path, ready, capture: () => state.value, restore }))!
  return { key, path, ready, state, restore, persistence, scope }
}
async function settle() { await Promise.resolve(); await Promise.resolve(); await nextTick(); await Promise.resolve() }
beforeEach(() => {
  clearGraphSeedFilters(); clearGraphPins(); vi.useFakeTimers(); vi.resetAllMocks()
  getWorktreeViewState.mockResolvedValue({ status: 'ok', data: { state: null, recovery: null } })
  saveWorktreeViewState.mockResolvedValue({ status: 'ok', data: null })
})
afterEach(async () => { for (const scope of scopes.splice(0)) scope.stop(); await settle(); vi.useRealTimers() })

describe('worktree view persistence', () => {
  it('clears an obsolete selection notice without clearing persistence recovery errors', async () => {
    getWorktreeViewState.mockResolvedValue({ status: 'ok', data: { state: fixture(), recovery: { message: 'Saved state recovery failed' } } })
    const { restore, persistence } = setup()
    restore.mockResolvedValue('Saved commit is unavailable')
    await settle()
    expect(persistence.notice.value).toBe('Saved commit is unavailable')
    expect(persistence.error.value).toBe('Saved state recovery failed')
    persistence.clearNotice()
    expect(persistence.notice.value).toBeNull()
    expect(persistence.error.value).toBe('Saved state recovery failed')
  })

  it.each([
    [{ code: 'store_unavailable', message: '' }, 'store_unavailable'],
    ['invalid layout argument', 'invalid layout argument'],
    [new Error(''), 'No error details were returned.'],
  ])('keeps useful save failure details and retries the retained state', async (reason, expected) => {
    const { state, persistence } = setup(); await settle()
    saveWorktreeViewState.mockRejectedValueOnce(reason)
    state.value.search = 'retained view'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(persistence.error.value).toContain(expected)
    await persistence.retry()
    expect(saveWorktreeViewState).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'retained view' }))
    expect(persistence.error.value).toBeNull()
  })

  it('does not write initial defaults while restoration is pending', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementation(() => new Promise(done => { resolve = done }))
    const { state, restore, persistence } = setup()
    await settle()
    state.value.search = 'temporary default'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS * 2)
    expect(saveWorktreeViewState).not.toHaveBeenCalled()
    const saved = { ...fixture(), search: 'saved query' }
    resolve({ status: 'ok', data: { state: saved, recovery: null } })
    await settle()
    expect(restore).toHaveBeenCalledWith(saved, expect.any(Function))
    expect(persistence.restoring.value).toBe(false)
    expect(saveWorktreeViewState).not.toHaveBeenCalled()
  })
  it('persists a collapse made before the worktree view becomes ready', async () => {
    const { ready, state, restore, persistence } = setup(false)
    await settle()
    persistence.interact()
    state.value.explorerSections = { 'section:tags': false }
    ready.value = true
    await settle()
    expect(restore).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({ explorerSections: { 'section:tags': false } }))
  })
  it('merges section changes made during loading over saved sections and persists both', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementation(() => new Promise(done => { resolve = done }))
    const { ready, state, persistence } = setup(false)
    await settle()
    persistence.interact()
    ready.value = true
    await settle()
    state.value.explorerSections = { 'section:stashes': false }
    await settle()
    const saved = { ...fixture(), explorerSections: { 'section:tags': false } }
    resolve({ status: 'ok', data: { state: saved, recovery: null } })
    await settle()
    expect(state.value.explorerSections).toEqual({ 'section:tags': false, 'section:stashes': false })
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(saveWorktreeViewState).toHaveBeenLastCalledWith(expect.objectContaining({
      explorerSections: { 'section:tags': false, 'section:stashes': false },
    }))
  })
  it('keeps saved sections when a later search focus follows a sidebar collapse during loading', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementation(() => new Promise(done => { resolve = done }))
    const { state, persistence } = setup()
    await settle()
    const stashes = document.createElement('button')
    stashes.dataset.ui = 'explorer-stashes.toggle'
    stashes.addEventListener('click', persistence.interact)
    stashes.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    state.value.explorerSections = { 'section:stashes': false }
    const search = document.createElement('input')
    search.type = 'search'
    search.addEventListener('focus', persistence.interact)
    search.dispatchEvent(new FocusEvent('focus', { bubbles: true }))
    state.value.search = 'release'
    const saved = { ...fixture(), explorerSections: { 'section:tags': false } }
    resolve({ status: 'ok', data: { state: saved, recovery: null } })
    await settle()
    expect(state.value.explorerSections).toEqual({ 'section:tags': false, 'section:stashes': false })
    expect(state.value.search).toBe('release')
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(saveWorktreeViewState).toHaveBeenLastCalledWith(expect.objectContaining({
      explorerSections: { 'section:tags': false, 'section:stashes': false }, search: 'release',
    }))
  })
  it('persists a sidebar collapse made while an asynchronous view restore is running', async () => {
    let finishRestore!: (notice: string | null) => void
    getWorktreeViewState.mockResolvedValue({ status: 'ok', data: { state: fixture(), recovery: null } })
    const { state, restore, persistence } = setup()
    restore.mockImplementation(() => new Promise(resolve => { finishRestore = resolve }))
    await settle()
    expect(restore).toHaveBeenCalledOnce()

    const toggle = document.createElement('button')
    toggle.dataset.ui = 'explorer-tags.toggle'
    toggle.addEventListener('click', persistence.interact)
    toggle.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    state.value.explorerSections = { 'section:tags': false }
    await settle()
    finishRestore(null)
    await settle()
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)

    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({
      explorerSections: { 'section:tags': false },
    }))
  })
  it('debounces rapid layout/query changes into the latest complete snapshot', async () => {
    const { state } = setup(); await settle()
    state.value.search = 'f'
    state.value.search = 'fix'
    state.value.layout.explorerWidth = 280
    state.value.explorerSections = { 'section:tags': false }
    expect(saveWorktreeViewState).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(saveWorktreeViewState).toHaveBeenCalledTimes(1)
    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({ search: 'fix', explorerSections: { 'section:tags': false }, layout: expect.objectContaining({ explorerWidth: 280 }) }))
  })
  it('keeps a collapsed section beside a 40 KiB search that fits in the store', async () => {
    const { state } = setup(); await settle()
    state.value.search = 's'.repeat(40 * 1024)
    state.value.explorerSections = { 'section:tags': false }
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    const saved = saveWorktreeViewState.mock.lastCall?.[0] as WorktreeViewState
    expect(saved.search).toBe(state.value.search)
    expect(saved.explorerSections).toEqual({ 'section:tags': false })
    expect(new TextEncoder().encode(JSON.stringify(saved.explorerSections)).length).toBeLessThanOrEqual(EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES)
  })
  it('accepts legacy states and validates bounded explorer section state', () => {
    const legacy = fixture() as Omit<WorktreeViewState, 'explorerSections'> & { explorerSections?: Record<string, boolean> }
    delete legacy.explorerSections
    expect(normalizeWorktreeViewState(legacy)?.explorerSections).toEqual({})
    expect(isWorktreeViewState({ ...fixture(), explorerSections: { 'section:tags': false } })).toBe(true)
    expect(isWorktreeViewState({ ...fixture(), explorerSections: { 'section:tags': 'false' } })).toBe(false)
    expect(isWorktreeViewState({ ...fixture(), explorerSections: { ['x'.repeat(EXPLORER_EXPANSION_MAX_KEY_BYTES + 1)]: true } })).toBe(false)
  })
  it('flushes the captured old worktree before restoring the next context', async () => {
    const { state, key, path } = setup(); await settle()
    state.value.search = 'old view'
    key.value = 'repo-2'; path.value = '/other'; state.value = fixture('/other')
    await settle(); await settle()
    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({ worktreePath: '/repo', search: 'old view' }))
    expect(getWorktreeViewState).toHaveBeenLastCalledWith('/other')
    expect(saveWorktreeViewState.mock.invocationCallOrder[0]).toBeLessThan(getWorktreeViewState.mock.invocationCallOrder[1]!)
  })
  it('ignores an old restore response after switching worktrees', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(done => { resolve = done }))
    const { state, key, path, restore } = setup(); await settle()
    key.value = 'repo-2'; path.value = '/other'; state.value = fixture('/other')
    await settle()
    resolve({ status: 'ok', data: { state: { ...fixture(), search: 'old' }, recovery: null } })
    await settle()
    expect(restore).not.toHaveBeenCalled()
    expect(state.value.worktreePath).toBe('/other')
  })
  it('merges pending edits into the old record before switching tabs and restores them on return', async () => {
    const disk = new Map<string, WorktreeViewState>()
    const saved = { ...fixture(), search: 'saved query', explorerQuery: 'saved filter',
      explorerSections: { 'section:tags': false }, layout: { ...fixture().layout, explorerWidth: 280 } }
    disk.set('/repo', saved)
    let resolveOldRead!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(done => { resolveOldRead = done }))
      .mockImplementation(async (worktreePath: string) => ({ status: 'ok', data: { state: disk.get(worktreePath) ?? null, recovery: null } }))
    saveWorktreeViewState.mockImplementation(async (view: WorktreeViewState) => {
      disk.set(view.worktreePath, structuredClone(view))
      return { status: 'ok', data: null }
    })
    const { state, key, path, persistence, restore } = setup(); await settle()
    persistence.interact()
    state.value.explorerSections = { 'section:stashes': false }
    state.value.search = 'edited query'
    key.value = 'repo-2'; path.value = '/other'; state.value = fixture('/other')
    await settle(); await settle()
    expect(disk.get('/repo')).toEqual(expect.objectContaining({ search: 'edited query', explorerQuery: 'saved filter',
      explorerSections: { 'section:tags': false, 'section:stashes': false }, layout: expect.objectContaining({ explorerWidth: 280 }) }))
    resolveOldRead({ status: 'ok', data: { state: saved, recovery: null } })
    await settle()
    key.value = 'repo-1'; path.value = '/repo'; state.value = fixture()
    await settle(); await settle()
    expect(restore).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'edited query',
      explorerSections: { 'section:tags': false, 'section:stashes': false } }), expect.any(Function))
  })
  it('drains pending edits when the view closes before its read completes', async () => {
    const disk = new Map<string, WorktreeViewState>()
    disk.set('/repo', { ...fixture(), explorerQuery: 'saved filter', explorerSections: { 'section:tags': false } })
    let resolveOldRead!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(done => { resolveOldRead = done }))
      .mockImplementation(async (worktreePath: string) => ({ status: 'ok', data: { state: disk.get(worktreePath) ?? null, recovery: null } }))
    saveWorktreeViewState.mockImplementation(async (view: WorktreeViewState) => {
      disk.set(view.worktreePath, structuredClone(view))
      return { status: 'ok', data: null }
    })
    const first = setup(); await settle()
    first.persistence.interact()
    first.state.value.explorerSections = { 'section:stashes': false }
    first.state.value.layout.inspectorWidth = 410
    first.scope.stop()
    await settle(); await settle()
    expect(disk.get('/repo')).toEqual(expect.objectContaining({ explorerQuery: 'saved filter',
      explorerSections: { 'section:tags': false, 'section:stashes': false }, layout: expect.objectContaining({ inspectorWidth: 410 }) }))
    resolveOldRead({ status: 'ok', data: { state: disk.get('/repo'), recovery: null } })
    await settle()
    const second = setup(); await settle(); await settle()
    expect(second.state.value.explorerSections).toEqual({ 'section:tags': false, 'section:stashes': false })
    expect(second.state.value.layout.inspectorWidth).toBe(410)
  })
  it('saves an edit when the tab switches during asynchronous restoration', async () => {
    const saved = { ...fixture(), explorerQuery: 'saved filter', explorerSections: { 'section:tags': false } }
    getWorktreeViewState.mockImplementation(async (worktreePath: string) => ({ status: 'ok', data: {
      state: worktreePath === '/repo' ? saved : null, recovery: null,
    } }))
    let finishRestore!: (notice: string | null) => void
    const { state, key, path, restore, persistence } = setup()
    restore.mockImplementation(() => new Promise(resolve => { finishRestore = resolve }))
    await settle()
    persistence.interact()
    state.value.explorerSections = { 'section:stashes': false }
    key.value = 'repo-2'; path.value = '/other'; state.value = fixture('/other')
    await settle(); await settle()
    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({ explorerQuery: 'saved filter',
      explorerSections: { 'section:tags': false, 'section:stashes': false } }))
    finishRestore(null)
    await settle()
  })
  it('waits for a pending read-modify-write before allowing the native window to close', async () => {
    let resolveOldRead!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(done => { resolveOldRead = done }))
      .mockResolvedValueOnce({ status: 'ok', data: { state: { ...fixture(), explorerSections: { 'section:tags': false } }, recovery: null } })
    const { state, persistence, scope } = setup(); await settle()
    persistence.interact()
    state.value.explorerSections = { 'section:stashes': false }
    const close = flushWorktreeViewsBeforeClose()
    await settle()
    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({
      explorerSections: { 'section:tags': false, 'section:stashes': false },
    }))
    expect(await close).toBe(true)
    scope.stop()
    resolveOldRead({ status: 'ok', data: { state: fixture(), recovery: null } })
    await settle()
  })
  it('merges deliberate input with a delayed restore and saves it', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementation(() => new Promise(done => { resolve = done }))
    const { state, restore, persistence } = setup(); await settle()
    persistence.interact(); state.value.search = 'my query'
    resolve({ status: 'ok', data: { state: { ...fixture(), search: 'old query' }, recovery: null } })
    await settle(); await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(restore).toHaveBeenCalledWith(expect.objectContaining({ search: 'my query' }), expect.any(Function))
    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({ search: 'my query' }))
  })
  const pendingEditCases: { name: string; edit: (state: WorktreeViewState) => void; read: (state: WorktreeViewState) => unknown; expected: unknown }[] = [
    { name: 'surface', edit: state => { state.surface = 'changes' }, read: state => state.surface, expected: 'changes' },
    { name: 'search', edit: state => { state.search = 'new query' }, read: state => state.search, expected: 'new query' },
    { name: 'search reverted before read', edit: state => { state.search = 'temporary'; state.search = '' }, read: state => state.search, expected: '' },
    { name: 'explorer query', edit: state => { state.explorerQuery = 'new ref' }, read: state => state.explorerQuery, expected: 'new ref' },
    { name: 'graph reveal', edit: state => { state.graphReveal = { kind: 'commit', sha: 'abc' } }, read: state => state.graphReveal, expected: { kind: 'commit', sha: 'abc' } },
    { name: 'selected commit', edit: state => { state.selectedSha = 'abc' }, read: state => state.selectedSha, expected: 'abc' },
    { name: 'working path', edit: state => { state.workingPath = 'src/file.ts' }, read: state => state.workingPath, expected: 'src/file.ts' },
    { name: 'working row', edit: state => { state.workingRowKey = 'row-1' }, read: state => state.workingRowKey, expected: 'row-1' },
    { name: 'comparison', edit: state => { state.workingComparison = 'indexToHead' }, read: state => state.workingComparison, expected: 'indexToHead' },
    { name: 'inspection', edit: state => { state.inspection = { path: '/linked', comparison: 'workdirToIndex', selectedPath: null } }, read: state => state.inspection, expected: { path: '/linked', comparison: 'workdirToIndex', selectedPath: null } },
    { name: 'graph scroll', edit: state => { state.graphScrollTop = 812 }, read: state => state.graphScrollTop, expected: 812 },
    { name: 'diff scroll top', edit: state => { state.diffScrollTop = 813 }, read: state => state.diffScrollTop, expected: 813 },
    { name: 'diff scroll left', edit: state => { state.diffScrollLeft = 814 }, read: state => state.diffScrollLeft, expected: 814 },
    { name: 'explorer sections', edit: state => { state.explorerSections = { 'section:stashes': false } }, read: state => state.explorerSections, expected: { 'section:tags': false, 'section:stashes': false } },
    { name: 'explorer width', edit: state => { state.layout.explorerWidth = 311 }, read: state => state.layout.explorerWidth, expected: 311 },
    { name: 'inspector width', edit: state => { state.layout.inspectorWidth = 411 }, read: state => state.layout.inspectorWidth, expected: 411 },
    { name: 'diff height', edit: state => { state.layout.diffHeight = 412 }, read: state => state.layout.diffHeight, expected: 412 },
    { name: 'explorer collapsed', edit: state => { state.layout.explorerCollapsed = true }, read: state => state.layout.explorerCollapsed, expected: true },
    { name: 'inspector collapsed', edit: state => { state.layout.inspectorCollapsed = true }, read: state => state.layout.inspectorCollapsed, expected: true },
    { name: 'diff closed', edit: state => { state.layout.diffClosed = true }, read: state => state.layout.diffClosed, expected: true },
    { name: 'pinned ref', edit: () => { toggleGraphPin('/repo', 'refs/heads/topic') }, read: state => state.pinnedRef, expected: 'refs/heads/topic' },
    { name: 'graph filter', edit: () => { toggleHiddenGraphRef('/repo', 'refs/heads/topic') }, read: state => state.graphSeedFilter, expected: { hiddenRefs: ['refs/heads/topic'], soloRef: null } },
  ]
  it.each(pendingEditCases)('saves a pending $name edit over the loaded view and restores it after restart', async ({ name, edit, read, expected }) => {
    const disk = new Map<string, WorktreeViewState>()
    const saved: WorktreeViewState = { ...fixture(), search: 'disk query', explorerQuery: 'disk filter',
      explorerSections: { 'section:tags': false }, layout: { ...fixture().layout, explorerWidth: 280, inspectorWidth: 420 } }
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementationOnce(() => new Promise(done => { resolve = done }))
      .mockImplementation(async (path: string) => ({ status: 'ok', data: { state: disk.get(path) ?? null, recovery: null } }))
    saveWorktreeViewState.mockImplementation(async (state: WorktreeViewState) => {
      disk.set(state.worktreePath, structuredClone(state))
      return { status: 'ok', data: null }
    })
    const first = setup(); await settle()
    first.persistence.interact()
    edit(first.state.value)
    resolve({ status: 'ok', data: { state: saved, recovery: null } })
    await settle()
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    const written = disk.get('/repo')
    expect(written).toBeDefined()
    expect(read(written!)).toEqual(expected)
    expect(written?.explorerQuery).toBe(name === 'explorer query' ? 'new ref' : 'disk filter')
    expect(written?.explorerSections['section:tags']).toBe(false)
    expect(written?.layout.explorerWidth).toBe(name === 'explorer width' ? 311 : 280)
    first.scope.stop(); await settle()
    clearGraphPins(); clearGraphSeedFilters()
    const second = setup(); await settle()
    expect(read(second.state.value)).toEqual(expected)
  })
  it('shows corruption and save failures while keeping the view usable', async () => {
    getWorktreeViewState.mockResolvedValue({ status: 'ok', data: { state: null, recovery: { code: 'store', message: 'Corrupt row removed' } } })
    const { state, persistence } = setup(); await settle()
    expect(persistence.error.value).toBe('Corrupt row removed')
    saveWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Disk full' } })
    state.value.search = 'unsaved'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(persistence.error.value).toContain('Disk full')
    await persistence.retry()
    expect(saveWorktreeViewState).toHaveBeenCalledTimes(2)
    expect(persistence.error.value).toBeNull()
  })
  it('flushes a pending captured view on unmount', async () => {
    const { state, scope } = setup(); await settle()
    state.value.diffScrollTop = 900
    scope.stop(); await settle()
    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({ diffScrollTop: 900 }))
  })
  it('restores a failed snapshot after switching away and back instead of replacing it with older disk state', async () => {
    getWorktreeViewState.mockImplementation(async (path: string) => ({ status: 'ok', data: { state: { ...fixture(path), search: 'older disk state' }, recovery: null } }))
    const { state, key, path, persistence } = setup(); await settle()
    saveWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'SSD disconnected' } })
    state.value.search = 'newest unsaved A'
    state.value.graphScrollTop = 840
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(persistence.error.value).toContain('SSD disconnected')
    key.value = 'repo-2'; path.value = '/other'; state.value = fixture('/other')
    await settle(); await settle()
    key.value = 'repo-1'; path.value = '/repo'; state.value = fixture()
    await settle(); await settle()
    expect(state.value.search).toBe('newest unsaved A')
    expect(state.value.graphScrollTop).toBe(840)
    expect(getWorktreeViewState.mock.calls.filter(([path]) => path === '/repo')).toHaveLength(1)
    expect(saveWorktreeViewState).toHaveBeenCalledTimes(1)
    expect(persistence.error.value).toContain('SSD disconnected')
    await persistence.retry()
    expect(saveWorktreeViewState).toHaveBeenLastCalledWith(expect.objectContaining({ worktreePath: '/repo', search: 'newest unsaved A', graphScrollTop: 840 }))
    expect(persistence.error.value).toBeNull()
  })
  it('retains a failed unmount flush for a remounted view and gives the new instance ownership of retry', async () => {
    getWorktreeViewState.mockResolvedValue({ status: 'ok', data: { state: { ...fixture(), search: 'older disk state' }, recovery: null } })
    const first = setup(); await settle()
    first.state.value.search = 'unsaved before unmount'
    first.state.value.diffScrollTop = 900
    saveWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'SSD unavailable' } })
    first.scope.stop()
    const second = setup()
    await settle(); await settle()
    expect(saveWorktreeViewState).toHaveBeenCalledTimes(1)
    expect(getWorktreeViewState).toHaveBeenCalledTimes(1)
    expect(second.state.value.search).toBe('unsaved before unmount')
    expect(second.state.value.diffScrollTop).toBe(900)
    expect(second.persistence.error.value).toContain('SSD unavailable')
    await second.persistence.retry()
    expect(saveWorktreeViewState).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'unsaved before unmount', diffScrollTop: 900 }))
    expect(second.persistence.error.value).toBeNull()
  })
  it('rejects malformed state and oversized scroll coordinates', () => {
    const valid = fixture()
    expect(isWorktreeViewState(valid)).toBe(true)
    expect(isWorktreeViewState({ ...valid, graphScrollTop: -1 })).toBe(false)
    expect(isWorktreeViewState({ ...valid, diffScrollTop: Number.MAX_SAFE_INTEGER })).toBe(false)
    expect(isWorktreeViewState({ ...valid, inspection: { path: '/repo', comparison: 'invalid', selectedPath: null } })).toBe(false)
    expect(isWorktreeViewState({ ...valid, layout: null })).toBe(false)
  })
})

it('the storage retry button retries a failed read without treating its pointer event as view editing', async () => {
  getWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Temporarily busy' } })
    .mockResolvedValueOnce({ status: 'ok', data: { state: { ...fixture(), search: 'saved query' }, recovery: null } })
  const { persistence, state } = setup(); await settle()
  const button = document.createElement('button')
  button.dataset.ui = 'repo.view-state.retry'
  button.addEventListener('pointerdown', persistence.interact)
  document.body.append(button)
  button.dispatchEvent(new Event('pointerdown', { bubbles: true }))
  await persistence.retry()
  button.remove()
  expect(getWorktreeViewState).toHaveBeenCalledTimes(2)
  expect(state.value.search).toBe('saved query')
  expect(persistence.error.value).toBeNull()
  expect(saveWorktreeViewState).not.toHaveBeenCalled()
})


it('restores omitted defaulted scroll fields as zero but rejects malformed present values', async () => {
  const legacy = fixture()
  delete legacy.graphScrollTop
  delete legacy.diffScrollTop
  delete legacy.diffScrollLeft
  getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: { state: legacy, recovery: null } })
  const { restore } = setup(); await settle()
  expect(restore).toHaveBeenCalledWith(expect.objectContaining({ graphScrollTop: 0, diffScrollTop: 0, diffScrollLeft: 0 }), expect.any(Function))
  expect(normalizeWorktreeViewState({ ...legacy, graphScrollTop: null })).toBeNull()
  expect(normalizeWorktreeViewState({ ...legacy, diffScrollTop: '10' })).toBeNull()
  expect(normalizeWorktreeViewState({ ...legacy, diffScrollLeft: -1 })).toBeNull()
})

it('persists independent graph filters, switches tabs, and restores them after remount', async () => {
  const views = new Map<string, WorktreeViewState>()
  saveWorktreeViewState.mockImplementation(async (state: WorktreeViewState) => {
    views.set(state.worktreePath, structuredClone(state))
    return { status: 'ok', data: null }
  })
  getWorktreeViewState.mockImplementation(async (path: string) => ({ status: 'ok', data: { state: views.get(path) ?? null, recovery: null } }))
  const first = setup(); await settle()
  toggleHiddenGraphRef('/repo', 'refs/heads/topic')
  await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
  expect(views.size).toBe(1)
  expect(views.get('/repo')?.graphSeedFilter).toEqual({ hiddenRefs: ['refs/heads/topic'], soloRef: null })
  first.key.value = 'other'; first.path.value = '/other'; first.state.value = fixture('/other')
  await settle(); await settle()
  toggleSoloGraphRef('/other', 'refs/heads/main')
  await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
  expect(views.size).toBe(2)
  expect(graphSeedFilterFor('/repo')?.hiddenRefs).toEqual(['refs/heads/topic'])
  first.scope.stop(); await settle()
  clearGraphSeedFilters()
  const second = setup(); await settle(); await settle()
  expect(second.restore).toHaveBeenCalled()
  expect(graphSeedFilterFor('/repo')).toEqual(views.get('/repo')?.graphSeedFilter)
  expect(isWorktreeViewState({ ...fixture(), graphSeedFilter: { hiddenRefs: [1], soloRef: null } })).toBe(false)
})

describe('remote worktree view persistence', () => {
  function setupRemote(endpoint = 'remote://session-1/grant-1') {
    const key = ref<string | null>('tab-remote')
    const path = ref<string | null>(endpoint)
    const ready = ref(true)
    const state = ref(fixture(endpoint))
    const restore = vi.fn(async (saved: WorktreeViewState): Promise<string | null> => { state.value = saved; return null })
    const scope = effectScope(); scopes.push(scope)
    const persistence = scope.run(() => useWorktreeViewPersistence({ key, path, ready, capture: () => state.value, restore }))!
    return { key, path, state, restore, persistence, scope }
  }

  it('remembers remote view state in memory without issuing local save or get IPC, and restores on switch back', async () => {
    const endpoint = 'remote://session-1/grant-1'
    const { key, path, state, restore } = setupRemote(endpoint)
    await settle()
    expect(getWorktreeViewState).not.toHaveBeenCalled()
    expect(saveWorktreeViewState).not.toHaveBeenCalled()

    state.value.search = 'remote query'
    state.value.layout.explorerWidth = 340
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(saveWorktreeViewState).not.toHaveBeenCalled()

    key.value = 'tab-local'; path.value = '/local'; state.value = fixture('/local')
    await settle(); await settle()
    expect(getWorktreeViewState).toHaveBeenCalledWith('/local')
    expect(saveWorktreeViewState).not.toHaveBeenCalled()

    key.value = 'tab-remote'; path.value = endpoint; state.value = fixture(endpoint)
    await settle(); await settle()
    expect(restore).toHaveBeenCalledWith(expect.objectContaining({ search: 'remote query', layout: expect.objectContaining({ explorerWidth: 340 }) }), expect.any(Function))
    expect(getWorktreeViewState.mock.calls.filter(([p]) => p === endpoint)).toHaveLength(0)
    expect(saveWorktreeViewState.mock.calls.filter(([arg]) => (arg as WorktreeViewState).worktreePath === endpoint)).toHaveLength(0)
  })

  it('isolates two distinct complete remote session and grant endpoints', async () => {
    const firstEndpoint = 'remote://session-1/grant-a'
    const secondEndpoint = 'remote://session-2/grant-b'
    const { key, path, state, restore } = setupRemote(firstEndpoint)
    await settle()

    state.value.search = 'first session query'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)

    key.value = 'tab-second'; path.value = secondEndpoint; state.value = fixture(secondEndpoint)
    await settle(); await settle()
    state.value.search = 'second session query'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)

    key.value = 'tab-remote'; path.value = firstEndpoint; state.value = fixture(firstEndpoint)
    await settle(); await settle()
    expect(restore).toHaveBeenLastCalledWith(expect.objectContaining({ worktreePath: firstEndpoint, search: 'first session query' }), expect.any(Function))

    key.value = 'tab-second'; path.value = secondEndpoint; state.value = fixture(secondEndpoint)
    await settle(); await settle()
    expect(restore).toHaveBeenLastCalledWith(expect.objectContaining({ worktreePath: secondEndpoint, search: 'second session query' }), expect.any(Function))
    expect(saveWorktreeViewState).not.toHaveBeenCalled()
    expect(getWorktreeViewState).not.toHaveBeenCalled()
  })

  it('never issues local IPC on retry or unmount for remote views', async () => {
    const endpoint = 'remote://session-1/grant-1'
    const { state, persistence, scope } = setupRemote(endpoint)
    await settle()

    state.value.search = 'remote search'
    state.value.diffScrollTop = 500
    await persistence.retry()
    expect(saveWorktreeViewState).not.toHaveBeenCalled()
    expect(getWorktreeViewState).not.toHaveBeenCalled()

    scope.stop()
    await settle()
    expect(saveWorktreeViewState).not.toHaveBeenCalled()
  })

  it('preserves background local failure visibility and local flush-before-switch when remote is activated', async () => {
    const first = setup(); await settle()
    saveWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'SSD disconnected' } })
    first.state.value.search = 'local edit'
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(first.persistence.error.value).toContain('SSD disconnected')

    first.key.value = 'tab-remote'; first.path.value = 'remote://session-1/grant-1'; first.state.value = fixture('remote://session-1/grant-1')
    await settle(); await settle()
    expect(first.persistence.error.value).toContain('SSD disconnected')

    await first.persistence.retry()
    expect(saveWorktreeViewState).toHaveBeenLastCalledWith(expect.objectContaining({ worktreePath: '/repo', search: 'local edit' }))
    expect(first.persistence.error.value).toBeNull()
  })
})
