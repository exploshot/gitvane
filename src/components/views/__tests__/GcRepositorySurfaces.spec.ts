import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcRepositoryInsights from '@/components/organisms/GcRepositoryInsights.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import { CONFLICT_COPY } from '@/constants/conflict'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

const commands = vi.hoisted(() => ({
  cherryPickInProgress: vi.fn(),
  listWorktrees: vi.fn(), getMergeConflicts: vi.fn(),
  listBranchIntegrationSessions: vi.fn(),
  listSubmodules: vi.fn(), inspectSubmodule: vi.fn(), cancelJob: vi.fn(),
  listAgentWorktreeLeases: vi.fn(),
}))
vi.mock('@/types/generated/bindings', async (importOriginal) => ({ ...await importOriginal<typeof import('@/types/generated/bindings')>(), commands }))

enableAutoUnmount(afterEach)

beforeEach(() => {
  vi.resetAllMocks()
  commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: false })
  commands.listBranchIntegrationSessions.mockResolvedValue({ status: 'ok', data: [] })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
  commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [] })
  commands.listSubmodules.mockResolvedValue({ status: 'ok', data: { entries: [], truncation: null, issues: [] } })
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: { state: 'cancelled' } })
  commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [] })
})

function mountView() {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.loadState = 'ready'
  const wrapper = mount(GcRepositoryView, {
    global: { plugins: [pinia], stubs: { GcCommitGraphList: true } },
  })
  return { wrapper, repository, shell: useShellStore(pinia) }
}

describe('repository tools', () => {
  it('opens Insights as a repository tab and reveals a selected commit in History', async () => {
    const { wrapper, repository, shell } = mountView()
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    shell.navigate({ view: 'repository', surface: 'insights' })
    await flushPromises()
    const insights = wrapper.getComponent(GcRepositoryInsights)
    expect(insights.isVisible()).toBe(true)
    const sha = 'a'.repeat(40)
    insights.vm.$emit('openCommit', sha)
    await flushPromises()
    expect(shell.repositorySurface).toBe('graph')
    expect(repository.selectedSha).toBe(sha)
  })

  it('reaches conflict resolution and renders the delivered organism with store context', async () => {
    const { wrapper, repository, shell } = mountView()
    repository.repoPath = '/repo'
    repository.status = { head: 'main', headSha: 'a'.repeat(40), detached: false, entries: [] }
    repository.branches = [{
      name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: 'a'.repeat(40),
      isHead: true, upstream: null, ahead: 0, behind: 0,
    }]
    shell.navigate({ view: 'repository', surface: 'conflicts' })
    await flushPromises()
    expect(wrapper.get('[data-repository-surface="conflicts"]').attributes('aria-selected')).toBe('true')
    const panel = wrapper.getComponent(GcConflictResolutionPanel)
    expect(panel.isVisible()).toBe(true)
    expect(panel.props()).toMatchObject({
      repoPath: '/repo', ourLabel: 'main', theirLabel: null,
    })
    expect(panel.get('h1').text()).toBe(CONFLICT_COPY.heading)
    expect(panel.getComponent(GcIcon).props('name')).toBe('warning')
    expect(commands.getMergeConflicts).toHaveBeenCalledWith('/repo')
    repository.repoPath = '/other'
    await flushPromises()
    expect(panel.props('repoPath')).toBe('/other')
    expect(commands.getMergeConflicts).toHaveBeenLastCalledWith('/other')
    await wrapper.get('[data-repository-surface="graph"]').trigger('click')
    expect(wrapper.findComponent(GcConflictResolutionPanel).exists()).toBe(false)
  })

  it('keeps conflict resolution idle when no repository is open', async () => {
    const { wrapper, shell } = mountView()
    shell.navigate({ view: 'repository', surface: 'conflicts' })
    await nextTick()
    expect(wrapper.get('[data-conflict-idle]').text()).toBe(CONFLICT_COPY.idle)
    expect(commands.getMergeConflicts).not.toHaveBeenCalled()
  })
})
