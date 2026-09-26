import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepoCard from '@/components/molecules/GcRepoCard.vue'
import GcDashboardView from '@/components/views/GcDashboardView.vue'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { DASHBOARD_COPY } from '@/constants/copy'
import { DASHBOARD_CONNECTION_COPY, DASHBOARD_CONNECTIONS, WORKSPACE_COPY } from '@/constants/dashboard'
import { UI_LOCALE } from '@/constants/locale'
import { CLOCK_REFRESH_MS, DATE_FORMAT, RECENT_REPOSITORIES_KEY } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

enableAutoUnmount(afterEach)
beforeEach(() => { localStorage.removeItem(RECENT_REPOSITORIES_KEY) })
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

function mountDashboard() {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const shell = useShellStore(pinia)
  const recent = useRecentRepositories(pinia)
  const wrapper = mount(GcDashboardView, { global: { plugins: [pinia] } })
  return { wrapper, repository, shell, recent }
}

describe('GcDashboardView', () => {
  it('shows local scope and explicit unavailable integrations without fabricated counts', () => {
    vi.useFakeTimers()
    const now = new Date(2026, 8, 4, 9)
    vi.setSystemTime(now)
    const { wrapper } = mountDashboard()

    expect(wrapper.get('h1').text()).toBe(WORKSPACE_COPY.title)
    const workspaceTitleOccurrences = wrapper.text().split(WORKSPACE_COPY.title).length - 1
    expect(workspaceTitleOccurrences).toBeGreaterThan(0)
    expect(workspaceTitleOccurrences).toBe(1)
    expect(wrapper.get('h1 + p').text()).toContain(new Intl.DateTimeFormat(UI_LOCALE, DATE_FORMAT).format(now))
    expect(wrapper.findAll('h2').map((heading) => heading.text())).toEqual([
      WORKSPACE_COPY.recent, WORKSPACE_COPY.attention, WORKSPACE_COPY.connections,
    ])
    expect(DASHBOARD_CONNECTIONS).toHaveLength(3)
    for (const connection of DASHBOARD_CONNECTIONS) {
      expect(wrapper.text()).toContain(connection.title)
    }
    const staticConnections = DASHBOARD_CONNECTIONS.filter((connection) => 'detail' in connection)
    expect(staticConnections.length).toBeGreaterThanOrEqual(2)
    for (const connection of staticConnections) {
      expect(wrapper.text()).toContain(connection.detail)
    }
    expect(wrapper.text()).toContain(DASHBOARD_CONNECTION_COPY.connectAccount)
    expect(wrapper.text()).toContain(WORKSPACE_COPY.idle)
    expect(wrapper.text()).not.toContain(WORKSPACE_COPY.clear)
    expect(wrapper.text()).toContain(DASHBOARD_COPY.noRecent)
  })

  it('refreshes the greeting and removes its clock on unmount', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date(2026, 8, 4, 11, 59, 59))
    const baselineTimers = vi.getTimerCount()
    const { wrapper } = mountDashboard()
    expect(vi.getTimerCount()).toBe(baselineTimers + 1)
    expect(wrapper.get('h1 + p').text()).toContain(DASHBOARD_COPY.morning)
    await vi.advanceTimersByTimeAsync(CLOCK_REFRESH_MS)
    expect(wrapper.get('h1 + p').text()).toContain(DASHBOARD_COPY.afternoon)
    wrapper.unmount()
    expect(vi.getTimerCount()).toBe(baselineTimers)
  })

  it('filters all saved paths and resumes an active repository even when it is not first', async () => {
    const { wrapper, recent, repository, shell } = mountDashboard()
    recent.recordRepository('/work/active', 1)
    recent.recordRepository('/work/other', 2)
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

  it('shows and hides the toolbar card as a repository opens and closes', async () => {
    const { wrapper, repository } = mountDashboard()
    repository.$patch({ repoPath: '/work/repo' })
    await wrapper.vm.$nextTick()
    expect(wrapper.find('[data-ui="workspace.toolbar"]').exists()).toBe(true)
    repository.$patch({ repoPath: null })
    await wrapper.vm.$nextTick()
    expect(wrapper.find('[data-ui="workspace.toolbar"]').exists()).toBe(false)
  })

  it('does not show a stale clean badge on the current repository after a refresh failure', async () => {
    const { wrapper, recent, repository } = mountDashboard()
    recent.recordRepository('/work/repo', 1)
    repository.$patch({ repoPath: '/work/repo', loadState: 'ready', status: { head: 'main', headSha: null, detached: false, entries: [] }, stagingError: { code: 'ipc', message: 'Refresh unavailable' } })
    await wrapper.vm.$nextTick()
    const card = wrapper.getComponent(GcRepoCard)
    expect(card.text()).toContain(WORKSPACE_COPY.unavailable)
    expect(card.text()).not.toContain('clean')
  })
})
