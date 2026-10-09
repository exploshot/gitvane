import { PR_DISPLAY_UNAVAILABLE } from '@/constants/pullRequestDashboard'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'

import GcPullRequestList from '@/components/organisms/GcPullRequestList.vue'
import { PR_DASHBOARD_COPY } from '@/constants/pullRequestDashboard'
import type { PrEmptyStateKind } from '@/constants/pullRequestDashboard'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import type { PullRequestDashboardState } from '@/stores/pullRequestDashboard'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { NormalizedPullRequest, ProviderRepository } from '@/types/generated/bindings'

vi.mock('@/types/generated/bindings', () => ({ commands: {} }))
vi.mock('@/api/pullRequests', () => ({
  PullRequestApiError: class extends Error {},
  syncPullRequests: vi.fn(),
  listCachedPullRequests: vi.fn(),
}))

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

function mountList() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const store = usePullRequestDashboardStore()
  const wrapper = mount(GcPullRequestList, { global: { plugins: [pinia] } })
  return { wrapper, store }
}

describe('GcPullRequestList', () => {
  it('tracks one list load without an inline loading state', async () => {
    const { wrapper, store } = mountList()
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    store.$patch({ repository, loadState: 'loading' })
    await wrapper.vm.$nextTick()
    expect(begin.mock.calls.filter(([start]) => start.subject === PR_DASHBOARD_COPY.loading)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(PR_DASHBOARD_COPY.loading)
    const task = tasks.tasks.find(item => item.subject === PR_DASHBOARD_COPY.loading)
    store.loadState = 'ready'
    await wrapper.vm.$nextTick()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it('moves roving selection on ArrowDown and opens the selected review on Enter', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [pr({ id: 'pr-2', number: 2 }), pr({ id: 'pr-1', number: 1 })], loadState: 'ready', freshness: { kind: 'fresh', fetchedAt: 1_700_000_000 } })
    const population = store.displayItems.length
    expect(population).toBe(2)
    expect(store.selectedIndex).toBe(0)

    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const openReviewTabSpy = vi.spyOn(workspace, 'openReviewTab').mockReturnValue('review-tab-1')
    const navigateSpy = vi.spyOn(shell, 'navigate')

    const scroll = wrapper.get('[data-ui="pull-request-scroll"]')
    await scroll.trigger('keydown', { key: 'ArrowDown' })
    expect(store.selectedIndex).toBe(1)

    await scroll.trigger('keydown', { key: 'Enter' })

    expect(openReviewTabSpy).toHaveBeenCalledWith(
      { connectionId: repository.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 1 },
      '#1 Add feature',
    )
    expect(navigateSpy).toHaveBeenCalledWith({ view: 'review', surface: shell.repositorySurface })
  })

  type EmptyStateRow = [kind: PrEmptyStateKind, patch: Partial<PullRequestDashboardState>, expectedText: string]

  const emptyStateCases: EmptyStateRow[] = [
    ['noOpenPrs', { repository, items: [], loadState: 'ready', freshness: { kind: 'fresh' as const, fetchedAt: 1_700_000_000 } }, PR_DASHBOARD_COPY.noOpenPrs],
    ['filteredOut', { repository, items: [pr()], loadState: 'ready', searchQuery: 'no-match' }, PR_DASHBOARD_COPY.filteredOut],
    ['offline', { repository, items: [], loadState: 'ready', freshness: { kind: 'offline' as const } }, PR_DASHBOARD_COPY.offline],
    ['syncError', { repository, items: [], loadState: 'ready', syncState: 'error' as const, syncError: 'boom' }, PR_DASHBOARD_COPY.syncErrorFor(repository.fullPath)],
    ['listError', { repository, items: [], loadState: 'error' as const, listError: 'boom' }, PR_DASHBOARD_COPY.listError],
    ['syncUnsupported', { repository, items: [], loadState: 'ready', lastSyncSummary: { kind: 'unsupported' as const } }, PR_DASHBOARD_COPY.syncUnsupported],
  ]

  it.each(emptyStateCases)('renders the %s empty state', async (kind, patch, expectedText) => {
    const { wrapper, store } = mountList()
    store.$patch(patch)
    await wrapper.vm.$nextTick()

    expect(store.emptyState).toBe(kind)
    expect(wrapper.text()).toContain(expectedText)
  })

  it('NGG-1671 names the repository in the sync failure and offers Retry', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [], loadState: 'ready', syncState: 'error' as const, syncError: PR_DASHBOARD_COPY.syncError })
    const refresh = vi.spyOn(store, 'refresh').mockResolvedValue()
    await wrapper.vm.$nextTick()

    expect(wrapper.text()).toContain(PR_DASHBOARD_COPY.syncErrorFor(repository.fullPath))
    const retry = wrapper.find('[data-ui="pull-request-list.retry-sync"]')
    expect(retry.exists()).toBe(true)
    expect(retry.text()).toBe(PR_DASHBOARD_COPY.retrySync)
    await retry.trigger('click')
    expect(refresh).toHaveBeenCalledOnce()
  })

  it('keeps loaded rows when a later page fails without exposing a raw error', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [pr()], loadState: 'error', listError: 'boom', freshness: { kind: 'fresh', fetchedAt: 1_700_000_000 } })
    await wrapper.vm.$nextTick()

    expect(store.emptyState).toBe('none')
    expect(wrapper.text()).not.toContain('boom')
    expect(wrapper.find('[data-pr-id]').exists()).toBe(true)
  })

  it('renders a review decision pill only when the pull request carries one', async () => {
    const { wrapper, store } = mountList()
    store.$patch({
      repository,
      items: [pr({ id: 'pr-1', number: 1, reviewDecision: 'approved' }), pr({ id: 'pr-2', number: 2, reviewDecision: null })],
      loadState: 'ready',
      freshness: { kind: 'fresh', fetchedAt: 1_700_000_000 },
    })
    await wrapper.vm.$nextTick()

    const rows = wrapper.findAll('[data-pr-id]')
    expect(rows).toHaveLength(2)
    expect(rows[0]?.text()).not.toContain('Approved')
    expect(rows[1]?.text()).toContain('Approved')
  })

  it('shows cached draft, branch names and comment count when available', async () => {
    const { wrapper, store } = mountList()
    store.$patch({
      repository,
      items: [
        pr({ id: 'available', display: { ...PR_DISPLAY_UNAVAILABLE, draft: true, headBranch: 'feature/cache', baseBranch: 'main', commentCount: 4 } }),
        pr({ id: 'unavailable', number: 2 }),
      ],
      loadState: 'ready',
      freshness: { kind: 'fresh', fetchedAt: 1_700_000_000 },
    })
    await wrapper.vm.$nextTick()
    const rows = wrapper.findAll('[data-pr-id]')
    expect(rows.length).toBe(2)
    expect(rows[0]?.text()).toContain('feature/cache')
    expect(rows[0]?.text()).toContain('main')
    expect(rows[0]?.text()).toContain(PR_DASHBOARD_COPY.draft)
    expect(rows[0]?.text()).toContain('4 comments')
    expect(rows[1]?.text()).not.toContain('comments')
  })
})
