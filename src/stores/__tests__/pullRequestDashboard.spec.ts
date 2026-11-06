import { PR_DISPLAY_UNAVAILABLE } from '@/constants/pullRequestDashboard'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import * as providerMappingCache from '@/composables/providerRepositoryMappingCache'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { PR_DASHBOARD_COPY, PR_PAGE_SIZE, PR_STALE_REASON_COPY } from '@/constants/pullRequestDashboard'
import { PR_AUTO_SYNC } from '@/constants/pullRequestAutoSync'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { customView, matchPreview } from '@/tests/support/savedPrViewFixtures'
import type { IpcError, NormalizedPullRequest, PrPageResponse, PrQuery, ProviderRepository } from '@/types/generated/bindings'

const savedViewApi = vi.hoisted(() => ({ listSavedPrViewMatches: vi.fn(), previewSavedPrViewMatches: vi.fn() }))
vi.mock('@/api/savedPrViews', () => savedViewApi)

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
const LONG_PROVIDER_INTERVAL_MS = PR_AUTO_SYNC.failureBackoffMs * 2
const MANY_OPEN_PR_COUNT = 600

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
    display: PR_DISPLAY_UNAVAILABLE,
    ...overrides,
  }
}

function page(overrides: Partial<PrPageResponse> = {}): PrPageResponse {
  return {
    items: [], page: 0, limit: 50, returned: 0, truncated: false,
    freshness: { kind: 'fresh', fetchedAt: 1_700_000_000 }, providerAccountId: ACCOUNT_ID,
    needsFactRefresh: false,
    ...overrides,
  }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
})
afterEach(() => { vi.restoreAllMocks() })

describe('pull request dashboard store', () => {
  it('pauses scheduled and event driven sync when General auto sync is off', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    store.setAutomaticSyncEnabled(false)
    expect(store.nextAutomaticSyncAt()).toBeNull()
    await store.autoRefresh()
    await store.triggerRefresh()
    expect(api.syncPullRequests).not.toHaveBeenCalled()
    store.setAutomaticSyncEnabled(true)
    expect(store.automaticSyncEnabled).toBe(true)
  })
  it('keeps a running sync out of the message centre', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'stale', fetchedAt: null, reason: 'refreshInProgress' } }))
    api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    expect(useMessagesStore().items.filter(item => item.severity === 'warning')).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })
  it('warns once, naming the repository, for a stalled sync', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'stale', fetchedAt: null, reason: 'refreshStalled' } }))
    api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    const warnings = useMessagesStore().items.filter(item => item.severity === 'warning')
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.text).toBe(PR_DASHBOARD_COPY.staleUnknown(repository.fullPath, PR_STALE_REASON_COPY.refreshStalled))
    expect(warnings[0]?.text).toContain(repository.fullPath)
  })
  it('loads an account-wide saved view before a repository mounts', async () => {
    savedViewApi.listSavedPrViewMatches.mockResolvedValue({
      rows: [{ pullRequest: pr(), repositoryRemoteId: otherRepository.remoteId, repositoryFullPath: otherRepository.fullPath }],
      truncated: false,
    })
    const store = usePullRequestDashboardStore()
    store.setSavedView(ACCOUNT_ID, { assignee: 'octocat' })
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    expect(store.items).toHaveLength(1)
    expect(store.viewRows[0]?.repositoryRemoteId).toBe(otherRepository.remoteId)
    expect(api.listCachedPullRequests).not.toHaveBeenCalled()
    expect(api.syncPullRequests).not.toHaveBeenCalled()
  })

  it('maps a saved view query failure to a toast without exposing the IPC message', async () => {
    const rawMessage = 'sqlite internal query detail'
    api.listCachedPullRequests.mockResolvedValue(page())
    savedViewApi.listSavedPrViewMatches.mockRejectedValue(new api.PullRequestApiError({ code: 'validation', message: rawMessage }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    store.setSavedView(ACCOUNT_ID, { state: 'open' })
    await vi.waitFor(() => expect(store.loadState).toBe('error'))
    const toasts = useToastStore().items
    expect(toasts.length).toBeGreaterThan(0)
    expect(toasts.at(-1)?.message).toBe(PR_DASHBOARD_COPY.listValidationError)
    expect(store.listError).toBe(PR_DASHBOARD_COPY.listValidationError)
    expect(toasts.map(toast => toast.message).join(' ')).not.toContain(rawMessage)
  })
  it.each([
    { and: [{ state: 'open' }, { assignee: '@me' }] },
    { and: [{ state: 'open' }, { reviewRequested: '@me' }] },
    { and: [{ state: 'open' }, { ciStatus: 'failure' }] },
    { and: [{ state: 'open' }, { stackedOnMyBranches: '@me' }] },
  ] as PrQuery[])('uses the full default view query for %j', async (filter) => {
    const matches = [pr({ id: 'view-1', number: 1 }), pr({ id: 'view-2', number: 2 })]
    savedViewApi.listSavedPrViewMatches.mockResolvedValue({
      rows: matches.map(pullRequest => ({ pullRequest, repositoryRemoteId: repository.remoteId, repositoryFullPath: repository.fullPath })),
      truncated: false,
    })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    store.setSavedView(ACCOUNT_ID, filter)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    expect(savedViewApi.listSavedPrViewMatches).toHaveBeenCalledWith(ACCOUNT_ID, filter)
    expect(store.displayItems.length).toBe(matches.length)
  })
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

  it('clears the highlighted view and its list predicate together when a pill is selected', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    savedViewApi.listSavedPrViewMatches.mockResolvedValue({ rows: [], truncated: false })
    const store = usePullRequestDashboardStore()
    const views = useSavedPrViewsStore()
    store.setRepository(repository)
    store.setSavedView(ACCOUNT_ID, { reviewRequested: '@me' }, 'review-view')
    expect(views.selectedViewId).toBe('review-view')
    expect(store.activeView?.filter).toEqual({ reviewRequested: '@me' })

    store.setFilter('closed')
    await vi.waitFor(() => expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, 'closed', 0, 50))
    expect(views.selectedViewId).toBeNull()
    expect(store.activeView).toBeNull()
  })

  it('reports an unsupported sync instead of a silent idle state', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    await store.refresh()

    expect(store.syncUnsupported).toBe(true)
    expect(store.nextAutomaticSyncAt()).toBeNull()
    expect(store.syncError).toBeNull()
    expect(store.emptyState).toBe('syncUnsupported')
  })

  it('exposes the status of a completed sync through the shared status map', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    const invalidate = vi.spyOn(providerMappingCache, 'invalidateProviderMapping')
    api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 2, status: 'partial', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    await store.refresh()

    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    expect(invalidate).toHaveBeenCalledWith(undefined)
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

  it('reloads the unfiltered list when search is cleared during a page load', async () => {
    let resolveSearchPage!: (value: PrPageResponse) => void
    api.listCachedPullRequests
      .mockResolvedValueOnce(page({ items: [pr({ number: 1, title: 'Alpha' })], returned: 50 }))
      .mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { resolveSearchPage = resolve }))
      .mockResolvedValueOnce(page({ items: [pr({ number: 2, title: 'Current' })], returned: 1 }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    store.setSearchQuery('beta')
    expect(store.loadState).toBe('loading')
    store.setSearchQuery('')
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    resolveSearchPage(page({ items: [pr({ number: 3, title: 'Stale' })], page: 1, returned: 1 }))
    await vi.waitFor(() => expect(api.listCachedPullRequests).toHaveBeenCalledTimes(3))
    await new Promise(resolve => setTimeout(resolve, 0))

    const population = store.displayItems.length
    expect(population).toBeGreaterThan(0)
    expect(store.displayItems.map(item => item.number)).toEqual([2])
    expect(store.page).toBe(0)
    expect(store.searchQuery).toBe('')
    expect(store.loadState).toBe('ready')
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
    expect(store.syncError).toBe(PR_DASHBOARD_COPY.syncError)
    const failures = useMessagesStore().items.filter(item => item.text === 'No network connection.')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.failure?.code).toBe('transport')
    expect(failures[0]?.action).toBeDefined()
    expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'pr-sync')).toHaveLength(1)
    expect(store.emptyState).toBe('none')
    expect(store.items).toHaveLength(1)
  })

  it('disables an earlier repository list retry after switching repositories', async () => {
    api.listCachedPullRequests.mockRejectedValueOnce(new Error('First repository unavailable'))
      .mockResolvedValue(page())
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('error'))
    const failed = useMessagesStore().items.find(item => item.text === PR_DASHBOARD_COPY.listError
      && item.failure?.repository === repository.fullPath)
    expect(failed?.action).toBeDefined()
    expect(useMessagesStore().items.some(item => item.text === 'First repository unavailable')).toBe(false)
    store.setRepository(otherRepository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    const calls = api.listCachedPullRequests.mock.calls.length
    expect(failed?.action?.disabled?.()).toBe(true)
    await useMessagesStore().act(failed!.id)
    expect(api.listCachedPullRequests).toHaveBeenCalledTimes(calls)
  })

  it('disables an earlier repository sync retry after switching repositories', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    api.syncPullRequests.mockRejectedValueOnce(new api.PullRequestApiError({
      code: 'transport', message: 'First repository sync failed',
    }))
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    await store.refresh()
    const failed = useMessagesStore().items.find(item => item.text === 'First repository sync failed')
    expect(failed?.action).toBeDefined()
    store.setRepository(otherRepository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    const calls = api.syncPullRequests.mock.calls.length
    expect(failed?.action?.disabled?.()).toBe(true)
    await useMessagesStore().act(failed!.id)
    expect(api.syncPullRequests).toHaveBeenCalledTimes(calls)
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

  it('reloads saved view counts with the list after a PR sync', async () => {
    const views = useSavedPrViewsStore()
    views.providerAccountId = ACCOUNT_ID
    views.views = [customView()]
    views.matchCounts = { 'custom-1': matchPreview({ matched: 1 }) }
    savedViewApi.previewSavedPrViewMatches.mockResolvedValue(matchPreview({ matched: 2 }))
    api.listCachedPullRequests.mockResolvedValue(page({ items: [pr(), pr({ id: 'pr-2', number: 2 })], returned: 2 }))
    api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    await store.refresh()
    expect(store.items).toHaveLength(2)
    expect(views.matchCounts['custom-1']?.matched).toBe(store.items.length)
    expect(savedViewApi.previewSavedPrViewMatches).toHaveBeenCalledWith(ACCOUNT_ID, views.views[0]?.filter)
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

  it('loads all 600 open pull requests through one unfiltered page stream', async () => {
    const rows = Array.from({ length: MANY_OPEN_PR_COUNT }, (_, index) => pr({ number: index + 1 }))
    api.listCachedPullRequests.mockImplementation((_repository: ProviderRepository, state: string | null, pageIndex: number, limit: number) => {
      const items = state === null || state === 'open' ? rows.slice(pageIndex * limit, (pageIndex + 1) * limit) : []
      return Promise.resolve(page({ items, page: pageIndex, limit, returned: items.length }))
    })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    store.setFilter('all')
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    for (let pageIndex = 1; pageIndex < MANY_OPEN_PR_COUNT / PR_PAGE_SIZE; pageIndex++) {
      expect(store.hasMore).toBe(true)
      await store.loadMore()
    }

    expect(store.items.length).toBe(MANY_OPEN_PR_COUNT)
    expect(store.items.map(item => item.number)).toEqual(rows.map(item => item.number))
    expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, null, MANY_OPEN_PR_COUNT / PR_PAGE_SIZE - 1, PR_PAGE_SIZE)
    expect(store.hasMore).toBe(true)
    await store.loadMore()
    expect(store.items.length).toBe(MANY_OPEN_PR_COUNT)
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

  it('coalesces post-fetch and manual triggers into one in-flight follow-up', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    let finish!: (value: unknown) => void
    api.syncPullRequests.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository, '/repo')
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    store.onRemoteTransport('/repo', 'git@github.com:group/other.git')
    expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
    store.onRemoteTransport('/repo', 'git@github.com:group/project.git')
    const manual = store.refresh()
    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    expect(useBackgroundTasksStore().tasks.map(task => task.kind)).toEqual(['pr-sync'])
    finish({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    await manual
    await vi.waitFor(() => expect(api.syncPullRequests).toHaveBeenCalledTimes(2))
    await vi.waitFor(() => expect(useBackgroundTasksStore().tasks).toHaveLength(0))
  })

  it('replays a matching fetch trigger after the repository list finishes loading', async () => {
    let finishList!: (value: PrPageResponse) => void
    api.listCachedPullRequests
      .mockImplementationOnce(() => new Promise<PrPageResponse>(resolve => { finishList = resolve }))
      .mockResolvedValue(page())
    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository, '/repo')
    expect(store.loadState).toBe('loading')

    store.onRemoteTransport('/repo', 'git@github.com:group/project.git')
    expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
    finishList(page())
    await vi.waitFor(() => expect(api.syncPullRequests).toHaveBeenCalledTimes(1))
  })

  it('runs one follow-up for multiple matching transport events during a sync', async () => {
    api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'offline' } }))
    let finish!: (value: unknown) => void
    api.syncPullRequests.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository, '/repo')
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    const first = store.autoRefresh()
    store.onRemoteTransport('/repo', 'git@github.com:group/project.git')
    store.onRemoteTransport('/repo', 'git@github.com:group/project.git')
    store.onRemoteTransport('/repo', 'git@github.com:group/project.git')
    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)

    finish({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
    await first
    await vi.waitFor(() => expect(api.syncPullRequests).toHaveBeenCalledTimes(2))
    await vi.waitFor(() => expect(store.syncState).toBe('idle'))
    expect(api.syncPullRequests).toHaveBeenCalledTimes(2)
  })

  it('bypasses the provider interval after a matching transport event', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'offline' } }))
      api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
      const store = usePullRequestDashboardStore()
      store.setRepository(repository, '/repo')
      await Promise.resolve()
      await Promise.resolve()
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + PR_AUTO_SYNC.minimumIntervalMs)

      store.onRemoteTransport('/repo', 'git@github.com:group/project.git')
      expect(api.syncPullRequests).toHaveBeenCalledTimes(2)
      await store.autoRefresh()
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(2)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.minimumIntervalMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(3)
    } finally { vi.useRealTimers() }
  })

  it('moves the next sync when the provider changes its polling interval', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'offline' } }))
      api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
      const store = usePullRequestDashboardStore()
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()
      await store.autoRefresh()
      store.setProviderPollIntervalMs(repository.connectionId, PR_AUTO_SYNC.minimumIntervalMs * 2)
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + PR_AUTO_SYNC.minimumIntervalMs * 2)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.minimumIntervalMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.minimumIntervalMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(2)
    } finally { vi.useRealTimers() }
  })

  it('shows a reopened repository as syncing and schedules after its old request settles', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'offline' } }))
      let finish!: (value: unknown) => void
      api.syncPullRequests.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
      api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
      const store = usePullRequestDashboardStore()
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()
      const first = store.autoRefresh()
      store.setRepository(otherRepository)
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()
      expect(store.syncState).toBe('syncing')
      expect(store.nextAutomaticSyncAt()).toBeNull()
      void store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)

      finish({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
      await first
      expect(store.syncState).toBe('idle')
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + PR_AUTO_SYNC.minimumIntervalMs)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.minimumIntervalMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(2)
    } finally { vi.useRealTimers() }
  })

  it('starts an empty cache automatically and backs off transport failures', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'offline' } }))
      api.syncPullRequests.mockRejectedValueOnce(new api.PullRequestApiError({ code: 'transport', message: 'offline' }))
      api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
      const store = usePullRequestDashboardStore()
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()
      expect(store.loadState).toBe('ready')
      expect(store.nextAutomaticSyncAt()).toBe(Date.now())

      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
      expect(store.syncState).toBe('error')
      expect(store.syncError).toBe(PR_DASHBOARD_COPY.syncError)
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      await Promise.resolve()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
      expect(useBackgroundTasksStore().failures.map(task => task.kind)).toEqual(['pr-sync'])
      expect(useMessagesStore().items.filter(item => item.severity === 'error' && item.text === 'offline')).toMatchObject([
        { failure: { kind: 'pr-sync' }, count: 1 },
      ])
      expect(useMessagesStore().items.filter(item => item.severity === 'warning' && item.text === PR_DASHBOARD_COPY.offline)).toHaveLength(1)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(2)
      expect(store.syncState).toBe('idle')
      expect(store.syncError).toBeNull()
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('backs off a failed sync for the longer provider interval', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'offline' } }))
      api.syncPullRequests.mockResolvedValueOnce({ kind: 'synced', pagesWalked: 1, status: 'failed',
        providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
      api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
      const store = usePullRequestDashboardStore()
      store.setProviderPollIntervalMs(repository.connectionId, LONG_PROVIDER_INTERVAL_MS)
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()

      await store.autoRefresh()
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + LONG_PROVIDER_INTERVAL_MS)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
      vi.setSystemTime(Date.now() + LONG_PROVIDER_INTERVAL_MS - PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(2)
    } finally { vi.useRealTimers() }
  })

  it('backs off a rate-limited cache for the longer provider interval', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'stale', fetchedAt: null, reason: 'rateLimited' } }))
      const store = usePullRequestDashboardStore()
      store.setProviderPollIntervalMs(repository.connectionId, LONG_PROVIDER_INTERVAL_MS)
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()

      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + LONG_PROVIDER_INTERVAL_MS)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
    } finally { vi.useRealTimers() }
  })

  it('extends an active rate-limit backoff when the provider interval increases', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'stale', fetchedAt: null, reason: 'rateLimited' } }))
      api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
      const store = usePullRequestDashboardStore()
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()

      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      store.setProviderPollIntervalMs(repository.connectionId, LONG_PROVIDER_INTERVAL_MS)
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + LONG_PROVIDER_INTERVAL_MS)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
      vi.setSystemTime(Date.now() + LONG_PROVIDER_INTERVAL_MS - PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    } finally { vi.useRealTimers() }
  })

  it('backs off a rate limit discovered by a reload for the longer provider interval', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests
        .mockResolvedValueOnce(page({ freshness: { kind: 'fresh', fetchedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND) } }))
        .mockResolvedValue(page({ freshness: { kind: 'stale', fetchedAt: null, reason: 'rateLimited' } }))
      const store = usePullRequestDashboardStore()
      store.setProviderPollIntervalMs(repository.connectionId, LONG_PROVIDER_INTERVAL_MS)
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()

      await store.reload()
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + LONG_PROVIDER_INTERVAL_MS)
    } finally { vi.useRealTimers() }
  })

  it('backs off a sync that returns a rate-limited cache for the longer provider interval', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests
        .mockResolvedValueOnce(page({ freshness: { kind: 'offline' } }))
        .mockResolvedValue(page({ freshness: { kind: 'stale', fetchedAt: null, reason: 'rateLimited' } }))
      api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete',
        providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
      const store = usePullRequestDashboardStore()
      store.setProviderPollIntervalMs(repository.connectionId, LONG_PROVIDER_INTERVAL_MS)
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()

      await store.autoRefresh()
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + LONG_PROVIDER_INTERVAL_MS)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    } finally { vi.useRealTimers() }
  })

  it('does not retry a cached rate-limited repository immediately on open', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'stale', fetchedAt: null, reason: 'rateLimited' } }))
      const store = usePullRequestDashboardStore()
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()
      expect(store.loadState).toBe('ready')
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      await store.autoRefresh()
      await store.triggerRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
      vi.setSystemTime(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
      api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: ACCOUNT_ID, teamMembership: { kind: 'refreshed', teams: 0 } })
      await store.autoRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    } finally { vi.useRealTimers() }
  })

  it('keeps rate-limit backoff when an inbox reload discovers it before an event', async () => {
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
      api.listCachedPullRequests.mockResolvedValueOnce(page({ freshness: { kind: 'fresh', fetchedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND) } }))
      api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'stale', fetchedAt: null, reason: 'rateLimited' } }))
      const store = usePullRequestDashboardStore()
      store.setRepository(repository)
      await Promise.resolve()
      await Promise.resolve()
      await store.reload()

      await store.triggerRefresh()
      expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
      expect(store.nextAutomaticSyncAt()).toBe(Date.now() + PR_AUTO_SYNC.failureBackoffMs)
    } finally { vi.useRealTimers() }
  })

  it('syncs after a fetch only when its remote and checkout match the open repository', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    const store = usePullRequestDashboardStore()
    store.setRepository(repository, '/repo')
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    store.onRemoteTransport('/other', 'git@github.com:group/project.git')
    store.onRemoteTransport('/repo', 'git@github.com:group/other.git')
    expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
    store.onRemoteTransport('/repo', 'git@github.com:group/project.git')
    await vi.waitFor(() => expect(api.syncPullRequests).toHaveBeenCalledTimes(1))
  })
})
