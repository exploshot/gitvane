import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import { childCommit, FIXTURE_NOW_MS, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import { COMMIT_GRAPH_OVERFLOW_COPY } from '@/constants/graph'
import type { RepositoryStatus, StatusEntry } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), listDiffFiles: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
const navigation = vi.hoisted(() => ({ openPath: vi.fn() }))
vi.mock('@/composables/useRepositoryNavigation', () => ({ useRepositoryNavigation: () => navigation }))

const { useRepositoryStore } = await import('@/stores/repository')

enableAutoUnmount(afterEach)

const LIST_NAME = 'GcCommitGraphList'
const REPO_PATH = '/tmp/next-git-gui'
const entry: StatusEntry = {
  path: 'src/main.ts', origPath: null, indexStatus: 'modified', worktreeStatus: 'unmodified',
}
const status: RepositoryStatus = {
  head: 'main', headSha: childCommit.sha, detached: false, entries: [entry, { ...entry, path: 'src/app.vue' }],
}
const branch = makeBranch('main', childCommit.sha)

beforeEach(() => {
  vi.resetAllMocks()
  navigation.openPath.mockResolvedValue(undefined)
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
  localStorage.clear()
})

function mountPanel() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcCommitGraphPanel, {
    props: { now: FIXTURE_NOW_MS },
    global: { plugins: [pinia], stubs: { GcCommitGraphList: true } },
  })
  return { store, wrapper }
}

describe('GcCommitGraphPanel', () => {
  it('passes real WIP snapshots into the virtualized list only when ready', async () => {
    const { store, wrapper } = mountPanel()
    expect(wrapper.findComponent(GcCommitGraphHeader).exists()).toBe(true)
    expect(wrapper.findComponent({ name: LIST_NAME }).exists()).toBe(false)
    store.$patch({ loadState: 'loading' })
    await nextTick()
    expect(wrapper.findComponent({ name: LIST_NAME }).exists()).toBe(false)
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit, rootCommit], loadState: 'ready', status })
    await nextTick()
    expect(status.entries.length).toBeGreaterThan(0)
    const rows = wrapper.getComponent({ name: LIST_NAME }).props('worktrees')
    expect(rows).toHaveLength(1)
    expect(rows[0]).toMatchObject({ path: REPO_PATH, headOid: childCommit.sha, changeCount: status.entries.length, isCurrent: true })
  })

  it('feeds the virtualized list the graph, its refs and the selection', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ commitGraph: [childCommit, rootCommit], branches: [branch], selectedSha: childCommit.sha, loadState: 'ready' })
    await nextTick()

    const list = wrapper.getComponent({ name: LIST_NAME })
    expect(list.props('commits')).toEqual([childCommit, rootCommit])
    expect(list.props('selectedSha')).toBe(childCommit.sha)
    expect(list.props('now')).toBe(FIXTURE_NOW_MS)
    const refsBySha = list.props('refsBySha')
    expect(refsBySha).toBeInstanceOf(Map)
    expect(store.refsBySha.get(childCommit.sha)).toEqual([branch])
  })

  it('asks the store to select the commit the list reports', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit, rootCommit], loadState: 'ready', status })
    await nextTick()
    expect(store.selectedSha).toBeNull()

    wrapper.getComponent({ name: LIST_NAME }).vm.$emit('select', childCommit.sha)
    await flushPromises()

    expect(store.selectedSha).toBe(childCommit.sha)
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'treeToTree', oldSha: rootCommit.sha, newSha: childCommit.sha,
    })
    expect(wrapper.getComponent({ name: LIST_NAME }).props('selectedSha')).toBe(childCommit.sha)
  })

  it('inspects worktree WIP without loading a different repository or clearing commit context', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], loadState: 'ready', status, selectedSha: childCommit.sha, selectedPath: 'src/main.ts' })
    const load = vi.spyOn(store, 'loadRepository')
    await nextTick()
    wrapper.getComponent({ name: LIST_NAME }).vm.$emit('inspectWorktree', '/work/another')
    expect(wrapper.emitted('inspectWorktree')).toEqual([['/work/another']])
    expect(store.repoPath).toBe(REPO_PATH)
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.selectedPath).toBe('src/main.ts')
    expect(load).not.toHaveBeenCalled()
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
  })

  it('forwards search and worktree selection into the same graph list', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ commitGraph: [childCommit], loadState: 'ready' })
    await wrapper.setProps({ query: 'feature', selectedWorktree: '/work/feature' })
    const list = wrapper.getComponent({ name: LIST_NAME })
    expect(list.props('query')).toBe('feature')
    expect(list.props('selectedWorktree')).toBe('/work/feature')
  })

  it('explains the overflow rail and clears its summary when all lanes fit', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ commitGraph: [childCommit], loadState: 'ready' })
    await nextTick()
    const list = wrapper.getComponent({ name: LIST_NAME })
    list.vm.$emit('overflowLanes', 92)
    await nextTick()
    const summary = wrapper.get('[data-graph-overflow-summary]')
    expect(wrapper.findAll('[data-graph-overflow-summary]')).toHaveLength(1)
    expect(summary.attributes('tabindex')).toBe('0')
    expect(summary.text()).toContain(COMMIT_GRAPH_OVERFLOW_COPY.count(92))
    await summary.trigger('focusin')
    await nextTick()
    expect(document.body.querySelector('[role="tooltip"]')?.textContent).toBe(COMMIT_GRAPH_OVERFLOW_COPY.explanation)
    list.vm.$emit('overflowLanes', 0)
    await nextTick()
    expect(wrapper.find('[data-graph-overflow-summary]').exists()).toBe(false)
  })

  it('keeps header and virtualized rows aligned after resizing a column', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ commitGraph: [childCommit], loadState: 'ready' })
    await nextTick()
    const header = wrapper.getComponent(GcCommitGraphHeader)
    header.vm.$emit('resize', 'refs', 240)
    await nextTick()
    const widths = header.props('widths')
    expect(widths).toBeDefined()
    if (widths === undefined) throw new Error('The graph header must receive shared widths')
    expect(widths.refs).toBe(240)
    expect(wrapper.getComponent({ name: LIST_NAME }).props('widths')).toEqual(widths)
  })
})

describe('graph ref actions', () => {
  async function ready() {
    const { store, wrapper } = mountPanel()
    const candidate = makeBranch('candidate', childCommit.sha)
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], branches: [candidate], loadState: 'ready', worktreeLoadState: 'ready', status })
    await nextTick()
    const list = wrapper.getComponent({ name: LIST_NAME })
    const request = { repositoryKey: REPO_PATH, contextKey: list.props('contextKey'), sha: childCommit.sha, fullName: candidate.fullName, worktreePath: null }
    return { store, wrapper, list, request, candidate }
  }

  it('switches an explicitly requested live ref using the existing guarded action', async () => {
    const { store, wrapper, list, request, candidate } = await ready()
    const checkout = vi.spyOn(store, 'checkoutBranch').mockImplementation(async () => {
      store.branches = [{ ...candidate, isHead: true }]
      return true
    })
    expect(checkout).not.toHaveBeenCalled()
    list.vm.$emit('switchRef', request)
    await flushPromises()
    expect(checkout).toHaveBeenCalledTimes(1)
    expect(checkout).toHaveBeenCalledWith(candidate.fullName)
    expect(wrapper.emitted('select')).toEqual([[childCommit.sha]])
  })

  it('routes an occupied ref to its exact worktree and refuses checkout', async () => {
    const { store, list, request, candidate } = await ready()
    store.worktreeRows = [{ worktree: { path: '/linked', branchName: candidate.name, headOid: childCommit.sha, locked: false, prunable: false }, state: null, error: null }]
    await nextTick()
    const checkout = vi.spyOn(store, 'checkoutBranch')
    const occupied = { ...request, worktreePath: '/linked' }
    list.vm.$emit('switchRef', occupied)
    await flushPromises()
    expect(checkout).not.toHaveBeenCalled()
    list.vm.$emit('openRefWorktree', occupied)
    await flushPromises()
    expect(navigation.openPath).toHaveBeenCalledTimes(1)
    expect(navigation.openPath).toHaveBeenCalledWith('/linked')
    expect(checkout).not.toHaveBeenCalled()
  })

  it('rejects old generation, moved ref, mismatched worktree and busy requests', async () => {
    const { store, list, request, candidate } = await ready()
    const checkout = vi.spyOn(store, 'checkoutBranch')
    store.loadGeneration += 1
    await nextTick()
    list.vm.$emit('switchRef', request)
    const current = { ...request, contextKey: list.props('contextKey') }
    store.branches = [{ ...candidate, targetSha: rootCommit.sha }]
    list.vm.$emit('switchRef', current)
    store.branches = [candidate]
    list.vm.$emit('openRefWorktree', { ...current, worktreePath: '/invented' })
    store.stagingPending = { fixture: true }
    list.vm.$emit('switchRef', current)
    await flushPromises()
    expect(checkout).not.toHaveBeenCalled()
    expect(navigation.openPath).not.toHaveBeenCalled()
  })

  it('keeps dirty refusal visible and prevents a second pending action', async () => {
    const { store, list, request } = await ready()
    let finish!: (result: boolean) => void
    const checkout = vi.spyOn(store, 'checkoutBranch').mockImplementation(() => new Promise(resolve => { finish = resolve }))
    list.vm.$emit('switchRef', request)
    await nextTick()
    expect(list.props('refActionPending')).toBe(true)
    list.vm.$emit('switchRef', request)
    expect(checkout).toHaveBeenCalledTimes(1)
    store.branchCheckoutError = { code: 'checkout', message: 'Local changes would be overwritten' }
    finish(false)
    await flushPromises()
    expect(list.props('refActionPending')).toBe(false)
    expect(list.props('refActionError')).toBe('Local changes would be overwritten')
  })

  it('does not select an old ref after a repository switch', async () => {
    const { store, wrapper, list, request } = await ready()
    let finish!: (result: boolean) => void
    vi.spyOn(store, 'checkoutBranch').mockImplementation(() => new Promise(resolve => { finish = resolve }))
    list.vm.$emit('switchRef', request)
    store.repoPath = '/other'
    await nextTick()
    finish(true)
    await flushPromises()
    expect(wrapper.emitted('select')).toBeUndefined()
  })
})
