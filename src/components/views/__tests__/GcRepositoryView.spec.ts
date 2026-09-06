import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(),
  getDiff: vi.fn(), listWorktrees: vi.fn(), getWorktreeState: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useRepositoryStore } = await import('@/stores/repository')

enableAutoUnmount(afterEach)

beforeEach(() => {
  vi.resetAllMocks()
  localStorage.clear()
})

function mountView() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcRepositoryView, {
    global: { plugins: [pinia], stubs: { GcCommitGraphList: true } },
  })
  return { store, wrapper }
}

describe('GcRepositoryView', () => {
  it('issues a fresh reveal on every sidebar click and clears a hiding history filter', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit] })
    commands.getDiff.mockResolvedValue({ status: 'ok', data: [] })
    await wrapper.get('.repo-viewbar input[type="search"]').setValue('no matching commit')
    wrapper.getComponent(GcWorkspaceSidebar).vm.$emit('selectRef', childCommit.sha)
    await nextTick()
    const graph = wrapper.getComponent(GcCommitGraphPanel)
    const first = graph.props('revealTarget')
    expect(first).toEqual({ kind: 'commit', sha: childCommit.sha })
    expect(graph.props('query')).toBe('')
    wrapper.getComponent(GcWorkspaceSidebar).vm.$emit('selectRef', childCommit.sha)
    await nextTick()
    expect(graph.props('revealTarget')).toEqual(first)
    expect(graph.props('revealTarget')).not.toBe(first)
    wrapper.getComponent(GcWorkspaceSidebar).vm.$emit('inspectWorktree', '/linked')
    await nextTick()
    expect(graph.props('revealTarget')).toEqual({ kind: 'worktree', path: '/linked' })
    graph.vm.$emit('select', childCommit.sha)
    await nextTick()
    expect(graph.props('revealTarget')).toBeNull()
  })

  it('reveals the current hash without discarding its diff and navigates to a parent', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit, rootCommit], selectedSha: childCommit.sha,
      commitDiffFiles: [diffFile], selectedPath: 'after.ts', commitDiffLoadState: 'ready' })
    await nextTick()
    const select = vi.spyOn(store, 'selectCommit')
    await wrapper.get('[data-commit-sha] [data-ui="commit-hash.reveal"]').trigger('click')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toEqual({ kind: 'commit', sha: childCommit.sha })
    expect(store.selectedPath).toBe('after.ts')
    expect(select).not.toHaveBeenCalled()
    await wrapper.get('[data-parent-sha] [data-ui="commit-hash.reveal"]').trigger('click')
    expect(select).toHaveBeenCalledWith(rootCommit.sha)
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toEqual({ kind: 'commit', sha: rootCommit.sha })
  })

  it('retries the current commit after an unavailable parent cleared its diff', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', commitGraph: [childCommit], selectedSha: childCommit.sha,
      commitDiffFiles: [diffFile], commitDiffLoadState: 'ready' })
    commands.getDiff.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await nextTick()
    await wrapper.get('[data-parent-sha] [data-ui="commit-hash.reveal"]').trigger('click')
    expect(store.commitDiffLoadState).toBe('error')
    expect(store.selectedSha).toBe(childCommit.sha)
    await wrapper.get('[data-commit-sha] [data-ui="commit-hash.reveal"]').trigger('click')
    await flushPromises()
    expect(commands.getDiff).toHaveBeenCalledOnce()
    expect(store.commitDiffLoadState).toBe('ready')
  })

  it('lays the workspace, graph and working-tree columns side by side', () => {
    const { wrapper } = mountView()
    expect(wrapper.findComponent(GcWorkspaceSidebar).exists()).toBe(true)
    expect(wrapper.findComponent(GcCommitGraphPanel).exists()).toBe(true)
    expect(wrapper.findComponent(GcRepositoryStatusPanel).exists()).toBe(true)
    expect(wrapper.findComponent(GcDiffViewer).exists()).toBe(false)
    expect(wrapper.findComponent(GcCommitDetailPanel).exists()).toBe(false)
  })

  it('swaps the third column to the commit detail once a commit is selected', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit], selectedSha: childCommit.sha })
    await nextTick()

    expect(wrapper.findComponent(GcCommitDetailPanel).exists()).toBe(true)
    expect(wrapper.findComponent(GcRepositoryStatusPanel).isVisible()).toBe(false)
    expect(wrapper.findComponent(GcDiffViewer).exists()).toBe(false)

    store.selectUncommitted()
    await nextTick()

    expect(wrapper.findComponent(GcCommitDetailPanel).exists()).toBe(false)
    expect(wrapper.findComponent(GcRepositoryStatusPanel).exists()).toBe(true)
  })

  it('gives both time-aware panels the same clock', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit], selectedSha: childCommit.sha })
    await nextTick()

    const graphNow = wrapper.getComponent(GcCommitGraphPanel).props('now')
    expect(typeof graphNow).toBe('number')
    expect(wrapper.getComponent(GcCommitDetailPanel).props('now')).toBe(graphNow)
  })

  it('opens no repository of its own', () => {
    mountView()
    expect(commands.getCommitGraph).not.toHaveBeenCalled()
    expect(commands.listBranches).not.toHaveBeenCalled()
    expect(commands.listWorktrees).not.toHaveBeenCalled()
  })
  it('keeps both pane expand buttons inside their collapsed columns', async () => {
    const { wrapper } = mountView()
    await wrapper.getComponent(GcWorkspaceSidebar).vm.$emit('toggleCollapsed')
    await nextTick()
    expect(wrapper.get('.explorer-column').attributes('style')).toContain('44px')
    expect(wrapper.getComponent(GcWorkspaceSidebar).props('collapsed')).toBe(true)
    await wrapper.get('[data-ui="repo.inspector.toggle"]').trigger('click')
    expect(wrapper.get('.repo-inspector').attributes('style')).toContain('44px')
    expect(wrapper.get('[data-ui="repo.inspector.toggle"]').attributes('aria-label')).toBe('Expand inspector')
    await wrapper.get('[data-ui="repo.inspector.toggle"]').trigger('click')
    expect(wrapper.get('.repo-inspector').attributes('style')).toContain('320px')
  })

  it('reloads a tab whose refresh settled while it was parked', async () => {
    const { store } = mountView()
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', diffLoadState: 'ready', diffFiles: [diffFile] })
    store.registerTab('tab-b')
    const parkedB = store.tabStates['tab-b']
    if (parkedB === undefined) throw new Error('Missing parked tab-b state')
    parkedB.repoPath = '/other'
    commands.getDiff.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await flushPromises()

    store.activateTab('tab-b')
    await flushPromises()
    const parkedA = store.tabStates['tab-a']
    if (parkedA === undefined) throw new Error('Missing parked tab-a state')
    const before = parkedA.refreshRevision
    parkedA.refreshRevision = before + 1
    expect(parkedA.refreshRevision).toBeGreaterThan(before)

    const settled = commands.getDiff.mock.calls.length
    store.activateTab('tab-a')
    await flushPromises()
    expect(commands.getDiff.mock.calls.length).toBeGreaterThan(settled)
  })

  it('does not reload the diff when a switch alone moves refreshRevision', async () => {
    const { store } = mountView()
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', diffLoadState: 'ready', diffFiles: [diffFile] })
    store.registerTab('tab-b')
    const parkedB = store.tabStates['tab-b']
    if (parkedB === undefined) throw new Error('Missing parked tab-b state')
    parkedB.repoPath = '/other'
    parkedB.diffLoadState = 'ready'
    parkedB.refreshRevision = store.refreshRevision + 2
    commands.getDiff.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await flushPromises()

    store.activateTab('tab-b')
    await flushPromises()
    store.activateTab('tab-a')
    await flushPromises()

    const parked = store.tabStates['tab-b']
    if (parked === undefined) throw new Error('Missing parked tab-b state')
    expect(parked.refreshRevision).not.toBe(store.refreshRevision)
    const settled = commands.getDiff.mock.calls.length
    expect(settled).toBeGreaterThan(0)

    store.activateTab('tab-b')
    await flushPromises()
    expect(commands.getDiff.mock.calls.length).toBe(settled)
  })

  it('preserves selected commit, file and graph search when returning from settings', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit], selectedSha: childCommit.sha, commitDiffFiles: [diffFile], selectedPath: 'after.ts', commitDiffLoadState: 'ready' })
    await nextTick()
    await wrapper.get('.repo-viewbar input[type="search"]').setValue('credential')
    expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(true)
    await wrapper.get('[data-ui="repo.settings.open"]').trigger('click')
    expect(wrapper.get('[data-ui="repo.settings"]').isVisible()).toBe(true)
    expect(wrapper.get('.repo-body').attributes('style')).toContain('display: none')
    await wrapper.get('[data-ui="repo.settings.back"]').trigger('click')
    expect(wrapper.get('.repo-body').attributes('style') ?? '').not.toContain('display: none')
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.selectedPath).toBe('after.ts')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('query')).toBe('credential')
  })

})

it('retains a locate request when refresh removes the selected commit from the loaded window', async () => {
  const { store, wrapper } = mountView()
  store.$patch({ commitGraph: [childCommit, rootCommit], selectedSha: childCommit.sha })
  await nextTick()
  store.commitGraph = [rootCommit]
  store.selectedSha = null
  await nextTick()
  expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toEqual({ kind: 'commit', sha: childCommit.sha })
})
