import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepoCard from '@/components/molecules/GcRepoCard.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcDashboardView from '@/components/views/GcDashboardView.vue'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useProvidersStore } from '@/stores/providers'
import { DASHBOARD_COPY } from '@/constants/copy'
import { DASHBOARD_ATTENTION_COPY, WORKSPACE_COPY } from '@/constants/dashboard'
import { DASHBOARD_SUMMARY_COPY } from '@/constants/dashboardSummary'
import { REPOSITORY_UNAVAILABLE_REASON_COPY } from '@/constants/repositoryRefresh'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useWorkspaceStore } from '@/stores/workspace'
import { currentRecentRepositoriesKey } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { commands } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
beforeEach(() => {
  localStorage.removeItem(currentRecentRepositoriesKey()!)
  vi.spyOn(commands, 'loadRecentRepositories').mockResolvedValue({ status: 'ok', data: [] })
  vi.spyOn(commands, 'replaceRecentRepositories').mockResolvedValue({ status: 'ok', data: null })
  vi.spyOn(commands, 'listRepositoryGrants').mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
})
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

function mountDashboard() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const repository = useRepositoryStore(pinia)
  const shell = useShellStore(pinia)
  const recent = useRecentRepositories(pinia)
  recent.initialLoadPending = false
  useProvidersStore(pinia).accountsLoaded = true
  const dashboard = useDashboardRepositoriesStore(pinia)
  const activate = vi.spyOn(dashboard, 'activate').mockImplementation(() => undefined)
  const deactivate = vi.spyOn(dashboard, 'deactivate')
  const workspace = useWorkspaceStore(pinia)
  const wrapper = mount(GcDashboardView, { global: { plugins: [pinia] } })
  return { wrapper, repository, shell, recent, dashboard, activate, deactivate, workspace }
}

describe('GcDashboardView', () => {
  it('shows loading surfaces before the first local and account reads settle', async () => {
    const { wrapper, recent } = mountDashboard()
    recent.initialLoadPending = true
    useProvidersStore().accountsLoaded = false
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).toContain(WORKSPACE_COPY.checking)
    expect(wrapper.text()).not.toContain(DASHBOARD_COPY.noRecent)
    expect(wrapper.find('[data-connection-id="reviews"]').exists()).toBe(true)
  })
  it('shows repository coverage and unknown attention without fabricated provider counts', () => {
    const { wrapper } = mountDashboard()
    expect(wrapper.get('h1').text()).toBe(WORKSPACE_COPY.title)
    expect(wrapper.findAll('h2').map(heading => heading.text())).toEqual([WORKSPACE_COPY.recent, WORKSPACE_COPY.attention])
    const panelHeaders = wrapper.findAllComponents(GcSectionHeader)
    expect(panelHeaders).toHaveLength(2)
    expect(panelHeaders.map(header => header.props('variant'))).toEqual(['panel', 'panel'])
    expect(wrapper.findAll('.dashboard-summary [role="tab"]')).toHaveLength(2)
    expect(wrapper.findAll('.dashboard-summary [data-count-badge]').map(value => value.text())).toEqual(['0', DASHBOARD_SUMMARY_COPY.unknown])
    expect(wrapper.text()).toContain(DASHBOARD_ATTENTION_COPY.empty)
    expect(wrapper.text()).toContain(DASHBOARD_COPY.noRecent)
    expect(wrapper.find('[data-connection-id="reviews"]').exists()).toBe(false)
  })

  it('shows a saved unavailable repository before the first status refresh', async () => {
    const { wrapper, recent, dashboard } = mountDashboard()
    recent.repositories = [
      { path: '/missing', openedAt: 1, availability: 'missing' },
      { path: '/corrupt', openedAt: 2, availability: 'invalidRepository' },
      { path: '/denied', openedAt: 3, availability: 'permissionDenied' },
      { path: '/changed', openedAt: 4, availability: 'identityChanged' },
    ]
    await wrapper.vm.$nextTick()
    expect(dashboard.rows).toHaveLength(4)
    expect(dashboard.rows[0]?.phase).toBe('unavailable')
    expect(dashboard.rows[0]?.message).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.missing)
    expect(dashboard.rows[1]?.message).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.invalidRepository)
    expect(dashboard.rows[2]?.message).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.permissionDenied)
    expect(dashboard.rows[3]?.message).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.identityChanged)
    expect(wrapper.findAllComponents(GcRepoCard)).toHaveLength(4)
    const cards = wrapper.findAllComponents(GcRepoCard)
    expect(cards.length).toBeGreaterThan(0)
    for (const card of cards) {
      expect(card.get('[data-ui="repository-unavailable-badge"]').text()).toBe(WORKSPACE_COPY.attentionBadge)
      expect(card.get('.repo-open').text()).toBe(WORKSPACE_COPY.reopenRecent)
      expect(card.text()).not.toContain(REPOSITORY_UNAVAILABLE_REASON_COPY.identityChanged)
      expect(card.get('.repo-unavailable').text()).toBe('')
      expect(card.findAll('.repo-metric')).toHaveLength(0)
    }
  })

  it('uses the same plain branch treatment for every ready repository', async () => {
    const { wrapper, recent, dashboard } = mountDashboard()
    for (const name of ['main', 'phase4']) {
      const path = `/work/${name}`
      recent.recordRepository(path, 1)
      dashboard.snapshots[path] = {
        phase: 'ready', status: { head: name, headSha: null, detached: false, entries: [] },
        branches: null, checkedAt: 1, message: null, detail: null,
      }
    }
    await wrapper.vm.$nextTick()
    const chips = wrapper.findAll('.repo-branch .inline-flex')
    expect(chips).toHaveLength(2)
    expect(chips.map(chip => chip.text()).sort()).toEqual(['main', 'phase4'])
    expect(wrapper.findAll('.repository-branch-chip')).toHaveLength(0)
  })

  it('activates repository status tracking and disposes it on unmount', () => {
    const { wrapper, activate, deactivate } = mountDashboard()
    expect(activate).toHaveBeenCalledTimes(1)
    expect(deactivate).not.toHaveBeenCalled()
    wrapper.unmount()
    expect(deactivate).toHaveBeenCalledTimes(1)
  })

  it('filters all saved paths and resumes an active repository even when it is not first', async () => {
    const { wrapper, recent, repository, shell, workspace } = mountDashboard()
    recent.recordRepository('/work/active', 1)
    recent.recordRepository('/work/other', 2)
    workspace.openRepositoryTab('/work/active')
    repository.$patch({ repoPath: '/work/active', loadState: 'ready', selectedSha: 'selected', selectedPath: 'file.rs' })
    const load = vi.spyOn(repository, 'loadRepository')
    await wrapper.vm.$nextTick()
    expect(wrapper.findAllComponents(GcRepoCard)).toHaveLength(2)
    await wrapper.get('input[type="search"]').setValue('ACTIVE')
    expect(wrapper.findAllComponents(GcRepoCard)).toHaveLength(1)
    await wrapper.get('button[aria-label="Resume: active"]').trigger('click')
    expect(load).not.toHaveBeenCalled()
    expect(shell.activeView).toBe('repository')
    expect(repository.selectedSha).toBe('selected')
    expect(repository.selectedPath).toBe('file.rs')
    await wrapper.get('input[type="search"]').setValue('absent')
    expect(wrapper.findAllComponents(GcRepoCard)).toHaveLength(0)
    expect(wrapper.text()).toContain(WORKSPACE_COPY.noMatches)
  })

  it('renders no empty toolbar card when no repository is open', () => {
    const { wrapper } = mountDashboard()
    expect(wrapper.find('[data-ui="workspace.toolbar"]').exists()).toBe(false)
  })

  it('updates repository coverage as recent paths are added without adding duplicate repository controls', async () => {
    const { wrapper, recent } = mountDashboard()
    recent.recordRepository('/work/repo', 1)
    await wrapper.vm.$nextTick()
    expect(wrapper.findAllComponents(GcRepoCard)).toHaveLength(1)
    expect(wrapper.findAll('.dashboard-summary [data-count-badge]')[0]!.text()).toBe('1')
    expect(wrapper.findAll('.dashboard-summary [data-count-badge]')[1]!.text()).toBe(DASHBOARD_SUMMARY_COPY.unknown)
    expect(wrapper.find('[data-ui="workspace.toolbar"]').exists()).toBe(false)
  })

  it('prunes snapshots for repositories that are no longer recent', async () => {
    const { wrapper, recent, dashboard } = mountDashboard()
    dashboard.snapshots['/work/removed'] = { phase: 'unavailable', status: null, branches: null,
      checkedAt: null, message: 'Unavailable', detail: null }
    dashboard.snapshots['/work/current'] = { phase: 'unavailable', status: null, branches: null,
      checkedAt: null, message: 'Unavailable', detail: null }
    recent.recordRepository('/work/current', 1)
    const snapshotPopulation = Object.keys(dashboard.snapshots).length
    expect(snapshotPopulation).toBeGreaterThan(0)
    await wrapper.vm.$nextTick()
    expect(dashboard.snapshots['/work/current']).toBeDefined()
    expect(dashboard.snapshots['/work/removed']).toBeUndefined()
  })

  it('does not show a stale clean badge on the current repository after a refresh failure', async () => {
    const { wrapper, recent, repository, workspace } = mountDashboard()
    recent.recordRepository('/work/repo', 1)
    workspace.openRepositoryTab('/work/repo')
    repository.$patch({ repoPath: '/work/repo', loadState: 'ready', status: { head: 'main', headSha: null, detached: false, entries: [] }, stagingError: { code: 'ipc', message: 'Refresh unavailable' } })
    await wrapper.vm.$nextTick()
    const card = wrapper.getComponent(GcRepoCard)
    expect(card.text()).toContain(WORKSPACE_COPY.previousClean)
    expect(card.text()).toContain(WORKSPACE_COPY.stale)
    expect(card.get('.repo-changes .repo-metric-value').text()).toBe(WORKSPACE_COPY.previousClean)
  })
})
