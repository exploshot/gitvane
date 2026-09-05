import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import RepositoryView from '@/components/views/RepositoryView.vue'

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
  const wrapper = mount(RepositoryView, {
    global: { plugins: [pinia], stubs: { GcCommitGraphList: true } },
  })
  return { store, wrapper }
}

describe('RepositoryView', () => {
  it('lays the workspace, graph and working-tree columns side by side', () => {
    const { wrapper } = mountView()
    expect(wrapper.findComponent(GcWorkspaceSidebar).exists()).toBe(true)
    expect(wrapper.findComponent(GcCommitGraphPanel).exists()).toBe(true)
    expect(wrapper.findComponent(GcRepositoryStatusPanel).exists()).toBe(true)
    expect(wrapper.findComponent(GcDiffViewer).exists()).toBe(true)
    expect(wrapper.findComponent(GcCommitDetailPanel).exists()).toBe(false)
  })

  it('swaps the third column to the commit detail once a commit is selected', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit], selectedSha: childCommit.sha })
    await nextTick()

    expect(wrapper.findComponent(GcCommitDetailPanel).exists()).toBe(true)
    expect(wrapper.findComponent(GcRepositoryStatusPanel).exists()).toBe(false)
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
})
