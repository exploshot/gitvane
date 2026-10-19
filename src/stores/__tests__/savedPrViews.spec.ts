import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import {
  SAVED_PR_VIEW_ACCOUNT_ID,
  customView,
  idsAfterMove,
  matchPreview,
  ownedIdCount,
  ownedIdsOf,
  rejectedPreset,
  savedPrViewPage,
} from '@/tests/support/savedPrViewFixtures'

const mockCommands = vi.hoisted(() => ({
  listSavedPrViews: vi.fn(),
  upsertSavedPrView: vi.fn(),
  deleteSavedPrView: vi.fn(),
  reorderSavedPrViews: vi.fn(),
  previewSavedPrViewMatches: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

function resetCommands(): void {
  for (const command of Object.values(mockCommands)) command.mockReset()
  mockCommands.listSavedPrViews.mockResolvedValue({ status: 'ok', data: savedPrViewPage() })
  mockCommands.previewSavedPrViewMatches.mockResolvedValue({ status: 'ok', data: matchPreview() })
  mockCommands.reorderSavedPrViews.mockResolvedValue({ status: 'ok', data: null })
  mockCommands.deleteSavedPrView.mockResolvedValue({ status: 'ok', data: null })
  mockCommands.upsertSavedPrView.mockResolvedValue({ status: 'ok', data: customView({ id: 'custom-3', sortOrder: 6 }) })
}

function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}

beforeEach(() => {
  setActivePinia(createPinia())
  resetCommands()
})

async function loadedStore() {
  const store = useSavedPrViewsStore()
  store.setAccount(SAVED_PR_VIEW_ACCOUNT_ID)
  await flushPromises()
  return store
}

describe('savedPrViews store', () => {
  it('dismisses the saved view load failure after the same account loads', async () => {
    mockCommands.listSavedPrViews.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'load failed' } })
    const store = useSavedPrViewsStore()
    store.setAccount(SAVED_PR_VIEW_ACCOUNT_ID)
    await flushPromises()
    const failureKey = JSON.stringify(['saved-pr-view-load-error', SAVED_PR_VIEW_ACCOUNT_ID])
    expect(useMessagesStore().items.map(item => item.key)).toContain(failureKey)
    expect(await store.load()).toBe(true)
    expect(useMessagesStore().items.map(item => item.key)).not.toContain(failureKey)
  })

  it('renders presets and custom rules as one set ordered by sortOrder', async () => {
    const page = savedPrViewPage()
    const owned = ownedIdsOf(page)
    expect(owned).toHaveLength(ownedIdCount(page))
    expect(owned.length).toBeGreaterThan(1)

    const store = await loadedStore()

    expect(store.loadState).toBe('ready')
    expect(store.entries).toHaveLength(owned.length)
    expect(store.orderedIds).toEqual(['preset-0', 'preset-1', 'preset-2', 'custom-1', 'custom-2'])
    expect(store.entries.filter(entry => entry.kind === 'rejected')).toHaveLength(page.rejected.length)
    expect(store.entries.filter(entry => entry.kind === 'evaluable')).toHaveLength(page.views.length)
  })

  it('keeps a rejected preset in its sortOrder position with its typed reason', async () => {
    mockCommands.listSavedPrViews.mockResolvedValue({
      status: 'ok',
      data: savedPrViewPage({
        views: [customView({ id: 'custom-first', sortOrder: 0 })],
        rejected: [rejectedPreset(1), rejectedPreset(2)],
      }),
    })
    const store = await loadedStore()

    expect(store.entries).toHaveLength(3)
    const rejected = store.entries[1]
    expect(rejected.kind).toBe('rejected')
    expect(rejected.id).toBe('preset-1')
    if (rejected.kind === 'rejected') {
      expect(rejected.rejection.reason).toEqual({ kind: 'unsupportedPredicate', predicate: 'ci_status' })
    }
  })

  it('names every owned id, rejected rows included, when reordering', async () => {
    const store = await loadedStore()
    const owned = [...store.orderedIds]
    expect(owned).toHaveLength(ownedIdCount(savedPrViewPage()))
    expect(owned.indexOf('custom-1')).toBeGreaterThan(0)

    const moved = await store.reorder('custom-1', -1)
    await flushPromises()

    expect(moved).toBe(true)
    expect(mockCommands.reorderSavedPrViews).toHaveBeenCalledTimes(1)
    const [accountId, sent] = mockCommands.reorderSavedPrViews.mock.calls[0]
    expect(accountId).toBe(SAVED_PR_VIEW_ACCOUNT_ID)
    expect(sent).toHaveLength(owned.length)
    expect(new Set(sent)).toEqual(new Set(owned))
    expect(sent).toEqual(idsAfterMove(owned, 'custom-1', -1))
    expect(sent).not.toEqual(owned)
  })

  it('refuses to reorder a truncated page rather than sending a partial order', async () => {
    mockCommands.listSavedPrViews.mockResolvedValue({
      status: 'ok',
      data: savedPrViewPage({ truncated: true }),
    })
    const store = await loadedStore()

    expect(store.entries.length).toBeGreaterThan(1)
    expect(store.truncated).toBe(true)
    expect(store.reorderable).toBe(false)
    expect(await store.reorder('custom-1', -1)).toBe(false)
    expect(mockCommands.reorderSavedPrViews).not.toHaveBeenCalled()
  })

  it('surfaces a truncated match preview instead of an exact count', async () => {
    mockCommands.previewSavedPrViewMatches.mockResolvedValue({
      status: 'ok',
      data: matchPreview({ matched: 2000, truncated: true }),
    })
    const store = await loadedStore()

    const counted = Object.keys(store.matchCounts)
    expect(counted).toHaveLength(savedPrViewPage().views.length)
    expect(store.matchCounts['custom-1'].truncated).toBe(true)
    expect(store.matchCounts['custom-1'].limit).toBe(2000)
  })

  it('counts matches for every evaluable view and for no rejected row', async () => {
    const store = await loadedStore()

    expect(mockCommands.previewSavedPrViewMatches).toHaveBeenCalledTimes(store.views.length)
    expect(store.views.length).toBeGreaterThan(0)
    expect(Object.keys(store.matchCounts).sort()).toEqual(store.views.map(view => view.id).sort())
    for (const entry of store.entries.filter(candidate => candidate.kind === 'rejected')) {
      expect(store.matchCounts[entry.id]).toBeUndefined()
    }
  })

  it('drives the pull request dashboard filter from the selected view', async () => {
    mockCommands.listSavedPrViews.mockResolvedValue({
      status: 'ok',
      data: savedPrViewPage({ views: [customView({ filter: { state: 'merged' } })], rejected: [] }),
    })
    const store = await loadedStore()
    const dashboard = usePullRequestDashboardStore()
    expect(dashboard.filter).toBe('open')

    store.select('custom-1')

    expect(store.selectedViewId).toBe('custom-1')
    expect(dashboard.activeView).toEqual({ accountId: SAVED_PR_VIEW_ACCOUNT_ID, filter: { state: 'merged' } })
  })

  it('passes every clause of a selected view to the list', async () => {
    mockCommands.listSavedPrViews.mockResolvedValue({
      status: 'ok',
      data: savedPrViewPage({
        views: [customView({ filter: { and: [{ state: 'open' }, { author: 'ada' }] } })],
        rejected: [],
      }),
    })
    const store = await loadedStore()

    store.select('custom-1')

    expect(usePullRequestDashboardStore().activeView).toEqual({
      accountId: SAVED_PR_VIEW_ACCOUNT_ID,
      filter: { and: [{ state: 'open' }, { author: 'ada' }] },
    })
  })

  it('reloads after a save and after a delete', async () => {
    const store = await loadedStore()
    expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(1)

    await store.save({ id: null, name: 'New', filter: { state: 'open' }, sortOrder: store.nextSortOrder })
    await flushPromises()
    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(1)
    expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(2)

    await store.remove('custom-2')
    await flushPromises()
    expect(mockCommands.deleteSavedPrView).toHaveBeenCalledWith(SAVED_PR_VIEW_ACCOUNT_ID, 'custom-2')
    expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(3)
  })

  it('reapplies an edited selected view and clears a deleted selected view', async () => {
    const store = await loadedStore()
    const dashboard = usePullRequestDashboardStore()
    store.select('custom-1')
    const edited = customView({ filter: { state: 'closed' } })
    mockCommands.upsertSavedPrView.mockResolvedValueOnce({ status: 'ok', data: edited })
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok', data: savedPrViewPage({ views: [edited, customView({ id: 'custom-2' })], rejected: [] }),
    })

    expect(await store.save({ id: edited.id, name: edited.name, filter: edited.filter, sortOrder: edited.sortOrder })).toBe(true)
    expect(store.selectedViewId).toBe(edited.id)
    expect(dashboard.activeView?.filter).toEqual(edited.filter)

    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok', data: savedPrViewPage({ views: [customView({ id: 'custom-2' })], rejected: [] }),
    })
    expect(await store.remove(edited.id)).toBe(true)
    expect(store.selectedViewId).toBeNull()
    expect(dashboard.activeView).toBeNull()
  })

  it('reconciles an externally changed selected view on reload', async () => {
    const store = await loadedStore()
    const dashboard = usePullRequestDashboardStore()
    store.select('custom-1')
    const changed = customView({ filter: { ciStatus: 'failure' } })
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok', data: savedPrViewPage({ views: [changed], rejected: [] }),
    })

    expect(await store.load()).toBe(true)
    expect(store.selectedViewId).toBe(changed.id)
    expect(dashboard.activeView?.filter).toEqual(changed.filter)
  })

  it('reloads after a save when a same-account load finishes during the save', async () => {
    const pendingSave = deferred<unknown>()
    mockCommands.upsertSavedPrView.mockReturnValueOnce(pendingSave.promise)
    const store = await loadedStore()
    const saving = store.save({ id: null, name: 'New', filter: { state: 'open' }, sortOrder: store.nextSortOrder })
    expect(store.mutationPending).toBe(true)

    mockCommands.listSavedPrViews.mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage() })
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok',
      data: savedPrViewPage({ views: [customView({ id: 'custom-3', sortOrder: 6 })], rejected: [] }),
    })
    await store.load()
    expect(store.views.some(view => view.id === 'custom-3')).toBe(false)

    pendingSave.resolve({ status: 'ok', data: customView({ id: 'custom-3', sortOrder: 6 }) })
    expect(await saving).toBe(true)
    expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(3)
    expect(store.views.map(view => view.id)).toEqual(['custom-3'])
    expect(store.selectedViewId).toBe('custom-3')
    expect(store.mutationPending).toBe(false)
  })

  it('keeps a save pending until its reload finishes and refuses an overlapping save', async () => {
    const reload = deferred<unknown>()
    const store = await loadedStore()
    mockCommands.listSavedPrViews.mockReturnValueOnce(reload.promise)

    const saving = store.save({ id: null, name: 'First', filter: { state: 'open' }, sortOrder: store.nextSortOrder })
    await vi.waitFor(() => expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(2))

    expect(store.mutationPending).toBe(true)
    expect(await store.save({ id: null, name: 'Second', filter: { state: 'open' }, sortOrder: store.nextSortOrder })).toBe(false)
    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(1)

    reload.resolve({ status: 'ok', data: savedPrViewPage() })
    expect(await saving).toBe(true)
    expect(store.mutationPending).toBe(false)
  })

  it('keeps a save unsuccessful when its reload fails', async () => {
    const store = await loadedStore()
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'error',
      error: { code: 'savedPrView', message: 'reload failed' },
    })

    const saved = await store.save({ id: null, name: 'New', filter: { state: 'open' }, sortOrder: store.nextSortOrder })

    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(1)
    expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(2)
    expect(saved).toBe(false)
    expect(store.loadState).toBe('error')
    expect(store.loadError).toBe(SAVED_PR_VIEW_COPY.operationFailed)
    expect(store.mutationPending).toBe(false)
  })

  it('maps authentication failures from loading, counting, and saving', async () => {
    const store = await loadedStore()
    const authentication = {
      status: 'error',
      error: { code: 'credential', message: 'credential expired' },
    }

    mockCommands.listSavedPrViews.mockResolvedValueOnce(authentication)
    expect(await store.load()).toBe(false)
    expect(store.loadError).toBe(SAVED_PR_VIEW_COPY.authenticationFailed)
    expect(useToastStore().items.at(-1)?.message).toBe(SAVED_PR_VIEW_COPY.authenticationFailed)

    mockCommands.previewSavedPrViewMatches.mockResolvedValueOnce(authentication)
    await store.refreshMatchCounts()
    expect(store.countError).toBe(SAVED_PR_VIEW_COPY.authenticationFailed)
    expect(useToastStore().items.at(-1)?.message).toBe(SAVED_PR_VIEW_COPY.authenticationFailed)

    mockCommands.upsertSavedPrView.mockResolvedValueOnce(authentication)
    expect(await store.save({ id: null, name: 'New', filter: { state: 'open' }, sortOrder: store.nextSortOrder })).toBe(false)
    expect(useToastStore().items.at(-1)?.message).toBe(SAVED_PR_VIEW_COPY.authenticationFailed)
  })

  it('invalidates a save when a newer load supersedes its reload', async () => {
    const reload = deferred<unknown>()
    const store = await loadedStore()
    mockCommands.listSavedPrViews.mockReturnValueOnce(reload.promise)

    const saving = store.save({ id: null, name: 'New', filter: { state: 'open' }, sortOrder: store.nextSortOrder })
    await vi.waitFor(() => expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(2))
    await store.load()

    reload.resolve({ status: 'ok', data: savedPrViewPage() })
    expect(await saving).toBe(false)
    expect(store.loadState).toBe('ready')
    expect(store.mutationPending).toBe(false)
  })

  it('reports a save as stale when the account changes during its reload', async () => {
    const oldReload = deferred<unknown>()
    const store = await loadedStore()
    mockCommands.listSavedPrViews.mockReturnValueOnce(oldReload.promise)

    const saving = store.save({ id: null, name: 'Old', filter: { state: 'open' }, sortOrder: store.nextSortOrder })
    await vi.waitFor(() => expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(2))
    expect(mockCommands.listSavedPrViews.mock.calls[1][0]).toBe(SAVED_PR_VIEW_ACCOUNT_ID)

    store.setAccount('account-2')
    await flushPromises()
    expect(store.mutationPending).toBe(false)

    oldReload.resolve({ status: 'ok', data: savedPrViewPage() })
    expect(await saving).toBe(false)
    expect(store.providerAccountId).toBe('account-2')
    expect(store.selectedViewId).toBeNull()
  })

  it('shows a mapped toast for a refused reorder without rewriting the listed order', async () => {
    const store = await loadedStore()
    const before = store.orderedIds
    mockCommands.reorderSavedPrViews.mockResolvedValue({
      status: 'error',
      error: { code: 'savedPrView', message: 'order incomplete' },
    })

    const moved = await store.reorder('custom-1', -1)
    await flushPromises()

    expect(moved).toBe(false)
    expect(useToastStore().items.at(-1)).toMatchObject({ kind: 'error', message: SAVED_PR_VIEW_COPY.operationFailed })
    expect(useToastStore().items.at(-1)?.message).not.toContain('order incomplete')
    expect(store.orderedIds).toEqual(before)
  })

  it('shows a mapped toast for a refused edit', async () => {
    const store = await loadedStore()
    const view = customView()
    mockCommands.upsertSavedPrView.mockResolvedValue({
      status: 'error',
      error: { code: 'savedPrView', message: 'database path leaked' },
    })

    const saved = await store.save({ id: view.id, name: view.name, filter: view.filter, sortOrder: view.sortOrder })

    expect(saved).toBe(false)
    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(1)
    expect(useToastStore().items.at(-1)).toMatchObject({ kind: 'error', message: SAVED_PR_VIEW_COPY.operationFailed })
    expect(useToastStore().items.at(-1)?.message).not.toContain('database path leaked')
  })

  it('shows a mapped toast for a refused delete without removing the view', async () => {
    const store = await loadedStore()
    const before = store.orderedIds
    mockCommands.deleteSavedPrView.mockResolvedValue({
      status: 'error',
      error: { code: 'savedPrView', message: 'delete SQL leaked' },
    })

    const removed = await store.remove('custom-2')

    expect(removed).toBe(false)
    expect(mockCommands.deleteSavedPrView).toHaveBeenCalledWith(SAVED_PR_VIEW_ACCOUNT_ID, 'custom-2')
    expect(store.orderedIds).toEqual(before)
    expect(useToastStore().items.at(-1)).toMatchObject({ kind: 'error', message: SAVED_PR_VIEW_COPY.operationFailed })
    expect(useToastStore().items.at(-1)?.message).not.toContain('delete SQL leaked')
  })

  it('makes no IPC call and shows no list until an account is selected', async () => {
    const store = useSavedPrViewsStore()
    await store.load()

    expect(store.providerAccountId).toBeNull()
    expect(store.entries).toHaveLength(0)
    expect(store.reorderable).toBe(false)
    expect(mockCommands.listSavedPrViews).not.toHaveBeenCalled()
  })

  it('keeps the newest load when an earlier response arrives later', async () => {
    const older = deferred<unknown>()
    mockCommands.listSavedPrViews.mockReturnValueOnce(older.promise)
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok',
      data: savedPrViewPage({ views: [customView({ id: 'new-view' })], rejected: [] }),
    })
    const store = useSavedPrViewsStore()
    store.setAccount(SAVED_PR_VIEW_ACCOUNT_ID)

    await store.load()
    older.resolve({
      status: 'ok',
      data: savedPrViewPage({ views: [customView({ id: 'old-view' })], rejected: [] }),
    })
    await flushPromises()

    expect(store.views.map(view => view.id)).toEqual(['new-view'])
    expect(store.loadState).toBe('ready')
  })

  it('does not replace newer match counts with an earlier preview', async () => {
    const older = deferred<unknown>()
    mockCommands.previewSavedPrViewMatches.mockReturnValueOnce(older.promise)
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok',
      data: savedPrViewPage({ views: [customView({ id: 'old-view' })], rejected: [] }),
    })
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok',
      data: savedPrViewPage({ views: [customView({ id: 'new-view' })], rejected: [] }),
    })
    const store = useSavedPrViewsStore()
    store.setAccount(SAVED_PR_VIEW_ACCOUNT_ID)
    await flushPromises()

    await store.load()
    older.resolve({ status: 'ok', data: matchPreview({ matched: 99 }) })
    await flushPromises()

    expect(Object.keys(store.matchCounts)).toEqual(['new-view'])
  })

  it('settles a switched account and ignores the previous save response', async () => {
    const oldSave = deferred<unknown>()
    const newSave = deferred<unknown>()
    mockCommands.upsertSavedPrView.mockReturnValueOnce(oldSave.promise)
    mockCommands.upsertSavedPrView.mockReturnValueOnce(newSave.promise)
    const store = await loadedStore()
    const saving = store.save({ id: null, name: 'Old', filter: { state: 'open' }, sortOrder: store.nextSortOrder })
    expect(store.mutationPending).toBe(true)

    store.setAccount(null)
    expect(store.mutationPending).toBe(false)
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok',
      data: savedPrViewPage({ views: [], rejected: [] }),
    })
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'ok',
      data: savedPrViewPage({
        views: [customView({ id: 'new-saved-view', providerAccountId: 'account-2' })],
        rejected: [],
      }),
    })
    store.setAccount('account-2')
    await flushPromises()
    const nextSaving = store.save({ id: null, name: 'New', filter: { state: 'open' }, sortOrder: store.nextSortOrder })
    expect(store.mutationPending).toBe(true)
    oldSave.resolve({ status: 'ok', data: customView({ id: 'old-saved-view' }) })

    expect(await saving).toBe(false)
    expect(store.selectedViewId).toBeNull()
    expect(store.mutationPending).toBe(true)
    newSave.resolve({ status: 'ok', data: customView({ id: 'new-saved-view', providerAccountId: 'account-2' }) })
    expect(await nextSaving).toBe(true)
    expect(store.selectedViewId).toBe('new-saved-view')
    expect(store.mutationPending).toBe(false)
  })
})
