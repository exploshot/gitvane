import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import type { IpcError, NormalizedPullRequest, PrPageResponse, ProviderRepository } from '@/types/generated/bindings'

const api = vi.hoisted(() => {
  class PullRequestApiError extends Error {
    ipcError: IpcError
    constructor(ipcError: IpcError) {
      super(ipcError.message)
      this.ipcError = ipcError
    }
  }
  return {
    PullRequestApiError,
    syncPullRequests: vi.fn(),
    listCachedPullRequests: vi.fn(),
  }
})
vi.mock('@/api/pullRequests', () => api)

const repository: ProviderRepository = {
  connectionId: 'github|account-1', remoteId: '42', fullPath: 'group/project',
  webUrl: 'https://github.com/group/project', canWrite: true,
}

const otherRepository: ProviderRepository = {
  connectionId: 'github|account-1', remoteId: '7', fullPath: 'group/other',
  webUrl: 'https://github.com/group/other', canWrite: true,
}

const ACCOUNT_ID = 'account-1'
const OTHER_ACCOUNT_ID = 'account-2'

function pr(overrides: Partial<NormalizedPullRequest> = {}): NormalizedPullRequest {
  return {
    id: overrides.id ?? `pr-${overrides.number ?? 1}`,
    providerRepositoryId: 'repo-1',
    remotePullRequestId: String(overrides.number ?? 1),
    number: 1,
    title: 'Add feature',
    state: 'open',
    headOid: 'a'.repeat(40),
    fetchedAt: 1_700_000_000,
    baseOid: 'b'.repeat(40),
    author: 'octocat',
    labels: [],
    reviewDecision: null,
    providerUpdatedAt: 1_699_000_000,
    ...overrides,
  }
}

function page(overrides: Partial<PrPageResponse> = {}): PrPageResponse {
  return {
    items: [], page: 0, limit: 50, returned: 0, truncated: false,
    freshness: { kind: 'fresh', fetchedAt: 1_700_000_000 }, providerAccountId: ACCOUNT_ID,
    ...overrides,
  }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
})

describe('pull request dashboard store', () => {
  it('loads the default open filter page and exposes the returned items', async () => {
    const items = [pr({ number: 3 }), pr({ number: 1 }), pr({ number: 2 })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))
    const store = usePullRequestDashboardStore()

    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    const population = store.displayItems.length
    expect(population).toBe(3)
    expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, 'open', 0, 50)
    expect(store.displayItems.map(item => item.number)).toEqual([3, 2, 1])
  })

  it('switches filter pills and reissues a scoped cache read', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    store.setFilter('closed')
    await vi.waitFor(() => expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, 'closed', 0, 50))
    expect(store.filter).toBe('closed')
  })

  it('reports an unsupported sync instead of a silent idle state', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    await store.refresh()

    expect(store.syncUnsupported).toBe(true)
    expect(store.syncError).toBeNull()
    expect(store.emptyState).toBe('syncUnsupported')
  })

  it('exposes the status of a completed sync through the shared status map', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 2, status: 'partial', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    await store.refresh()

    expect(store.syncStatus).toBe('partial')
    expect(store.syncUnsupported).toBe(false)
  })

  it('reports the offline empty state from an empty offline snapshot', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ items: [], returned: 0, freshness: { kind: 'offline' } }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    expect(store.emptyState).toBe('offline')
  })

  it('reports noOpenPrs for a fresh but empty snapshot', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ items: [], returned: 0 }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    expect(store.emptyState).toBe('noOpenPrs')
  })

  it('reports filteredOut when a search query excludes every cached item', async () => {
    const items = [pr({ number: 1, title: 'Alpha' })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    expect(store.displayItems).toHaveLength(1)

    store.setSearchQuery('no-such-title')

    expect(store.displayItems).toHaveLength(0)
    expect(store.emptyState).toBe('filteredOut')
  })

  it('loads further pages while searching so matches outside the first page are found', async () => {
    api.listCachedPullRequests.mockResolvedValueOnce(page({ items: [pr({ number: 1, title: 'Alpha' })], returned: 50 }))
    api.listCachedPullRequests.mockResolvedValueOnce(page({ items: [pr({ number: 83, title: 'Beta' })], page: 1, returned: 1 }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    store.setSearchQuery('beta')
    await vi.waitFor(() => expect(store.displayItems).toHaveLength(1))

    const population = store.displayItems.length
    expect(population).toBe(1)
    expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, 'open', 1, 50)
    expect(store.displayItems[0]?.number).toBe(83)
  })

  it('keeps cached items and surfaces the sync error when a refresh fails', async () => {
    const items = [pr({ number: 1 })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    api.syncPullRequests.mockRejectedValue(new api.PullRequestApiError({ code: 'transport', message: 'No network connection.' }))
    await store.refresh()

    expect(store.syncState).toBe('error')
    expect(store.syncError).toBe('No network connection.')
    expect(store.emptyState).toBe('none')
    expect(store.items).toHaveLength(1)
  })

  it('holds syncState at syncing until the refresh promise settles', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    let resolveSync!: (value: unknown) => void
    api.syncPullRequests.mockImplementation(() => new Promise(resolve => { resolveSync = resolve }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    const refreshing = store.refresh()
    expect(store.syncState).toBe('syncing')

    resolveSync({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    await refreshing

    expect(store.syncState).toBe('idle')
  })

  it('drops an out-of-order cache read after the repository changes', async () => {
    let resolveFirst!: (value: PrPageResponse) => void
    let resolveSecond!: (value: PrPageResponse) => void
    api.listCachedPullRequests
      .mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { resolveFirst = resolve }))
      .mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { resolveSecond = resolve }))
    const store = usePullRequestDashboardStore()

    store.setRepository(repository)
    store.setRepository(otherRepository)

    resolveSecond(page({ items: [pr({ number: 2 })], returned: 1 }))
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    resolveFirst(page({ items: [pr({ number: 9 })], returned: 1 }))
    await new Promise(resolve => setTimeout(resolve, 0))

    const population = store.displayItems.length
    expect(population).toBe(1)
    expect(store.displayItems[0]?.number).toBe(2)
  })

  it('drops an out-of-order cache read after the filter changes', async () => {
    let resolveOpen!: (value: PrPageResponse) => void
    let resolveMerged!: (value: PrPageResponse) => void
    api.listCachedPullRequests
      .mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { resolveOpen = resolve }))
      .mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { resolveMerged = resolve }))
    const store = usePullRequestDashboardStore()

    store.setRepository(repository)
    store.setFilter('merged')

    resolveMerged(page({ items: [pr({ number: 2 })], returned: 1 }))
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    resolveOpen(page({ items: [pr({ number: 9 })], returned: 1 }))
    await new Promise(resolve => setTimeout(resolve, 0))

    expect(store.filter).toBe('merged')
    const population = store.displayItems.length
    expect(population).toBe(1)
    expect(store.displayItems[0]?.number).toBe(2)
  })

  it('drops an older page response after page zero reloads', async () => {
    let resolveOldPage!: (value: PrPageResponse) => void
    let resolveReload!: (value: PrPageResponse) => void
    api.listCachedPullRequests
      .mockResolvedValueOnce(page({ items: [pr({ number: 1 })], returned: 50 }))
      .mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { resolveOldPage = resolve }))
      .mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { resolveReload = resolve }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    const loadingMore = store.loadMore()
    const reloading = store.reload()
    resolveReload(page({ items: [pr({ number: 2 })], returned: 1, providerAccountId: OTHER_ACCOUNT_ID }))
    await reloading
    resolveOldPage(page({ items: [pr({ number: 9 })], page: 1, returned: 1 }))
    await loadingMore

    expect(api.listCachedPullRequests).toHaveBeenCalledTimes(3)
    expect(store.items.map(item => item.number)).toEqual([2])
    expect(store.page).toBe(0)
    expect(store.providerAccountId).toBe(OTHER_ACCOUNT_ID)
    expect(store.loadState).toBe('ready')
  })

  it('clamps roving selection across a populated list without underflow or overflow', async () => {
    const items = [pr({ number: 1 }), pr({ number: 2 })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    const population = store.displayItems.length
    expect(population).toBe(2)

    store.selectPrevious()
    expect(store.selectedIndex).toBe(0)
    store.selectNext()
    store.selectNext()
    store.selectNext()
    expect(store.selectedIndex).toBe(1)
  })

  it('clamps the roving selection when a reload shrinks the list', async () => {
    const items = [pr({ number: 1 }), pr({ number: 2 }), pr({ number: 3 })]
    api.listCachedPullRequests.mockResolvedValueOnce(page({ items, returned: items.length }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    store.selectIndex(2)
    expect(store.selectedIndex).toBe(2)

    api.listCachedPullRequests.mockResolvedValueOnce(page({ items: [pr({ number: 1 })], returned: 1 }))
    await store.loadPage(0)

    expect(store.selectedIndex).toBe(0)
  })

  it('stops offering further pages at the store window limit', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ returned: 50 }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    await store.loadPage(40)

    expect(store.hasMore).toBe(false)
  })

  it('resets sync state when the repository changes', async () => {
    const items = [pr({ number: 1 })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    api.syncPullRequests.mockRejectedValue(new api.PullRequestApiError({ code: 'transport', message: 'No network connection.' }))
    await store.refresh()
    expect(store.syncState).toBe('error')

    store.setRepository(otherRepository)

    expect(store.syncState).toBe('idle')
    expect(store.syncError).toBeNull()
    expect(store.lastSyncSummary).toBeNull()
  })

  it('surfaces the provider account id carried by a cached listing', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ providerAccountId: ACCOUNT_ID }))
    const store = usePullRequestDashboardStore()

    expect(store.providerAccountId).toBeNull()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    expect(store.providerAccountId).toBe(ACCOUNT_ID)
  })

  it('surfaces the provider account id carried by a synced sync summary', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ providerAccountId: ACCOUNT_ID }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: OTHER_ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    await store.refresh()

    expect(store.providerAccountId).toBe(OTHER_ACCOUNT_ID)
  })

  it('clears the provider account id to unavailable on an unsupported sync', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ providerAccountId: ACCOUNT_ID }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    expect(store.providerAccountId).toBe(ACCOUNT_ID)

    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    await store.refresh()

    expect(store.providerAccountId).toBeNull()
  })

  it('clears the provider account id to unavailable while the repository changes', async () => {
    api.listCachedPullRequests.mockResolvedValueOnce(page({ providerAccountId: ACCOUNT_ID }))
    let resolveOther!: (value: PrPageResponse) => void
    api.listCachedPullRequests.mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { resolveOther = resolve }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    expect(store.providerAccountId).toBe(ACCOUNT_ID)

    store.setRepository(otherRepository)
    expect(store.providerAccountId).toBeNull()

    resolveOther(page({ providerAccountId: OTHER_ACCOUNT_ID }))
    await vi.waitFor(() => expect(store.providerAccountId).toBe(OTHER_ACCOUNT_ID))
  })
})
