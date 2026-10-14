import { PR_DISPLAY_UNAVAILABLE } from '@/constants/pullRequestDashboard'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcPullRequestDashboard from '@/components/organisms/GcPullRequestDashboard.vue'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { PR_DASHBOARD_COPY, PR_SEARCH_DEBOUNCE_MS } from '@/constants/pullRequestDashboard'
import { PR_AUTO_SYNC } from '@/constants/pullRequestAutoSync'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import type { IpcError, NormalizedPullRequest, PrPageResponse, ProviderRepository } from '@/types/generated/bindings'

vi.mock('@/types/generated/bindings', () => ({ commands: {} }))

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
const savedViewApi = vi.hoisted(() => ({ listSavedPrViewMatches: vi.fn() }))
vi.mock('@/api/savedPrViews', () => savedViewApi)

enableAutoUnmount(afterEach)

const repository: ProviderRepository = {
  connectionId: 'github|account-1', remoteId: '42', fullPath: 'group/project',
  webUrl: 'https://github.com/group/project', canWrite: true,
}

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
  return { items: [], page: 0, limit: 50, returned: 0, truncated: false, freshness: { kind: 'fresh', fetchedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND) }, providerAccountId: 'account-1', needsFactRefresh: false, ...overrides }
}

function mountDashboard(repoPath: string | null = null, staticCache = false) {
  const pinia = createPinia()
  setActivePinia(pinia)
  const store = usePullRequestDashboardStore(pinia)
  if (staticCache) vi.spyOn(store, 'nextAutomaticSyncAt').mockReturnValue(null)
  const wrapper = mount(GcPullRequestDashboard, { props: { repository, repoPath }, global: { plugins: [pinia] } })
  return { wrapper, store }
}

beforeEach(() => { vi.resetAllMocks() })
afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers() })

describe('GcPullRequestDashboard', () => {
  it('switches filter pills and requests the matching cached page', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper, store } = mountDashboard()
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    await wrapper.vm.$nextTick()
    expect(store.filter).toBe('open')
    expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, 'open', 0, 50)

    const pills = wrapper.findAll('.pr-pills [role="tab"]')
    const population = pills.length
    expect(population).toBe(4)
    const closedPill = pills.find(pill => pill.text() === 'Closed')
    expect(closedPill).toBeDefined()
    await closedPill?.trigger('click')

    expect(store.filter).toBe('closed')
    expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, 'closed', 0, 50)
  })

  it('clears the pill highlight while a saved view drives the list', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    savedViewApi.listSavedPrViewMatches.mockResolvedValue({ rows: [], truncated: false })
    const { wrapper, store } = mountDashboard()
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    const closedPill = wrapper.findAll('.pr-pills [role="tab"]').find(pill => pill.text() === 'Closed')
    expect(closedPill).toBeDefined()
    await closedPill?.trigger('click')
    await vi.waitFor(() => expect(store.filter).toBe('closed'))
    expect(closedPill?.attributes('aria-selected')).toBe('true')

    store.setSavedView('account-1', { and: [{ state: 'open' }, { ciStatus: 'failure' }] }, 'failing-ci')
    await vi.waitFor(() => expect(savedViewApi.listSavedPrViewMatches).toHaveBeenCalled())
    await wrapper.vm.$nextTick()
    const pills = wrapper.findAll('.pr-pills [role="tab"]')
    const population = pills.length
    expect(population).toBe(4)
    expect(pills.every(pill => pill.attributes('aria-selected') === 'false')).toBe(true)

    await pills[0]?.trigger('click')
    expect(store.activeView).toBeNull()
    expect(wrapper.findAll('.pr-pills [role="tab"][aria-selected="true"]')).toHaveLength(1)
  })

  it('loads one unfiltered page when Show all states is selected', async () => {
    api.listCachedPullRequests.mockImplementation((_repository: ProviderRepository, state: string | null) => {
      const items = state === null ? [
        pr({ state: 'open', number: 1 }),
        pr({ state: 'closed', number: 2 }),
        pr({ state: 'merged', number: 3 }),
        pr({ state: 'locked', number: 4 }),
      ] : []
      return Promise.resolve(page({ items, returned: items.length }))
    })
    const { wrapper, store } = mountDashboard()
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    await wrapper.get('[data-ui="pull-request-list.show-all"]').trigger('click')
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    expect(store.filter).toBe('all')
    expect(store.displayItems.length).toBe(4)
    expect(store.displayItems.map(item => item.state).sort()).toEqual(['open', 'closed', 'merged', 'locked'].sort())
    expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, 'open', 0, 50)
    expect(api.listCachedPullRequests).toHaveBeenCalledWith(repository, null, 0, 50)
    expect(api.listCachedPullRequests).toHaveBeenCalledTimes(2)
  })

  it('cancels a pending search when a saved view is selected', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const matched = pr({ id: 'matching-view-row', title: 'A matching review' })
    savedViewApi.listSavedPrViewMatches.mockResolvedValue({
      rows: [{ pullRequest: matched, repositoryRemoteId: repository.remoteId, repositoryFullPath: repository.fullPath }],
      truncated: false,
    })
    const { wrapper, store } = mountDashboard()
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    vi.useFakeTimers()

    const search = wrapper.get('input[type="search"]')
    await search.setValue('absent')
    expect(search.element).toHaveProperty('value', 'absent')
    expect(store.searchQuery).toBe('')
    store.setSavedView('account-1', { state: 'open' }, 'open-view')
    await vi.advanceTimersByTimeAsync(PR_SEARCH_DEBOUNCE_MS)
    await wrapper.vm.$nextTick()

    expect(search.element).toHaveProperty('value', '')
    expect(store.searchQuery).toBe('')
    expect(store.displayItems).toHaveLength(1)
    expect(store.displayItems[0]?.id).toBe(matched.id)
    expect(savedViewApi.listSavedPrViewMatches).toHaveBeenCalledWith('account-1', { state: 'open' })
  })

  it('tracks one sync task while keeping manual Sync available without inline progress', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    let resolveSync!: (value: unknown) => void
    const summary = { kind: 'synced' as const, pagesWalked: 1, status: 'complete' as const,
      providerAccountId: 'account-1', teamMembership: { kind: 'refreshed' as const, teams: 0 } }
    api.syncPullRequests.mockImplementationOnce(() => new Promise(resolve => { resolveSync = resolve }))
      .mockResolvedValue(summary)
    const { wrapper, store } = mountDashboard()
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    const trigger = wrapper.get('[data-ui="pull-request.sync"]')
    const tasks = useBackgroundTasksStore()

    await trigger.trigger('click')
    expect(store.syncState).toBe('syncing')
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).toContain(PR_DASHBOARD_COPY.sync)
    expect(tasks.tasks.filter(item => item.kind === 'pr-sync')).toHaveLength(1)
    expect(tasks.tasks.filter(item => item.kind === 'component-progress')).toHaveLength(0)
    const task = tasks.tasks.find(item => item.kind === 'pr-sync')
    expect(task?.subject).toBe(repository.fullPath)
    expect(wrapper.find('.pr-spin').exists()).toBe(true)

    resolveSync(summary)
    await vi.waitFor(() => expect(store.syncState).toBe('idle'))
    await flushPromises()
    await wrapper.vm.$nextTick()
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
    expect(tasks.failures.some(item => item.kind === 'pr-sync')).toBe(false)
    expect(wrapper.find('.pr-spin').exists()).toBe(false)
  })

  it('re-enables Sync after switching to a saved view during sync', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    savedViewApi.listSavedPrViewMatches.mockResolvedValue({ rows: [], truncated: false })
    let resolveSync!: (value: unknown) => void
    api.syncPullRequests.mockImplementation(() => new Promise(resolve => { resolveSync = resolve }))
    const { wrapper, store } = mountDashboard()
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    const trigger = wrapper.get('[data-ui="pull-request.sync"]')
    await trigger.trigger('click')
    expect(store.syncState).toBe('syncing')
    expect(trigger.attributes('disabled')).toBeDefined()

    store.setSavedView('account-1', { state: 'open' }, 'open-view')
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    resolveSync({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: 'account-1', teamMembership: { kind: 'refreshed', teams: 0 } })
    await vi.waitFor(() => expect(store.syncState).toBe('idle'))
    await wrapper.vm.$nextTick()

    expect(trigger.attributes('disabled')).toBeUndefined()
    expect(wrapper.find('.pr-spin').exists()).toBe(false)
    expect(savedViewApi.listSavedPrViewMatches).toHaveBeenCalledTimes(2)
  })

  it('keeps fresh, stale and offline details in the Sync tooltip without a standalone line', async () => {
    const oneHourAgo = Math.floor(Date.now() / MILLISECONDS_PER_SECOND) - 3_600
    api.listCachedPullRequests.mockResolvedValueOnce(page({ freshness: { kind: 'fresh', fetchedAt: oneHourAgo } }))
    const { wrapper, store } = mountDashboard(null, true)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    await wrapper.vm.$nextTick()
    const sync = wrapper.get('[data-ui="pull-request.sync"]')
    expect(wrapper.text()).not.toContain('Synced now')
    expect(wrapper.find('[data-ui="pull-request.sync-indicator"]').exists()).toBe(false)
    await sync.trigger('focusin')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).toContain('Synced')

    api.listCachedPullRequests.mockResolvedValueOnce(page({ freshness: { kind: 'stale', fetchedAt: oneHourAgo, reason: 'authentication' } }))
    await store.loadPage(0)
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-ui="pull-request.sync-indicator"]').classes()).toContain('bg-amber')
    expect(document.querySelector('[role="tooltip"]')?.textContent).not.toContain('Stale since')

    api.listCachedPullRequests.mockResolvedValueOnce(page({ freshness: { kind: 'offline' } }))
    await store.loadPage(0)
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-ui="pull-request.sync-indicator"]').classes()).toContain('bg-amber')
    expect(document.querySelector('[role="tooltip"]')?.textContent).not.toContain(PR_DASHBOARD_COPY.offline)
    expect(useMessagesStore().items.some(item => item.text === PR_DASHBOARD_COPY.offline)).toBe(true)
  })

  it('marks offline cached pull requests as unavailable while retaining their rows', async () => {
    const items = [pr({ number: 1 })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length, freshness: { kind: 'offline' } }))
    const { wrapper, store } = mountDashboard(null, true)
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))
    await wrapper.vm.$nextTick()

    expect(store.items.length).toBe(items.length)
    expect(wrapper.find('[data-pr-id]').exists()).toBe(true)
    expect(wrapper.get('[data-ui="pull-request.sync-indicator"]').classes()).toContain('bg-amber')
    await wrapper.get('[data-ui="pull-request.sync"]').trigger('focusin')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).not.toContain(PR_DASHBOARD_COPY.offline)
    expect(useMessagesStore().items.some(item => item.text === PR_DASHBOARD_COPY.offline)).toBe(true)
  })

  it('marks unsupported sync on the button and retains the empty state', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper, store } = mountDashboard()
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    await store.refresh()
    await wrapper.vm.$nextTick()

    expect(wrapper.text()).not.toContain(PR_DASHBOARD_COPY.syncUnsupported)
    expect(useMessagesStore().items.some(item => item.text === PR_DASHBOARD_COPY.syncUnsupported)).toBe(true)
    expect(wrapper.get('[data-ui="pull-request.sync-indicator"]').classes()).toContain('bg-red')
  })

  it('keeps the rows and marks the Sync button when a refresh fails', async () => {
    const items = [pr({ number: 1 })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))
    const { wrapper, store } = mountDashboard()
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    api.syncPullRequests.mockRejectedValue(new api.PullRequestApiError({ code: 'transport', message: 'No network connection.' }))
    await store.refresh()
    await wrapper.vm.$nextTick()

    expect(wrapper.get('[data-ui="pull-request.sync-indicator"]').classes()).toContain('bg-red')
    await wrapper.get('[data-ui="pull-request.sync"]').trigger('focusin')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).not.toContain(PR_DASHBOARD_COPY.syncError)
    expect(wrapper.text()).not.toContain(PR_DASHBOARD_COPY.syncError)
    expect(wrapper.text()).not.toContain('No network connection.')
    expect(wrapper.find('[data-pr-id]').exists()).toBe(true)
  })

  it('syncs a stale repository again when its next provider interval is due', async () => {
    vi.useFakeTimers()
    const now = new Date('2026-10-07T10:00:00Z')
    vi.setSystemTime(now)
    const interval = PR_AUTO_SYNC.minimumIntervalMs * 2
    api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'fresh', fetchedAt: Math.floor((now.getTime() - interval) / MILLISECONDS_PER_SECOND) } }))
    api.syncPullRequests.mockResolvedValue({ kind: 'synced', pagesWalked: 1, status: 'complete', providerAccountId: 'account-1', teamMembership: { kind: 'refreshed', teams: 0 } })
    const pinia = createPinia()
    setActivePinia(pinia)
    usePullRequestDashboardStore(pinia).setProviderPollIntervalMs(repository.connectionId, interval)
    const wrapper = mount(GcPullRequestDashboard, { props: { repository }, global: { plugins: [pinia] } })
    await flushPromises()
    await vi.advanceTimersByTimeAsync(PR_AUTO_SYNC.initialDelayMs)
    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(interval - 1)
    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(api.syncPullRequests).toHaveBeenCalledTimes(2)
    wrapper.unmount()
  })

  it('starts a due sync on focus after a fresh cache ages past the provider interval', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
    let visibility: 'visible' | 'hidden' = 'visible'
    vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility)
    api.listCachedPullRequests.mockResolvedValue(page())
    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    const { wrapper } = mountDashboard()
    await flushPromises()
    window.dispatchEvent(new Event('focus'))
    expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
    visibility = 'hidden'
    document.dispatchEvent(new Event('visibilitychange'))
    await vi.advanceTimersByTimeAsync(PR_AUTO_SYNC.minimumIntervalMs)
    visibility = 'visible'
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    window.dispatchEvent(new Event('focus'))
    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('starts the first sync for an empty cache on focus', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
    api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'offline' } }))
    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    const { wrapper, store } = mountDashboard()
    await flushPromises()
    expect(store.loadState).toBe('ready')

    window.dispatchEvent(new Event('focus'))
    await flushPromises()

    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('starts the first sync for an empty cache on the timer', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date('2026-10-07T10:00:00Z'))
    api.listCachedPullRequests.mockResolvedValue(page({ freshness: { kind: 'offline' } }))
    api.syncPullRequests.mockResolvedValue({ kind: 'unsupported' })
    const { wrapper, store } = mountDashboard()
    await flushPromises()
    expect(store.loadState).toBe('ready')

    await vi.advanceTimersByTimeAsync(PR_AUTO_SYNC.initialDelayMs)

    expect(api.syncPullRequests).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('deactivates the repository on unmount so later triggers cannot sync the closed tab', async () => {
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper, store } = mountDashboard('/repo')
    await vi.waitFor(() => expect(store.loadState).toBe('ready'))

    wrapper.unmount()
    await store.autoRefresh()
    store.onRemoteTransport('/repo', 'git@github.com:group/project.git')

    expect(store.repository).toBeNull()
    expect(store.loadState).toBe('idle')
    expect(api.syncPullRequests).toHaveBeenCalledTimes(0)
  })
})
