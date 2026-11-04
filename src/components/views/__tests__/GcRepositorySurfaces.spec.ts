import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcRebasePreview from '@/components/organisms/GcRebasePreview.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRepositoryInsights from '@/components/organisms/GcRepositoryInsights.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import { CONFLICT_COPY } from '@/constants/conflict'
import { REBASE_COPY } from '@/constants/rebase'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRebaseStore } from '@/stores/rebase'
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
  return { wrapper, repository, rebase: useRebaseStore(pinia), shell: useShellStore(pinia) }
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

  it('reaches interactive rebase and renders the delivered organism', async () => {
    const { wrapper, repository, shell } = mountView()
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    shell.navigate({ view: 'repository', surface: 'rebase' })
    await nextTick()
    const panel = wrapper.getComponent(GcRebasePanel)
    expect(panel.isVisible()).toBe(true)
    expect(panel.get('h2').text()).toBe(REBASE_COPY.heading)
    expect(panel.find('fieldset').exists()).toBe(true)
    expect(wrapper.getComponent(GcRebasePreview).isVisible()).toBe(true)
  })

  it('reaches worktree management in the workspace and renders the delivered organism', async () => {
    const { wrapper, repository } = mountView()
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    await flushPromises()
    expect(wrapper.get('[data-ui="explorer-manage-worktrees"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="explorer-manage-worktrees"]').trigger('click')
    await flushPromises()
    const panel = wrapper.getComponent(GcWorktreeManager)
    expect(panel.isVisible()).toBe(true)
    expect(panel.get('section').attributes('aria-label')).toBe(WORKTREE_COPY.heading)
    expect(panel.find('form').exists()).toBe(true)
    expect(commands.listWorktrees).toHaveBeenCalledWith('/repo')
    await wrapper.get('[data-ui="explorer-manage-worktrees"]').trigger('click')
    expect(wrapper.findComponent(GcWorktreeManager).exists()).toBe(false)
  })

  it('clears the worktree branch prefill once the manager is closed', async () => {
    const { wrapper, repository } = mountView()
    repository.registerTab('tab-a')
    repository.registerTab('tab-b')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    await flushPromises()
    const setWorktreeDraftBranch = vi.spyOn(repository, 'setWorktreeDraftBranch')
    wrapper.getComponent(GcWorkspaceSidebar).vm.$emit('createWorktree', 'alpha')
    await flushPromises()
    // NGG-221 F21: the prefill must route through the tab-scoped action, not a
    // hand write to worktreeDraft, so a reverted GcWorktreeManager is caught.
    expect(setWorktreeDraftBranch).toHaveBeenCalledWith('alpha')
    const branchField = () => wrapper.getComponent(GcWorktreeManager).get<HTMLInputElement>('input[name="worktreeBranch"]')
    expect(branchField().element.value).toBe('alpha')
    expect(repository.resolveTab('tab-b')?.state.worktreeDraft.branch).toBe('')
    repository.resetWorktreeDraft()
    await nextTick()
    expect(branchField().element.value).toBe('')
    await wrapper.get('[data-ui="explorer-manage-worktrees"]').trigger('click')
    expect(wrapper.findComponent(GcWorktreeManager).exists()).toBe(false)
    await wrapper.get('[data-ui="explorer-manage-worktrees"]').trigger('click')
    await flushPromises()
    expect(branchField().element.value).toBe('')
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

  it('previews kept rebase steps and reacts to edits without changing the plan', async () => {
    const { wrapper, repository, rebase, shell } = mountView()
    repository.repoPath = '/repo'
    const session = rebase.sessionFor('/repo')
    session.plan = { upstreamOid: 'base', headOid: 'head', steps: [
      { action: 'reword', commitOid: 'one', message: 'First message' },
      { action: 'squash', commitOid: 'two', message: null },
      { action: 'fixup', commitOid: 'three', message: null },
      { action: 'drop', commitOid: 'four', message: null },
      { action: 'reword', commitOid: 'five', message: 'Last message' },
    ] }
    shell.navigate({ view: 'repository', surface: 'rebase' })
    await nextTick()
    const preview = wrapper.getComponent(GcRebasePreview)
    const rows = preview.findAll('li')
    expect(session.plan.steps.length).toBeGreaterThan(0)
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.map((row) => row.text())).toEqual(['Last message', 'First message'])
    session.plan.steps[0].message = 'Updated message'
    await nextTick()
    expect(preview.text()).toContain('Updated message')
    expect(session.plan.steps).toHaveLength(5)
    repository.repoPath = '/other'
    await nextTick()
    expect(preview.find('ol').exists()).toBe(false)
  })
})
