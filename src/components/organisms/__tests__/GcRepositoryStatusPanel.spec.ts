import { enableAutoUnmount, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcRepositoryStatusGroup from '@/components/molecules/GcRepositoryStatusGroup.vue'
import RepositoryView from '@/components/views/RepositoryView.vue'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import type { RepositoryStatus } from '@/types/generated/bindings'

const { fetchCommitGraph, fetchBranches, fetchRepositoryStatus } = vi.hoisted(() => ({
  fetchCommitGraph: vi.fn(),
  fetchBranches: vi.fn(),
  fetchRepositoryStatus: vi.fn(),
}))

vi.mock('@/composables/useRepository', () => ({
  fetchCommitGraph,
  fetchBranches,
  fetchRepositoryStatus,
}))

const { useRepositoryStore } = await import('@/stores/repository')

enableAutoUnmount(afterEach)

const REPO_PATH = '/status-panel-test'
const emptyStatus: RepositoryStatus = { head: null, headSha: null, detached: false, entries: [] }
const changedStatus: RepositoryStatus = {
  ...emptyStatus,
  entries: [
    { path: 'both.ts', origPath: null, indexStatus: 'added', worktreeStatus: 'modified' },
    { path: 'new.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'untracked' },
    { path: 'renamed.ts', origPath: 'old.ts', indexStatus: 'renamed', worktreeStatus: 'unmodified' },
    { path: 'conflict.ts', origPath: null, indexStatus: 'conflicted', worktreeStatus: 'conflicted' },
    { path: 'ignored.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'ignored' },
  ],
}

beforeEach(() => {
  fetchCommitGraph.mockReset().mockResolvedValue({ status: 'ok', data: [] })
  fetchBranches.mockReset().mockResolvedValue({ status: 'ok', data: [] })
  fetchRepositoryStatus.mockReset().mockResolvedValue({ status: 'ok', data: emptyStatus })
  localStorage.clear()
})

function mountPanel() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcRepositoryStatusPanel, { global: { plugins: [pinia] } })
  return { store, wrapper }
}

describe('GcRepositoryStatusPanel', () => {
  it('shows idle state before opening a repository', () => {
    const { wrapper } = mountPanel()
    expect(wrapper.get('section').attributes('aria-label')).toBe(REPOSITORY_STATUS_COPY.heading)
    expect(wrapper.text()).toContain(REPOSITORY_STATUS_COPY.idle)
  })

  it('shows loading instead of stale changes', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ status: changedStatus, loadState: 'ready' })
    await nextTick()
    expect(wrapper.findAll('li').length).toBeGreaterThan(0)
    store.loadState = 'loading'
    await nextTick()
    expect(wrapper.get('section').attributes('aria-busy')).toBe('true')
    expect(wrapper.text()).toContain(REPOSITORY_COPY.loading)
    expect(wrapper.findAll('li')).toHaveLength(0)
  })

  it('renders a clean empty repository and all empty status sections', async () => {
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    expect(fetchRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(fetchRepositoryStatus).toHaveBeenCalledWith(REPO_PATH)
    expect(wrapper.text()).toContain(REPOSITORY_STATUS_COPY.clean)
    const groups = wrapper.findAllComponents(GcRepositoryStatusGroup)
    expect(groups.length).toBeGreaterThan(0)
    expect(groups.map((group: VueWrapper<InstanceType<typeof GcRepositoryStatusGroup>>) => group.props('group'))).toEqual(REPOSITORY_STATUS_GROUPS)
    for (const group of groups) {
      expect(group.get('h2').text()).toBe(REPOSITORY_STATUS_COPY.groups[group.props('group')])
      expect(group.text()).toContain(REPOSITORY_STATUS_COPY.emptyGroup)
      expect(group.findAll('li')).toHaveLength(0)
    }
  })

  it('separates staged, unstaged and untracked changes and shows renames and conflicts', async () => {
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: changedStatus })
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    expect(fetchRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(fetchRepositoryStatus).toHaveBeenCalledWith(REPO_PATH)
    const groups = wrapper.findAllComponents(GcRepositoryStatusGroup)
    expect(groups.length).toBeGreaterThan(0)
    expect(groups.map((group: VueWrapper<InstanceType<typeof GcRepositoryStatusGroup>>) => group.props('group'))).toEqual(REPOSITORY_STATUS_GROUPS)
    const staged = wrapper.get('[data-status-group="staged"]')
    const unstaged = wrapper.get('[data-status-group="unstaged"]')
    const untracked = wrapper.get('[data-status-group="untracked"]')
    expect(staged.findAll('li')).toHaveLength(2)
    expect(unstaged.findAll('li')).toHaveLength(2)
    expect(untracked.findAll('li')).toHaveLength(1)
    expect(staged.text()).toContain('both.ts')
    expect(unstaged.text()).toContain('both.ts')
    expect(staged.text()).toContain(REPOSITORY_STATUS_COPY.renamedPath('old.ts', 'renamed.ts'))
    expect(unstaged.text()).toContain(REPOSITORY_STATUS_COPY.statuses.conflicted)
    expect(untracked.text()).toContain('new.ts')
    expect(wrapper.text()).not.toContain('ignored.ts')
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.clean)
  })

  it('surfaces a typed status IPC error after clearing previously rendered changes', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ loadState: 'ready', status: changedStatus })
    await nextTick()
    expect(wrapper.findAll('li').length).toBeGreaterThan(0)
    const error = { code: 'status', message: 'Status unavailable' }
    fetchRepositoryStatus.mockResolvedValue({ status: 'error', error })
    await store.loadRepository(REPO_PATH)
    expect(fetchRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(fetchRepositoryStatus).toHaveBeenCalledWith(REPO_PATH)
    expect(wrapper.get('[role="alert"]').text()).toContain(error.code)
    expect(wrapper.get('[role="alert"]').text()).toContain(error.message)
    expect(wrapper.findAll('li')).toHaveLength(0)
  })

  it('surfaces a rejected IPC invocation', async () => {
    fetchRepositoryStatus.mockRejectedValue(new Error('Connection lost'))
    const { store, wrapper } = mountPanel()
    await store.loadRepository(REPO_PATH)
    expect(fetchRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(fetchRepositoryStatus).toHaveBeenCalledWith(REPO_PATH)
    expect(wrapper.get('[role="alert"]').text()).toContain('Connection lost')
    expect(wrapper.get('[role="alert"]').text()).toContain('ipc')
  })

  it('rejects malformed entries without silently displaying a clean repository', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ loadState: 'ready', status: changedStatus })
    await nextTick()
    expect(wrapper.findAll('li').length).toBeGreaterThan(0)
    fetchRepositoryStatus.mockResolvedValue({
      status: 'ok',
      data: { ...emptyStatus, entries: [{ path: '<script>bad</script>', indexStatus: 'unknown' }] },
    })
    await store.loadRepository(REPO_PATH)
    expect(fetchRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(fetchRepositoryStatus).toHaveBeenCalledWith(REPO_PATH)
    expect(wrapper.get('[role="alert"]').text()).toContain(SHELL_COPY.invalidDto)
    expect(wrapper.findAll('li')).toHaveLength(0)
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.clean)
  })

  it('mounts the ready graph and working tree together through the view slot', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    const wrapper = mount(RepositoryView, {
      global: { plugins: [pinia], stubs: { GcCommitGraphList: true } },
    })
    expect(wrapper.findComponent(GcRepositoryStatusPanel).exists()).toBe(true)
    store.$patch({
      loadState: 'ready',
      status: changedStatus,
      commitGraph: [{
        sha: 'commit', parents: [], summary: 'Commit', body: null,
        author: { name: 'Author', email: 'test@example.com', timestamp: 0, offsetMinutes: 0 },
        committer: { name: 'Author', email: 'test@example.com', timestamp: 0, offsetMinutes: 0 },
      }],
    })
    await nextTick()
    expect(wrapper.getComponent({ name: 'GcCommitGraphList' }).props('commits')).toEqual(store.commitGraph)
    expect(wrapper.getComponent(GcRepositoryStatusPanel).findAll('li').length).toBeGreaterThan(0)
  })
})
