import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcGlobalSearch from '@/components/organisms/GcGlobalSearch.vue'
import { GLOBAL_SEARCH_COPY } from '@/constants/globalSearch'
import { useProvidersStore } from '@/stores/providers'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { ProviderChangeRequest } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  checkoutBranch: vi.fn(), getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const main = { ...makeBranch('main', rootCommit.sha), fullName: 'refs/heads/main', isHead: true }
const topic = makeBranch('topic', 'c'.repeat(40))
const pullRequest: ProviderChangeRequest = {
  id: 'pr-1', number: 42, title: 'Add search', body: '', state: 'open', draft: false, author: 'ada',
  sourceBranch: 'topic', targetBranch: 'main', headOid: topic.targetSha, baseOid: null, fromFork: false,
  webUrl: 'https://example.com/pr/42', updatedAt: '2026-09-12T00:00:00Z',
}

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  localStorage.clear()
})

function mountSearch() {
  const wrapper = mount(GcGlobalSearch, { attachTo: document.body, global: { stubs: { teleport: true } } })
  return wrapper
}

async function open(wrapper: ReturnType<typeof mountSearch>) {
  const instance = wrapper.vm as unknown as { show: () => void }
  instance.show()
  await flushPromises()
  await wrapper.vm.$nextTick()
}

describe('GcGlobalSearch', () => {
  it('opens and focuses the query input on Cmd+K from anywhere', async () => {
    const wrapper = mountSearch()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true }))
    await flushPromises()
    await wrapper.vm.$nextTick()
    const input = wrapper.get('[data-ui="global-search.input"]').element as HTMLInputElement
    expect(document.activeElement).toBe(input)
  })

  it('opens on Ctrl+K via the shared keyboard shortcut registry', async () => {
    const wrapper = mountSearch()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true }))
    await flushPromises()
    await wrapper.vm.$nextTick()
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)
  })

  it('filters repositories, branches/tags and pull requests by query', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', branches: [main, topic] })
    useRecentRepositories().recordRepository('/other-repo', 1)
    const providers = useProvidersStore()
    providers.$patch({ requests: [pullRequest] })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('topic')
    const results = wrapper.findAll('[data-ui="global-search.result"]')
    expect(results).toHaveLength(2)
    expect(wrapper.text()).toContain('topic')
    expect(wrapper.text()).not.toContain('other-repo')
    await wrapper.get('[data-ui="global-search.input"]').setValue('search')
    expect(wrapper.findAll('[data-ui="global-search.result"]')).toHaveLength(1)
    expect(wrapper.text()).toContain('#42')
  })

  it('activates a branch row on Enter the same way the sidebar row does', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', branches: [main, topic], commitGraph: [], indexedCommits: [] })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('topic')
    await wrapper.get('[data-ui="global-search.body"]').trigger('keydown', { key: 'Enter' })
    expect(repository.selectedSha).toBe(topic.targetSha)
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it.each(['settings', 'home', 'review'] as const)(
    'returns to the owning repository history from %s before selecting a ref', async (view) => {
      const workspace = useWorkspaceStore()
      const owner = workspace.openRepositoryTab('/repo')
      const repository = useRepositoryStore()
      repository.$patch({ repoPath: '/repo', loadState: 'ready', branches: [main, topic] })
      workspace.setRepositoryView(owner, {
        surface: 'changes', search: 'old filter', graphReveal: null,
        workingPath: null, workingRowKey: null, diffClosed: true,
        explorerWidth: 200, inspectorWidth: 200, diffHeight: 200,
        explorerQuery: '', graphScrollTop: 0, diffScrollTop: 0, diffScrollLeft: 0,
        explorerCollapsed: false, inspectorCollapsed: false, focused: true,
      })
      const shell = useShellStore()
      if (view === 'review') {
        workspace.openReviewTab({ connectionId: 'github', remoteId: 'origin', fullPath: 'owner/repo', number: 42 }, 'Review')
        expect(workspace.activeTabId).not.toBe(owner)
      }
      shell.managingWorktrees = true
      shell.navigate({ view, surface: 'conflicts' })
      const wrapper = mountSearch()
      await open(wrapper)
      await wrapper.get('[data-ui="global-search.input"]').setValue('topic')
      expect(wrapper.findAll('[data-ui="global-search.result"]')).toHaveLength(1)
      await wrapper.get('[data-ui="global-search.body"]').trigger('keydown', { key: 'Enter' })
      expect(workspace.activeTabId).toBe(owner)
      expect(repository.activeTabId).toBe(owner)
      expect(shell.activeView).toBe('repository')
      expect(shell.repositorySurface).toBe('graph')
      expect(shell.managingWorktrees).toBe(false)
      expect(workspace.commitRevealRequest).toEqual({
        tabId: owner, repoPath: '/repo', sha: topic.targetSha, loadGeneration: repository.loadGeneration,
      })
      expect(repository.selectedSha).toBe(topic.targetSha)
    },
  )

  it('closes on Escape', async () => {
    const wrapper = mountSearch()
    await open(wrapper)
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)
    await wrapper.get('[data-ui="global-search.body"]').trigger('keydown', { key: 'Escape' })
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it('shows "No matches" when nothing is loaded', async () => {
    const wrapper = mountSearch()
    await open(wrapper)
    expect(wrapper.get('[data-ui="global-search.empty"]').text()).toBe(GLOBAL_SEARCH_COPY.noMatches)
  })
})
