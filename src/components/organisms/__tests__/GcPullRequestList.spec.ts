import { shortOid } from '@/constants/oid'
import { PR_DISPLAY_UNAVAILABLE } from '@/constants/pullRequestDashboard'
import { DOMWrapper, enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import GcPullRequestList from '@/components/organisms/GcPullRequestList.vue'
import { PR_DASHBOARD_COPY, PR_DASHBOARD_ROW_HEIGHT_PX, PR_REVIEW_DECISION_COPY, PR_STATE_COPY } from '@/constants/pullRequestDashboard'
import type { PrEmptyStateKind } from '@/constants/pullRequestDashboard'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import type { PullRequestDashboardState } from '@/stores/pullRequestDashboard'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useSettingsStore } from '@/stores/settings'
import { useMessagesStore } from '@/stores/messages'
import { listCachedPullRequests } from '@/api/pullRequests'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import type { NormalizedPullRequest, ProviderRepository } from '@/types/generated/bindings'

vi.mock('@/types/generated/bindings', () => ({ commands: {}, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))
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
  it('registers issue references in visible pull request titles', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const register = vi.fn()
    const wrapper = mount(GcPullRequestList, { global: { plugins: [pinia], provide: {
      [ISSUE_HOVER_CONTEXT as symbol]: {
        bindings: ref([{ connectionId: 'tracker', prefixes: ['NGG'] }]), provider: ref(null), id: 'issue-hover',
        active: () => false, enter: vi.fn(), register, leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn(),
      },
    } } })
    usePullRequestDashboardStore().$patch({ repository, items: [pr({ title: 'Fix NGG-1931' })], loadState: 'ready' })
    await flushPromises()
    expect(wrapper.findAll('[data-pr-id]')).toHaveLength(1)
    expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
    expect(register).toHaveBeenCalledWith(expect.any(Symbol),
      [expect.objectContaining({ connectionId: 'tracker', issueId: 'NGG-1931' })],
      [expect.any(HTMLElement)])
  })
  it('publishes one message when the mounted list load fails', async () => {
    vi.mocked(listCachedPullRequests).mockRejectedValueOnce(new Error('List unavailable'))
    const { store } = mountList()
    store.setRepository(repository)
    await flushPromises()

    expect(store.loadState).toBe('error')
    expect(useMessagesStore().items.filter(item => item.text === PR_DASHBOARD_COPY.listError)).toHaveLength(1)
  })

  it('keeps review status beside the title instead of clipping the metadata row', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [pr({ reviewDecision: 'reviewRequired' })], loadState: 'ready' })
    await wrapper.vm.$nextTick()
    const row = wrapper.get('[data-pr-id="pr-1"]')
    expect(row.element.children.length).toBe(3)
    expect(row.element.children[0]?.textContent).toContain(PR_REVIEW_DECISION_COPY.reviewRequired)
    expect(row.element.children[1]?.textContent).not.toContain(PR_REVIEW_DECISION_COPY.reviewRequired)
  })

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

  it('moves the preview with ArrowDown and ArrowUp', async () => {
    const { wrapper, store } = mountList()
    store.$patch({
      repository,
      items: [pr({ id: 'pr-2', number: 2, title: 'Second review' }), pr({ id: 'pr-1', number: 1, title: 'First review' })],
      loadState: 'ready',
    })
    await wrapper.vm.$nextTick()

    const rows = wrapper.findAll('[data-pr-id]')
    expect(rows.length).toBe(2)
    expect(wrapper.find('[data-ui="pull-request-preview"]').exists()).toBe(false)
    const scroll = wrapper.get('[data-ui="pull-request-scroll"]')

    await scroll.trigger('keydown', { key: 'ArrowDown' })
    expect(store.selectedIndex).toBe(1)
    expect(wrapper.get('[data-ui="pull-request-preview"]').text()).toContain('First review')
    expect(wrapper.get('[data-pr-id="pr-1"]').attributes('aria-selected')).toBe('true')

    await scroll.trigger('keydown', { key: 'ArrowUp' })
    expect(store.selectedIndex).toBe(0)
    expect(wrapper.get('[data-ui="pull-request-preview"]').text()).toContain('Second review')
    expect(wrapper.get('[data-pr-id="pr-2"]').attributes('aria-selected')).toBe('true')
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
    if (kind === 'noOpenPrs' || kind === 'filteredOut') expect(wrapper.text()).toContain(expectedText)
    else expect(wrapper.text()).not.toContain(expectedText)
  })

  it('keeps sync failure recovery out of the list', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [], loadState: 'ready', syncState: 'error' as const, syncError: PR_DASHBOARD_COPY.syncError })
    await wrapper.vm.$nextTick()

    expect(wrapper.text()).not.toContain(PR_DASHBOARD_COPY.syncErrorFor(repository.fullPath))
    expect(wrapper.find('[data-ui="pull-request-list.retry-sync"]').exists()).toBe(false)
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
    expect(rows).toHaveLength(2)
    const available = wrapper.get('[data-pr-id="available"]')
    const unavailable = wrapper.get('[data-pr-id="unavailable"]')
    expect(available.text()).toContain('feature/cache')
    expect(available.text()).toContain('main')
    expect(available.text()).toContain(PR_DASHBOARD_COPY.draft)
    expect(available.text()).toContain('4 comments')
    expect(unavailable.text()).not.toContain('comments')
  })

  it.each(['open', 'merged', 'closed', 'locked'] as const)('renders the %s state from the cached row', async state => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [pr({ state, labels: ['maintenance'], providerUpdatedAt: null })], loadState: 'ready' })
    await wrapper.vm.$nextTick()

    const rows = wrapper.findAll('[data-pr-id]')
    const population = rows.length
    expect(population).toBe(1)
    expect(rows[0]?.text()).toContain(PR_STATE_COPY[state])
    expect(rows[0]?.text()).toContain('octocat')
    expect(rows[0]?.text()).toContain('maintenance')
    expect(rows[0]?.text()).not.toContain(PR_DASHBOARD_COPY.activityUnavailable)
    expect(rows[0]?.text()).toContain('aaaaaaa')
  })

  it.each([['approved', 'Approved'], ['changesRequested', 'Changes requested'], ['reviewRequired', 'Review required']] as const)(
    'renders the %s review decision without inventing reviewer identities', async (decision, label) => {
      const { wrapper, store } = mountList()
      store.$patch({ repository, items: [pr({ reviewDecision: decision })], loadState: 'ready' })
      await wrapper.vm.$nextTick()
      const rows = wrapper.findAll('[data-pr-id]')
      expect(rows.length).toBe(1)
      expect(rows[0]?.text()).toContain(label)
      expect(rows[0]?.text()).not.toContain(PR_DASHBOARD_COPY.checksUnavailable)
    },
  )

  it('uses each commit OID when its cached branch name is missing', async () => {
    const { wrapper, store } = mountList()
    const headOid = 'a'.repeat(40)
    const baseOid = 'b'.repeat(40)
    store.$patch({ repository, items: [
      pr({ id: 'both-missing', headOid, baseOid }),
      pr({ id: 'base-missing', headOid, baseOid, display: { ...PR_DISPLAY_UNAVAILABLE, headBranch: 'feature' } }),
    ], loadState: 'ready' })
    await wrapper.vm.$nextTick()
    const expectedRows = 2
    const rows = wrapper.findAll('[data-pr-id]')
    expect(rows.length).toBe(expectedRows)
    expect(rows[0]?.text()).toContain(shortOid(headOid, 'compact'))
    expect(rows[0]?.text()).toContain(shortOid(baseOid, 'compact'))
    const firstRowTokens = rows[0]!.findAll('[data-ui="oid-token.value"]')
    expect(firstRowTokens).toHaveLength(2)
    for (const [index, oid] of [headOid, baseOid].entries()) {
      const trigger = new DOMWrapper(firstRowTokens[index]!.element.parentElement)
      await trigger.trigger('mouseenter')
      expect(document.body.querySelector('[role="tooltip"]')?.textContent).toBe(oid)
      await trigger.trigger('mouseleave')
    }
    expect(rows[0]?.find('code[title]').exists()).toBe(false)
    expect(rows[1]?.text()).toContain('feature')
    expect(rows[1]?.text()).toContain(shortOid(baseOid, 'compact'))
    const secondRowTokens = rows[1]!.findAll('[data-ui="oid-token.value"]')
    expect(secondRowTokens).toHaveLength(1)
    const trigger = new DOMWrapper(secondRowTokens[0]!.element.parentElement)
    await trigger.trigger('mouseenter')
    expect(document.body.querySelector('[role="tooltip"]')?.textContent).toBe(baseOid)
    await trigger.trigger('mouseleave')
    expect(rows[1]?.find('code[title]').exists()).toBe(false)
  })

  it('opens a cached preview on selection and opens the review only on request', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [pr()], loadState: 'ready' })
    const workspace = useWorkspaceStore()
    const openReview = vi.spyOn(workspace, 'openReviewTab').mockReturnValue('review-tab-1')
    await wrapper.vm.$nextTick()

    await wrapper.get('[data-pr-id]').trigger('click')
    expect(wrapper.get('[data-ui="pull-request-preview"]').text()).not.toContain(PR_DASHBOARD_COPY.descriptionUnavailable)
    expect(wrapper.get('[data-ui="pull-request-preview"]').text()).not.toContain(PR_DASHBOARD_COPY.reviewerUnavailable)
    expect(openReview).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="pull-request-preview.open-review"]').trigger('click')
    expect(openReview).toHaveBeenCalledOnce()
  })

  it('renders synchronized display fields in a merged pull request preview', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [pr({
      state: 'merged',
      display: {
        ...PR_DISPLAY_UNAVAILABLE,
        description: 'Ship the finished feature',
        ciRollup: 'All checks passed',
        reviewers: [{ kind: 'user', login: 'octocat-reviewer', avatarUrl: null }],
      },
    })], loadState: 'ready' })
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-pr-id]').trigger('click')

    const preview = wrapper.get('[data-ui="pull-request-preview"]')
    expect(preview.text()).toContain('Ship the finished feature')
    expect(preview.text()).toContain('All checks passed')
    expect(preview.text()).toContain('octocat-reviewer')
    expect(preview.text()).not.not.toContain(PR_DASHBOARD_COPY.descriptionUnavailable)
    expect(preview.text()).not.not.toContain(PR_DASHBOARD_COPY.checksUnavailable)
    expect(preview.text()).not.not.toContain(PR_DASHBOARD_COPY.reviewerUnavailable)
  })

  it('clears a selected preview when the repository changes', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [pr()], loadState: 'ready' })
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-pr-id]').trigger('click')
    expect(wrapper.find('[data-ui="pull-request-preview"]').exists()).toBe(true)

    store.$patch({ repository: { ...repository, remoteId: 'another-repository' }, items: [pr()], loadState: 'ready' })
    await wrapper.vm.$nextTick()
    expect(wrapper.find('[data-ui="pull-request-preview"]').exists()).toBe(false)
  })

  it('uses appearance density for the fixed row window', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [pr()], loadState: 'ready' })
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-pr-id]').attributes('style')).toContain(`${PR_DASHBOARD_ROW_HEIGHT_PX.comfortable}px`)
    useSettingsStore().settings.appearance.density = 'compact'
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-pr-id]').attributes('style')).toContain(`${PR_DASHBOARD_ROW_HEIGHT_PX.compact}px`)
    useSettingsStore().settings.appearance.density = 'spacious'
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-pr-id]').attributes('style')).toContain(`${PR_DASHBOARD_ROW_HEIGHT_PX.spacious}px`)
  })

  it('names the empty filter and offers all cached states', async () => {
    const { wrapper, store } = mountList()
    store.$patch({ repository, items: [], loadState: 'ready', filter: 'closed' })
    const setFilter = vi.spyOn(store, 'setFilter').mockImplementation(() => {})
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).toContain(PR_DASHBOARD_COPY.noOpenPrsDetail('Closed'))
    await wrapper.get('[data-ui="pull-request-list.show-all"]').trigger('click')
    expect(setFilter).toHaveBeenCalledWith('all')
  })
})
