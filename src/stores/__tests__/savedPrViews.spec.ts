import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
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
    expect(store.selectedApplication).toBe('exact')
    expect(dashboard.filter).toBe('merged')
  })

  it('marks a selected view as only partially applied when the list cannot express it', async () => {
    mockCommands.listSavedPrViews.mockResolvedValue({
      status: 'ok',
      data: savedPrViewPage({
        views: [customView({ filter: { and: [{ state: 'open' }, { author: 'ada' }] } })],
        rejected: [],
      }),
    })
    const store = await loadedStore()

    store.select('custom-1')

    expect(store.selectedApplication).toBe('partial')
    expect(usePullRequestDashboardStore().filter).toBe('open')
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

  it('reports a refused reorder without rewriting the listed order', async () => {
    const store = await loadedStore()
    const before = store.orderedIds
    mockCommands.reorderSavedPrViews.mockResolvedValue({
      status: 'error',
      error: { code: 'savedPrView', message: 'order incomplete' },
    })

    const moved = await store.reorder('custom-1', -1)
    await flushPromises()

    expect(moved).toBe(false)
    expect(store.mutationError).toBe('order incomplete')
    expect(store.orderedIds).toEqual(before)
  })

  it('makes no IPC call and shows no list until an account is selected', async () => {
    const store = useSavedPrViewsStore()
    await store.load()

    expect(store.providerAccountId).toBeNull()
    expect(store.entries).toHaveLength(0)
    expect(store.reorderable).toBe(false)
    expect(mockCommands.listSavedPrViews).not.toHaveBeenCalled()
  })
})
