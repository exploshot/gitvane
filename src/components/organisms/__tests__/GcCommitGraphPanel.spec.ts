import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import { childCommit, FIXTURE_NOW_MS, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import type { RepositoryStatus, StatusEntry } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getDiff: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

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
  commands.getDiff.mockResolvedValue({ status: 'ok', data: [] })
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
  it('always heads the table and withholds the working-tree row until the graph is ready', async () => {
    const { store, wrapper } = mountPanel()
    expect(wrapper.findComponent(GcCommitGraphHeader).exists()).toBe(true)
    expect(wrapper.findComponent(GcUncommittedRow).exists()).toBe(false)

    store.$patch({ loadState: 'loading' })
    await nextTick()
    expect(wrapper.findComponent(GcUncommittedRow).exists()).toBe(false)

    store.$patch({ loadState: 'ready', status })
    await nextTick()
    expect(status.entries.length).toBeGreaterThan(0)
    const uncommitted = wrapper.findComponent(GcUncommittedRow)
    expect(uncommitted.exists()).toBe(true)
    expect(uncommitted.props('changeCount')).toBe(status.entries.length)
    expect(uncommitted.props('selected')).toBe(true)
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
    expect(commands.getDiff).toHaveBeenCalledTimes(1)
    expect(commands.getDiff).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'treeToTree', old_sha: rootCommit.sha, new_sha: childCommit.sha,
    })
    expect(wrapper.getComponent({ name: LIST_NAME }).props('selectedSha')).toBe(childCommit.sha)
  })

  it('returns to the working tree when the pinned row is chosen', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      repoPath: REPO_PATH, commitGraph: [childCommit], loadState: 'ready', status,
      selectedSha: childCommit.sha, selectedPath: 'src/main.ts',
    })
    await nextTick()

    const uncommitted = wrapper.findComponent(GcUncommittedRow)
    expect(uncommitted.props('selected')).toBe(false)
    await uncommitted.trigger('click')

    expect(store.selectedSha).toBeNull()
    expect(store.selectedPath).toBeNull()
    expect(store.commitDiffFiles).toHaveLength(0)
    expect(commands.getDiff).not.toHaveBeenCalled()
  })
})
