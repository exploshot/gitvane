import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcAttentionQueue from '@/components/organisms/GcAttentionQueue.vue'
import { commitSha, makeBranch, parentSha } from '@/components/molecules/__tests__/repositoryFixtures'
import { DASHBOARD_ATTENTION_COPY, DASHBOARD_CARD_ROW_LIMIT, WORKSPACE_COPY } from '@/constants/dashboard'
import { DASHBOARD_POLISH_COPY } from '@/constants/dashboardPolish'
import { REPOSITORY_REFRESH, REPOSITORY_UNAVAILABLE_REASON_COPY, TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { currentRecentRepositoriesKey } from '@/constants/shell'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useWorkspaceStore } from '@/stores/workspace'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { commands } from '@/types/generated/bindings'
import type { RepositoryGrantList } from '@/types/generated/bindings'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import type { StatusEntry } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
beforeEach(() => {
  localStorage.removeItem(currentRecentRepositoriesKey()!)
  vi.spyOn(commands, 'loadRecentRepositories').mockResolvedValue({ status: 'ok', data: [] })
  vi.spyOn(commands, 'replaceRecentRepositories').mockResolvedValue({ status: 'ok', data: null })
  vi.spyOn(commands, 'listRepositoryGrants').mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
})
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

const DASHBOARD_ATTENTION_JOB = { queryKey: 'dashboard-attention', sequence: 1 }

function createActivePinia() {
  const pinia = createPinia()
  setActivePinia(pinia)
  return pinia
}

function attention(entries: StatusEntry[] = [], path = '/repo') {
  const pinia = createActivePinia()
  const repository = useRepositoryStore(pinia)
  useWorkspaceStore(pinia).openRepositoryTab(path)
  useRecentRepositories(pinia).recordRepository(path, 1)
  repository.$patch({ repoPath: path, loadState: 'ready', status: { head: 'main', headSha: null, detached: false, entries } })
  vi.spyOn(commands, 'getRepositoryStatus').mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: null, detached: false, entries } })
  vi.spyOn(commands, 'listBranches').mockResolvedValue({ status: 'ok', data: [makeBranch('main', commitSha)] })
  vi.spyOn(repository, 'refreshRepository').mockImplementation(async () => {
    const [status, branches] = await Promise.all([commands.getRepositoryStatus(path, DASHBOARD_ATTENTION_JOB), commands.listBranches(path)])
    if (status.status === 'error' || branches.status === 'error') {
      repository.refreshError = status.status === 'error' ? status.error : branches.status === 'error' ? branches.error : null
      if (repository.refreshError !== null) useMessagesStore(pinia).add({ key: `refresh:${path}`,
        severity: 'error', source: DASHBOARD_ATTENTION_COPY.refreshFailed, text: repository.refreshError.message })
      return false
    }
    repository.status = status.data
    repository.branches = branches.data
    repository.stagingError = null
    repository.branchesLoaded = true
    return true
  })
  const wrapper = mount(GcAttentionQueue, { global: { plugins: [pinia] } })
  return { wrapper, repository, shell: useShellStore(pinia), dashboard: useDashboardRepositoriesStore(pinia), toasts: useToastStore(pinia) }
}

const changed: StatusEntry = { path: 'file.rs', origPath: null, indexStatus: 'modified', worktreeStatus: 'modified' }
const conflict: StatusEntry = { path: 'conflict.rs', origPath: null, indexStatus: 'conflicted', worktreeStatus: 'conflicted' }

describe('Dashboard attention', () => {
  it.each(['grant', 'probe'] as const)('waits beyond the short retry window for a busy %s read', async stage => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const path = '/busy/repository'
    const pinia = createActivePinia()
    const recent = useRecentRepositories(pinia)
    recent.recordRepository(path, 1)
    await recent.flush()
    const busy = { status: 'error' as const, error: { code: 'scheduler_saturated' as const, message: 'Workers busy' } }
    const grants = { status: 'ok' as const, data: { grants: [], unreadableCount: 0 } }
    const probe = vi.spyOn(commands, 'probeRepositoryPath')
    let attempts = 0
    const busyAttempts = TRANSIENT_READ_RETRY.attempts + 1
    if (stage === 'grant') {
      vi.mocked(commands.listRepositoryGrants).mockImplementation(async () => {
        attempts += 1
        return attempts <= busyAttempts ? busy : grants
      })
      probe.mockResolvedValue({ status: 'ok', data: true })
    } else {
      vi.mocked(commands.listRepositoryGrants).mockResolvedValue(grants)
      probe.mockImplementation(async () => {
        attempts += 1
        return attempts <= busyAttempts ? busy : { status: 'ok', data: true }
      })
    }
    const dashboard = useDashboardRepositoriesStore(pinia)
    dashboard.activate()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryMaxMs)
    await flushPromises()

    expect(attempts).toBe(busyAttempts + 1)
    expect(dashboard.rows).toHaveLength(1)
    expect(dashboard.rows[0]?.message).toBe(WORKSPACE_COPY.openToCheck)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it.each([
    ['status', 'repository_identity_changed'], ['status', 'repository_metadata_changed'],
    ['branches', 'repository_identity_changed'], ['branches', 'repository_metadata_changed'],
  ] as const)('keeps a %s %s race out of Messages until the dashboard row recovers', async (kind, code) => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const pinia = createActivePinia()
    useRecentRepositories(pinia).recordRepository('/repo', 1)
    vi.mocked(commands.listRepositoryGrants).mockResolvedValue({ status: 'ok', data: { grants: [
      { identity: 'repo', canonicalPath: '/repo', grantedAtUnixSeconds: 1,
        active: true, identityChanged: false },
    ], unreadableCount: 0 } })
    vi.spyOn(commands, 'probeRepositoryPath').mockResolvedValue({ status: 'ok', data: true })
    const status = { status: 'ok' as const, data: { head: 'main', headSha: null, detached: false, entries: [] } }
    const branches = { status: 'ok' as const, data: [makeBranch('main', commitSha)] }
    const changedRepository = { status: 'error' as const, error: { code, message: 'Repository changed.' } }
    const statusRead = vi.spyOn(commands, 'getRepositoryStatus').mockResolvedValue(status)
    const branchRead = vi.spyOn(commands, 'listBranches').mockResolvedValue(branches)
    if (kind === 'status') statusRead.mockResolvedValueOnce(changedRepository).mockResolvedValueOnce(changedRepository)
    else branchRead.mockResolvedValueOnce(changedRepository).mockResolvedValueOnce(changedRepository)
    const dashboard = useDashboardRepositoriesStore(pinia)
    dashboard.active = true

    const refresh = dashboard.refresh()
    await vi.advanceTimersByTimeAsync(0)
    expect(dashboard.snapshots['/repo']?.phase).toBe('loading')
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs
      * (1 + REPOSITORY_REFRESH.watchRetryMultiplier))
    await refresh

    expect(statusRead).toHaveBeenCalledTimes(kind === 'status' ? 3 : 1)
    expect(branchRead).toHaveBeenCalledTimes(kind === 'branches' ? 3 : 1)
    expect(dashboard.snapshots['/repo']?.phase).toBe('ready')
    expect(dashboard.snapshots['/repo']?.branches).toEqual(branches.data)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it.each(['status', 'branches'] as const)('keeps a busy %s read pending beyond the old retry bound', async kind => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const pinia = createActivePinia()
    useRecentRepositories(pinia).recordRepository('/repo', 1)
    vi.mocked(commands.listRepositoryGrants).mockResolvedValue({ status: 'ok', data: { grants: [
      { identity: 'repo', canonicalPath: '/repo', grantedAtUnixSeconds: 1,
        active: true, identityChanged: false },
    ], unreadableCount: 0 } })
    vi.spyOn(commands, 'probeRepositoryPath').mockResolvedValue({ status: 'ok', data: true })
    const status = { status: 'ok' as const, data: { head: 'main', headSha: null, detached: false, entries: [] } }
    const branches = { status: 'ok' as const, data: [makeBranch('main', commitSha)] }
    const busy = { status: 'error' as const, error: { code: 'scheduler_saturated' as const, message: 'Workers busy' } }
    const statusRead = vi.spyOn(commands, 'getRepositoryStatus').mockResolvedValue(status)
    const branchRead = vi.spyOn(commands, 'listBranches').mockResolvedValue(branches)
    const busyResponses = TRANSIENT_READ_RETRY.attempts + 1
    for (let index = 0; index < busyResponses; index += 1) {
      if (kind === 'status') statusRead.mockResolvedValueOnce(busy)
      else branchRead.mockResolvedValueOnce(busy)
    }
    const dashboard = useDashboardRepositoriesStore(pinia)
    dashboard.active = true

    const refresh = dashboard.refresh()
    await vi.advanceTimersByTimeAsync(0)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs
        * REPOSITORY_REFRESH.watchRetryMultiplier ** Math.min(attempt - 1, TRANSIENT_READ_RETRY.attempts - 1))
      expect(useMessagesStore(pinia).items).toHaveLength(0)
    }
    await refresh

    expect(statusRead).toHaveBeenCalledTimes(kind === 'status' ? busyResponses + 1 : 1)
    expect(branchRead).toHaveBeenCalledTimes(kind === 'branches' ? busyResponses + 1 : 1)
    expect(dashboard.snapshots['/repo']?.phase).toBe('ready')
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it('caps each group and shows the total count before expanding it', async () => {
    const pinia = createActivePinia()
    const dashboard = useDashboardRepositoriesStore(pinia)
    const paths = Array.from({ length: DASHBOARD_CARD_ROW_LIMIT + 2 }, (_, index) => `/attention-${index}`)
    expect(paths.length).toBeGreaterThan(DASHBOARD_CARD_ROW_LIMIT)
    for (const path of paths) {
      useRecentRepositories(pinia).recordRepository(path, 1)
      dashboard.snapshots[path] = { phase: 'ready', status: { head: 'main', headSha: null, detached: false, entries: [changed] },
        branches: null, checkedAt: 1, message: null, detail: null }
    }
    const wrapper = mount(GcAttentionQueue, { global: { plugins: [pinia] } })
    const group = wrapper.get('.attention-group')
    const rows = group.findAll('li')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(DASHBOARD_CARD_ROW_LIMIT)
    const showAll = group.get('button.mt-gc-10')
    expect(showAll.text()).toBe(DASHBOARD_ATTENTION_COPY.showAll(paths.length))
    await showAll.trigger('click')
    expect(group.findAll('li')).toHaveLength(paths.length)
    expect(group.find('button.mt-gc-10').exists()).toBe(false)
  })

  it('separates the repository status link from the incomplete count', () => {
    const pinia = createActivePinia()
    for (const path of ['/first', '/second']) {
      useRecentRepositories(pinia).recordRepository(path, 1)
      useDashboardRepositoriesStore(pinia).snapshots[path] = { phase: 'unavailable', status: null,
        branches: null, checkedAt: null, message: WORKSPACE_COPY.unavailable, detail: null }
    }
    const wrapper = mount(GcAttentionQueue, { global: { plugins: [pinia] } })
    expect(wrapper.text()).toContain(DASHBOARD_ATTENTION_COPY.incomplete(2))
    expect(wrapper.get('button.ml-gc-4').text()).toBe(DASHBOARD_ATTENTION_COPY.showIncomplete)
  })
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
    expect(wrapper.findAll('li')).toHaveLength(1)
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
    expect(dashboard.rows[0]?.phase).toBe('stale')
    expect(dashboard.statusIssues).toHaveLength(0)
    expect(dashboard.rows[0]?.detail).toBe('Status refresh failed')
    expect(wrapper.text()).not.toContain(DASHBOARD_ATTENTION_COPY.showIncomplete)
    expect(wrapper.text()).not.toContain(DASHBOARD_POLISH_COPY.caughtUp)
  })

  it('flags a deleted recent path even when it has no active repository grant', async () => {
    const path = '/deleted/repository'
    const pinia = createActivePinia()
    useRecentRepositories(pinia).recordRepository(path, 1)
    const dashboard = useDashboardRepositoriesStore(pinia)
    vi.spyOn(commands, 'listRepositoryGrants').mockResolvedValue({ status: 'ok', data: {
      grants: [], unreadableCount: 0,
    } as RepositoryGrantList })
    const probe = vi.spyOn(commands, 'probeRepositoryPath').mockResolvedValue({ status: 'ok', data: false })

    dashboard.activate()
    await dashboard.refresh()

    expect(probe).toHaveBeenCalledWith(path)
    expect(dashboard.rows[0]?.message).toBe(WORKSPACE_COPY.missingPath)
    expect(dashboard.statusIssues.map(row => row.path)).toEqual([path])
    expect(useMessagesStore(pinia).items.filter(item => item.key === `repository-status:${path}`)).toHaveLength(0)
    await dashboard.refresh()
    expect(useMessagesStore(pinia).items.filter(item => item.key === `repository-status:${path}`)).toHaveLength(0)
  })

  it('keeps failures for repository paths that prefix each other', async () => {
    const longer = '/repo-2'
    const shorter = '/repo'
    const pinia = createActivePinia()
    const recent = useRecentRepositories(pinia)
    recent.recordRepository(longer, 1)
    vi.mocked(commands.listRepositoryGrants).mockResolvedValue({ status: 'error', error: {
      code: 'ipc', message: 'Grant lookup failed',
    } })
    vi.spyOn(commands, 'probeRepositoryPath').mockResolvedValue({ status: 'ok', data: true })
    const dashboard = useDashboardRepositoriesStore(pinia)
    dashboard.activate()
    await dashboard.refresh()
    expect(useMessagesStore(pinia).items.filter(item => item.key === `repository-status:${longer}`)).toHaveLength(1)

    recent.recordRepository(shorter, 2)
    await dashboard.refresh()
    const failures = useMessagesStore(pinia).items.filter(item => item.key.startsWith('repository-status:'))
    expect(failures).toHaveLength(2)
    expect(failures.map(item => item.key).sort()).toEqual([
      `repository-status:${shorter}`, `repository-status:${longer}`,
    ].sort())
  })

  it.each(['status-result', 'status-rejection', 'branches-result', 'branches-rejection'] as const)(
    'keeps a recent path lost after the probe in its row for %s', async stage => {
      const path = '/deleted/after-probe'
      const pinia = createActivePinia()
      useRecentRepositories(pinia).recordRepository(path, 1)
      vi.mocked(commands.listRepositoryGrants).mockResolvedValue({ status: 'ok', data: { grants: [
        { identity: 'repo', canonicalPath: path, grantedAtUnixSeconds: 1,
          active: true, identityChanged: false },
      ], unreadableCount: 0 } })
      vi.spyOn(commands, 'probeRepositoryPath').mockResolvedValue({ status: 'ok', data: true })
      const gone = { code: 'repository_path_unavailable' as const, message: 'Repository folder disappeared' }
      const status = vi.spyOn(commands, 'getRepositoryStatus').mockResolvedValue({ status: 'ok', data: {
        head: 'main', headSha: null, detached: false, entries: [],
      } })
      const branches = vi.spyOn(commands, 'listBranches').mockResolvedValue({ status: 'ok', data: [makeBranch('main', commitSha)] })
      if (stage === 'status-result') status.mockResolvedValue({ status: 'error', error: gone })
      if (stage === 'status-rejection') status.mockRejectedValue(gone)
      if (stage === 'branches-result') branches.mockResolvedValue({ status: 'error', error: gone })
      if (stage === 'branches-rejection') branches.mockRejectedValue(gone)
      const dashboard = useDashboardRepositoriesStore(pinia)
      dashboard.activate()
      await dashboard.refresh()

      expect(dashboard.rows).toHaveLength(1)
      expect(dashboard.rows[0]?.phase).toBe('unavailable')
      expect(dashboard.rows[0]?.message).toBe(WORKSPACE_COPY.missingPath)
      expect(dashboard.statusIssues.map(row => row.path)).toEqual([path])
      expect(useMessagesStore(pinia).items).toHaveLength(0)
    })

  it.each(['status', 'branches'] as const)('marks a path vanished during a %s read unavailable without a Message', async stage => {
    const path = '/deleted/during-read'
    const pinia = createActivePinia()
    useRecentRepositories(pinia).recordRepository(path, 1)
    vi.mocked(commands.listRepositoryGrants).mockResolvedValue({ status: 'ok', data: { grants: [
      { identity: 'repo', canonicalPath: path, grantedAtUnixSeconds: 1, active: true, identityChanged: false },
    ], unreadableCount: 0 } })
    const probe = vi.spyOn(commands, 'probeRepositoryPath')
      .mockResolvedValueOnce({ status: 'ok', data: true })
      .mockResolvedValue({ status: 'ok', data: false })
    const failed = { status: 'error' as const, error: { code: 'git' as const, message: 'No such directory' } }
    vi.spyOn(commands, 'getRepositoryStatus').mockResolvedValue(stage === 'status' ? failed : {
      status: 'ok', data: { head: 'main', headSha: null, detached: false, entries: [] },
    })
    vi.spyOn(commands, 'listBranches').mockResolvedValue(stage === 'branches' ? failed : {
      status: 'ok', data: [makeBranch('main', commitSha)],
    })
    const dashboard = useDashboardRepositoriesStore(pinia)
    dashboard.activate()
    await flushPromises()
    expect(probe).toHaveBeenCalledTimes(2)
    expect(dashboard.rows).toHaveLength(1)
    expect(dashboard.rows[0]?.phase).toBe('unavailable')
    expect(dashboard.rows[0]?.message).toBe(WORKSPACE_COPY.missingPath)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it('keeps a changed repository identity distinct after refresh', async () => {
    const path = '/replaced/repository'
    const pinia = createActivePinia()
    const recent = useRecentRepositories(pinia)
    recent.recordRepository(path, 1)
    const entry = recent.repositories[0]
    expect(entry).toBeDefined()
    if (entry === undefined) return
    entry.availability = 'identityChanged'
    const dashboard = useDashboardRepositoriesStore(pinia)
    vi.spyOn(commands, 'listRepositoryGrants').mockResolvedValue({ status: 'ok', data: {
      grants: [], unreadableCount: 0,
    } as RepositoryGrantList })
    vi.spyOn(commands, 'probeRepositoryPath').mockResolvedValue({ status: 'ok', data: true })

    dashboard.activate()
    await dashboard.refresh()
    expect(dashboard.rows).toHaveLength(1)
    expect(dashboard.rows[0]?.message).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.identityChanged)
  })

  it('labels an existing path without a grant as access needed', async () => {
    const path = '/existing/ungranted'
    const pinia = createActivePinia()
    useRecentRepositories(pinia).recordRepository(path, 1)
    const dashboard = useDashboardRepositoriesStore(pinia)
    vi.spyOn(commands, 'listRepositoryGrants').mockResolvedValue({ status: 'ok', data: {
      grants: [], unreadableCount: 0,
    } as RepositoryGrantList })
    vi.spyOn(commands, 'probeRepositoryPath').mockResolvedValue({ status: 'ok', data: true })

    dashboard.activate()
    await dashboard.refresh()

    expect(dashboard.rows).toHaveLength(1)
    expect(dashboard.rows[0]?.message).toBe(WORKSPACE_COPY.openToCheck)
  })

  it('does not restore a snapshot when the recent repository is removed during its probe', async () => {
    const path = '/removed/during-probe'
    const pinia = createActivePinia()
    const recent = useRecentRepositories(pinia)
    recent.recordRepository(path, 1)
    const dashboard = useDashboardRepositoriesStore(pinia)
    vi.spyOn(commands, 'listRepositoryGrants').mockResolvedValue({ status: 'ok', data: {
      grants: [], unreadableCount: 0,
    } as RepositoryGrantList })
    const pendingProbe: { finish: (result: Awaited<ReturnType<typeof commands.probeRepositoryPath>>) => void } = {
      finish: () => undefined,
    }
    const probe = vi.spyOn(commands, 'probeRepositoryPath').mockImplementation(() => new Promise(resolve => {
      pendingProbe.finish = resolve
    }))

    dashboard.activate()
    await flushPromises()
    expect(probe).toHaveBeenCalledWith(path)
    recent.removeRepository(path)
    await nextTick()
    pendingProbe.finish({ status: 'ok', data: false })
    await dashboard.refresh()

    expect(recent.repositories[0]).toBeUndefined()
    expect(dashboard.snapshots[path]).toBeUndefined()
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

  it('wraps long repository names without truncating them', async () => {
    const repositoryName = 'a-repository-with-a-very-long-name-that-needs-multiple-lines'
    const { wrapper } = attention([changed], `/team/${repositoryName}`)
    await wrapper.vm.$nextTick()
    const rows = wrapper.findAll('.attention-item')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(1)
    const name = rows[0]!.get('p[title]')
    expect(name.text()).toBe(repositoryName)
    expect(name.classes()).toContain('break-words')
    expect(name.classes()).not.toContain('truncate')
  })

  it('refreshes a stale status before navigating to the repository', async () => {
    const { wrapper, repository, dashboard, shell } = attention([conflict])
    expect(wrapper.findAll('li')).toHaveLength(1)
    repository.loadState = 'loading'
    await wrapper.vm.$nextTick()
    expect(wrapper.findAll('li')).toHaveLength(1)
    expect(wrapper.text()).not.toContain(DASHBOARD_ATTENTION_COPY.checking)
    expect(wrapper.get('li button').attributes('disabled')).toBeDefined()
    expect(wrapper.text()).toContain(WORKSPACE_COPY.stale)
    expect(wrapper.text()).not.toContain('Last checked status')
    repository.$patch({ loadState: 'ready', stagingError: { code: 'repo', message: 'Disk unavailable' } })
    await wrapper.vm.$nextTick()
    await flushPromises()
    expect(wrapper.text()).not.toContain(DASHBOARD_ATTENTION_COPY.incomplete(1))
    expect(wrapper.text()).toContain(`${WORKSPACE_COPY.stale}${DASHBOARD_ATTENTION_COPY.staleAction}`)
    expect(wrapper.text()).not.toContain('Last checked status')
    expect(wrapper.findAll('li')).toHaveLength(1)
    expect(wrapper.get('li button').text()).toBe(DASHBOARD_ATTENTION_COPY.staleAction)
    const order: string[] = []
    vi.mocked(commands.getRepositoryStatus).mockImplementation(async () => {
      order.push('status')
      return { status: 'ok', data: { head: 'main', headSha: null, detached: false, entries: [] } }
    })
    vi.spyOn(shell, 'navigate').mockImplementation((destination) => {
      order.push('navigate')
      shell.$patch({ activeView: destination.view, repositorySurface: destination.surface })
    })
    await wrapper.get('li button').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(order.indexOf('status')).toBeLessThan(order.indexOf('navigate'))
    expect(repository.status?.entries).toEqual([])
    expect(dashboard.rows[0]?.status?.entries).toEqual([])
    expect(repository.stagingError).toBeNull()
    expect(shell.repositorySurface).toBe('graph')
  })

  it('refreshes branches changed outside GitVane before opening a ready repository', async () => {
    const { wrapper, repository, shell } = attention([changed])
    repository.branches = [makeBranch('main', commitSha)]
    vi.mocked(commands.listBranches).mockResolvedValue({ status: 'ok', data: [makeBranch('feature', parentSha)] })

    await wrapper.get('li button').trigger('click')
    await flushPromises()

    expect(repository.refreshRepository).toHaveBeenCalledTimes(1)
    expect(commands.listBranches).toHaveBeenCalledWith('/repo')
    expect(repository.branches.map(branch => branch.name)).toEqual(['feature'])
    expect(shell.activeView).toBe('repository')
  })

  it('does not replace navigation made while repository refresh is pending', async () => {
    const { wrapper, repository, shell } = attention([changed])
    repository.branchesLoaded = true
    repository.branches = [makeBranch('main', commitSha)]
    let finishRefresh: ((value: boolean) => void) | undefined
    vi.spyOn(repository, 'refreshRepository').mockImplementation(() => new Promise(resolve => { finishRefresh = resolve }))

    await wrapper.get('li button').trigger('click')
    await flushPromises()
    expect(finishRefresh).toBeDefined()
    shell.navigate({ view: 'settings', surface: 'graph' })
    shell.navigate({ view: 'home', surface: 'graph' })
    finishRefresh?.(true)
    await flushPromises()

    expect(shell.activeView).toBe('home')
  })

  it('shows the branch error and stays on Dashboard when View branches has no branches', async () => {
    const path = '/unopened-branches'
    const pinia = createActivePinia()
    useRecentRepositories(pinia).recordRepository(path, 1)
    useDashboardRepositoriesStore(pinia).snapshots[path] = { phase: 'ready',
      status: { head: null, headSha: commitSha, detached: true, entries: [] },
      branches: null, checkedAt: 1, message: null, detail: null }
    const repository = useRepositoryStore(pinia)
    vi.spyOn(repository, 'loadRepository').mockImplementation(async () => {
      repository.$patch({ repoPath: path, loadState: 'ready', status: { head: null, headSha: commitSha, detached: true, entries: [] },
        branchLoadError: { code: 'ipc', message: 'Branches unreadable' } })
      useMessagesStore(pinia).add({ key: `repository-load:${path}`, severity: 'error',
        source: DASHBOARD_ATTENTION_COPY.openFailed, text: 'Branches unreadable' })
      return { status: 'ready' }
    })
    vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
    const wrapper = mount(GcAttentionQueue, { global: { plugins: [pinia] } })
    const shell = useShellStore(pinia)
    const toasts = useToastStore(pinia)

    await wrapper.get('li button').trigger('click')
    await flushPromises()

    expect(repository.loadRepository).toHaveBeenCalledWith(path, expect.any(String))
    expect(shell.activeView).toBe('home')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === 'Branches unreadable')).toHaveLength(1)
    expect(toasts.items[0]?.message).toBe('Branches unreadable')
    expect(toasts.items[0]?.kind).toBe('error')
  })

  it('keeps the dashboard open and shows the status error when checking again fails', async () => {
    const { wrapper, repository, shell, toasts } = attention([conflict])
    repository.stagingError = { code: 'ipc', message: 'Disk unavailable' }
    await wrapper.vm.$nextTick()
    vi.mocked(commands.getRepositoryStatus).mockResolvedValue({
      status: 'error', error: { code: 'ipc', message: 'Disk unavailable' },
    })

    await wrapper.get('li button').trigger('click')
    await flushPromises()

    expect(shell.activeView).toBe('home')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === 'Disk unavailable')).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.kind).toBe('error')
    expect(toasts.items[0]?.message).toBe('Disk unavailable')
  })

  it('shows a toast and stays on the dashboard when checking changed files fails', async () => {
    const { wrapper, shell, toasts } = attention([changed])
    vi.mocked(commands.getRepositoryStatus).mockResolvedValue({
      status: 'error', error: { code: 'ipc', message: 'Status read failed' },
    })

    await wrapper.get('li button').trigger('click')
    await flushPromises()

    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(shell.activeView).toBe('home')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === 'Status read failed')).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.kind).toBe('error')
    expect(toasts.items[0]?.message).toBe('Status read failed')
  })

  it('stays on the dashboard when opening fails', async () => {
    const path = '/unopened'
    const pinia = createActivePinia()
    useRecentRepositories(pinia).recordRepository(path, 1)
    const dashboard = useDashboardRepositoriesStore(pinia)
    dashboard.snapshots[path] = { phase: 'ready', status: { head: 'main', headSha: null, detached: false, entries: [changed] },
      branches: null, checkedAt: 1, message: null, detail: null }
    const repository = useRepositoryStore(pinia)
    vi.spyOn(repository, 'loadRepository').mockImplementation(async () => {
      repository.$patch({ repoPath: path, loadState: 'error' })
      useMessagesStore(pinia).add({ key: `repository-load:${path}`, severity: 'error',
        source: DASHBOARD_ATTENTION_COPY.openFailed, text: DASHBOARD_ATTENTION_COPY.openFailed })
      return { status: 'unavailable', error: null }
    })
    vi.spyOn(commands, 'getRepositoryStatus').mockResolvedValue({
      status: 'ok', data: { head: 'main', headSha: null, detached: false, entries: [changed] },
    })
    const wrapper = mount(GcAttentionQueue, { global: { plugins: [pinia] } })
    const shell = useShellStore(pinia)
    const toasts = useToastStore(pinia)

    await wrapper.get('li button').trigger('click')
    await flushPromises()

    expect(repository.loadRepository).toHaveBeenCalledWith(path, expect.any(String))
    expect(shell.activeView).toBe('home')
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.kind).toBe('error')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === DASHBOARD_ATTENTION_COPY.openFailed)).toHaveLength(1)
  })

  it('shows the load status error even when repository loading reports ready', async () => {
    const path = '/unopened-status'
    const pinia = createActivePinia()
    useRecentRepositories(pinia).recordRepository(path, 1)
    const dashboard = useDashboardRepositoriesStore(pinia)
    dashboard.snapshots[path] = { phase: 'ready', status: { head: 'main', headSha: null, detached: false, entries: [changed] },
      branches: null, checkedAt: 1, message: null, detail: null }
    const repository = useRepositoryStore(pinia)
    vi.spyOn(repository, 'loadRepository').mockImplementation(async () => {
      repository.$patch({ repoPath: path, loadState: 'ready', stagingError: { code: 'ipc', message: 'Working tree unreadable' } })
      useMessagesStore(pinia).add({ key: `repository-load:${path}`, severity: 'error',
        source: DASHBOARD_ATTENTION_COPY.openFailed, text: 'Working tree unreadable' })
      return { status: 'ready' }
    })
    vi.spyOn(repository, 'refreshRepository').mockResolvedValue(false)
    vi.spyOn(commands, 'getRepositoryStatus').mockResolvedValue({
      status: 'ok', data: { head: 'main', headSha: null, detached: false, entries: [changed] },
    })
    const wrapper = mount(GcAttentionQueue, { global: { plugins: [pinia] } })
    const shell = useShellStore(pinia)
    const toasts = useToastStore(pinia)

    await wrapper.get('li button').trigger('click')
    await flushPromises()

    expect(shell.activeView).toBe('home')
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.message).toBe('Working tree unreadable')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === 'Working tree unreadable')).toHaveLength(1)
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
