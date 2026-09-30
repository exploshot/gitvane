import { effectScope, nextTick, ref } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { clearGraphSeedFilters, graphSeedFilterFor, toggleHiddenGraphRef, toggleSoloGraphRef } from '@/composables/graphSeedFilter'
import { isWorktreeViewState, normalizeWorktreeViewState, useWorktreeViewPersistence } from '@/composables/useWorktreeViewPersistence'
import { EXPLORER_EXPANSION_MAX_KEY_BYTES, EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES, WORKTREE_VIEW_STATE_CANONICAL_PATH_HEADROOM_BYTES, WORKTREE_VIEW_STATE_CANONICAL_PATH_MAX_BYTES, WORKTREE_VIEW_STATE_FRAMING_BYTES, WORKTREE_VIEW_STATE_IDENTITY_HEADROOM_BYTES, WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES } from '@/constants/explorer'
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
  clearGraphSeedFilters(); vi.useFakeTimers(); vi.resetAllMocks()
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
  it.each([33 * 1024, 50 * 1024])('fits expansion state beside a %i-byte search before saving the complete view', async searchBytes => {
    const { state } = setup(); await settle()
    state.value.search = 's'.repeat(searchBytes)
    state.value.explorerSections = Object.fromEntries(Array.from({ length: 31 }, (_, index) => {
      const prefix = `remote:origin:${index}:`
      return [`${prefix}${'x'.repeat(EXPLORER_EXPANSION_MAX_KEY_BYTES - prefix.length)}`, true]
    }))
    const withoutSections = { ...state.value, explorerSections: {} }
    const encodedBytes = (view: WorktreeViewState) => WORKTREE_VIEW_STATE_FRAMING_BYTES
      + new TextEncoder().encode(JSON.stringify([view.worktreePath, view])).length
    expect(encodedBytes(withoutSections)).toBeLessThan(WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES)
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    const saved = saveWorktreeViewState.mock.lastCall?.[0] as WorktreeViewState
    expect(saved.search).toBe(state.value.search)
    expect(new TextEncoder().encode(JSON.stringify(saved.explorerSections)).length).toBeLessThanOrEqual(EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES)
    expect(encodedBytes(saved)).toBeLessThanOrEqual(WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES)
  })
  it('reserves worst-case escaped canonical path headroom at the path limit', async () => {
    const displayedPath = '/repo'
    const pathComponentMaxBytes = 255
    let remainingPathBytes = WORKTREE_VIEW_STATE_CANONICAL_PATH_MAX_BYTES - 2
    const pathComponents: string[] = []
    while (remainingPathBytes > 0) {
      const componentBytes = Math.min(pathComponentMaxBytes, remainingPathBytes)
      pathComponents.push('\u0001'.repeat(componentBytes))
      remainingPathBytes -= componentBytes
      if (remainingPathBytes > 0) remainingPathBytes -= 1
    }
    const canonicalPath = `/${pathComponents.join('/')}`
    const { state } = setup(); await settle()
    state.value.worktreePath = displayedPath
    state.value.search = 's'.repeat(20 * 1024)
    state.value.explorerSections = Object.fromEntries(Array.from({ length: 31 }, (_, index) => {
      const prefix = `remote:origin:${index}:`
      return [`${prefix}${'x'.repeat(EXPLORER_EXPANSION_MAX_KEY_BYTES - prefix.length)}`, true]
    }))
    await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    const saved = saveWorktreeViewState.mock.lastCall?.[0] as WorktreeViewState
    const canonicalState = { ...saved, worktreePath: canonicalPath }
    const identity = 'directory:18446744073709551615:18446744073709551615'
    const encodedBytes = WORKTREE_VIEW_STATE_FRAMING_BYTES
      + new TextEncoder().encode(JSON.stringify([identity, canonicalState])).length
    expect(saved.worktreePath).toBe(displayedPath)
    expect(new TextEncoder().encode(canonicalPath).length).toBe(WORKTREE_VIEW_STATE_CANONICAL_PATH_MAX_BYTES - 1)
    expect(new TextEncoder().encode(JSON.stringify(canonicalPath)).length - canonicalPath.length)
      .toBeLessThanOrEqual(WORKTREE_VIEW_STATE_CANONICAL_PATH_HEADROOM_BYTES)
    expect(encodedBytes).toBeLessThanOrEqual(WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES)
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
  it('lets deliberate input cancel a delayed restore without losing the new input', async () => {
    let resolve!: (value: unknown) => void
    getWorktreeViewState.mockImplementation(() => new Promise(done => { resolve = done }))
    const { state, restore, persistence } = setup(); await settle()
    persistence.interact(); state.value.search = 'my query'
    resolve({ status: 'ok', data: { state: { ...fixture(), search: 'old query' }, recovery: null } })
    await settle(); await vi.advanceTimersByTimeAsync(VIEW_STATE_SAVE_DELAY_MS)
    expect(restore).not.toHaveBeenCalled()
    expect(saveWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({ search: 'my query' }))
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
