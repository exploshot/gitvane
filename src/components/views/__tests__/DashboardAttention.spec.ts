import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import GcAttentionQueue from '@/components/organisms/GcAttentionQueue.vue'
import { DASHBOARD_ATTENTION_COPY, WORKSPACE_COPY } from '@/constants/dashboard'
import { DASHBOARD_POLISH_COPY } from '@/constants/dashboardPolish'
import { RECENT_REPOSITORIES_KEY } from '@/constants/shell'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { useWorkspaceStore } from '@/stores/workspace'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import type { StatusEntry } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
beforeEach(() => localStorage.removeItem(RECENT_REPOSITORIES_KEY))

function attention(entries: StatusEntry[] = [], path = '/repo') {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  useWorkspaceStore(pinia).openRepositoryTab(path)
  useRecentRepositories(pinia).recordRepository(path, 1)
  repository.$patch({ repoPath: path, loadState: 'ready', status: { head: 'main', headSha: null, detached: false, entries } })
  const wrapper = mount(GcAttentionQueue, { global: { plugins: [pinia] } })
  return { wrapper, repository, shell: useShellStore(pinia), dashboard: useDashboardRepositoriesStore(pinia) }
}

const changed: StatusEntry = { path: 'file.rs', origPath: null, indexStatus: 'modified', worktreeStatus: 'modified' }
const conflict: StatusEntry = { path: 'conflict.rs', origPath: null, indexStatus: 'conflicted', worktreeStatus: 'conflicted' }

describe('Dashboard attention', () => {
  it('counts each changed file once and opens the working changes rather than the selected commit', async () => {
    const { wrapper, repository, shell } = attention([changed])
    repository.selectedSha = 'previous-commit'
    expect(wrapper.findAll('li')).toHaveLength(1)
    expect(wrapper.text()).toContain(WORKSPACE_COPY.changes(1))
    const item = wrapper.get('button')
    expect(item.element.tagName).toBe('BUTTON')
    expect(item.attributes('type')).toBe('button')
    expect(item.text().length).toBeGreaterThan(0)
    await item.trigger('click')
    await flushPromises()
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('graph')
    expect(repository.selectedSha).toBeNull()
  })

  it('prioritizes conflicts and routes directly to conflict resolution', async () => {
    const { wrapper, shell } = attention([changed, conflict])
    expect(wrapper.findAll('li')).toHaveLength(2)
    expect(wrapper.findAll('li')[0]!.text()).toContain(WORKSPACE_COPY.conflicts(1))
    await wrapper.findAll('button')[0]!.trigger('click')
    await flushPromises()
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('conflicts')
  })

  it('does not treat missing or malformed status as clean', async () => {
    const { wrapper, repository } = attention()
    repository.status = null
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).toContain(DASHBOARD_ATTENTION_COPY.unavailable)
    expect(wrapper.text()).not.toContain(DASHBOARD_POLISH_COPY.caughtUp)
    repository.status = { head: 'main', headSha: null, detached: false, entries: [null] as unknown as StatusEntry[] }
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).toContain(DASHBOARD_ATTENTION_COPY.unavailable)
    expect(wrapper.findAll('li')).toHaveLength(0)
  })

  it('shows a failed refresh instead of presenting a stale snapshot as clean', async () => {
    const { wrapper, repository, dashboard } = attention()
    repository.stagingError = { code: 'ipc', message: 'Status refresh failed' }
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).toContain(DASHBOARD_ATTENTION_COPY.incomplete(1))
    expect(dashboard.statusIssues).toHaveLength(1)
    expect(dashboard.statusIssues[0]!.detail).toBe('Status refresh failed')
    expect(wrapper.text()).not.toContain(DASHBOARD_POLISH_COPY.caughtUp)
  })

  it('uses loaded clean status without inventing cross-repository or provider state', () => {
    const { wrapper } = attention()
    expect(wrapper.text()).toContain(DASHBOARD_POLISH_COPY.caughtUp)
    expect(wrapper.findAll('li')).toHaveLength(0)
  })

  it('escapes bidi controls in the active repository name and path tooltip', async () => {
    const path = '/qa/\u202eevil'
    const { wrapper, repository } = attention([changed], path)
    await wrapper.vm.$nextTick()

    const heading = wrapper.get('p[title]')
    expect(heading.text()).toBe('\\u202Eevil')
    expect(heading.attributes('title')).toBe('/qa/\\u202Eevil')
    expect(heading.text()).not.toContain('\u202e')
    expect(heading.attributes('title')).not.toContain('\u202e')
    expect(repository.repoPath).toBe(path)
  })

  it('retains last-known attention with checking and stale status instead of claiming fresh results', async () => {
    const { wrapper, repository } = attention([conflict])
    expect(wrapper.findAll('li')).toHaveLength(1)
    repository.loadState = 'loading'
    await wrapper.vm.$nextTick()
    expect(wrapper.findAll('li')).toHaveLength(1)
    expect(wrapper.text()).toContain(DASHBOARD_ATTENTION_COPY.checking)
    expect(wrapper.text()).not.toContain('Last checked status')
    repository.$patch({ loadState: 'error', error: { code: 'repo', message: 'Disk unavailable' } })
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).toContain(DASHBOARD_ATTENTION_COPY.incomplete(1))
    expect(wrapper.text()).not.toContain('Last checked status')
    expect(wrapper.findAll('li')).toHaveLength(1)
  })

  it('makes a detached HEAD inspectable without changing the selected commit', async () => {
    const { wrapper, repository, shell } = attention()
    repository.status!.detached = true
    repository.selectedSha = 'detached-commit'
    await wrapper.vm.$nextTick()
    expect(wrapper.findAll('li')).toHaveLength(1)
    expect(wrapper.text()).toContain(WORKSPACE_COPY.detached)
    await wrapper.get('button').trigger('click')
    await flushPromises()
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.activeView).toBe('repository')
    expect(repository.selectedSha).toBe('detached-commit')
  })
})
