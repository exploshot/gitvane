import { acceptHMRUpdate, defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'

import { dashboardRepositorySummary, isDashboardBranches, isDashboardRepositoryStatus } from '@/composables/dashboardRepositorySummary'
import type { DashboardRepositorySnapshot } from '@/composables/dashboardRepositorySummary'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { fetchBranches, fetchRepositoryStatus } from '@/composables/useRepository'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { isRecord } from '@/composables/validation'
import { DASHBOARD_SUMMARY_CONCURRENCY, WORKSPACE_COPY } from '@/constants/dashboard'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { RepositoryGrantList } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

function unavailable(message: string, detail: string | null = null): DashboardRepositorySnapshot {
  return { phase: 'unavailable', status: null, branches: null, checkedAt: null, message, detail }
}

function activeGrantPaths(value: RepositoryGrantList): Set<string> | null {
  if (!isRecord(value) || !Number.isSafeInteger(value.unreadableCount) || value.unreadableCount < 0
    || !Array.isArray(value.grants) || !value.grants.every((grant: unknown) => isRecord(grant)
    && typeof grant.canonicalPath === 'string' && typeof grant.active === 'boolean')) return null
  return new Set(value.grants.filter((grant) => grant.active).map((grant) => grant.canonicalPath))
}

export const useDashboardRepositoriesStore = defineStore('dashboardRepositories', () => {
  const repository = useRepositoryStore()
  const workspace = useWorkspaceStore()
  const recent = useRecentRepositories()
  const connections = useRemoteConnectionsStore()
  const snapshots = ref<Record<string, DashboardRepositorySnapshot>>({})
  const refreshing = ref(false)
  const active = ref(false)
  const statusIssueRequest = ref(0)
  let epoch = 0
  let pending: Promise<void> | null = null
  let refreshRequested = false

  function openState(path: string) {
    const tab = workspace.repositoryTabFor(path)
    if (tab === null) return null
    const state = repository.resolveTab(tab.id)?.state
    return state !== undefined && state.repoPath === path ? state : null
  }

  function snapshotFor(path: string): DashboardRepositorySnapshot {
    const state = openState(path)
    if (state === null) {
      const snapshot = snapshots.value[path]
      if (snapshot === undefined) return unavailable(isRemoteRepository(path) ? WORKSPACE_COPY.remoteClosed : WORKSPACE_COPY.notChecked)
      if (snapshot.phase === 'loading' && !refreshing.value) return snapshot.status === null ? unavailable(WORKSPACE_COPY.notChecked)
        : { ...snapshot, phase: 'stale', message: WORKSPACE_COPY.snapshot }
      return snapshot
    }
    const status = isDashboardRepositoryStatus(state.status) ? state.status : null
    const branches = state.branchLoadError === null && isDashboardBranches(state.branches) ? state.branches : null
    const failure = state.error ?? state.stagingError ?? state.refreshError
    const remoteHealth = isRemoteRepository(path) ? connections.recordFor(path)?.health.status : 'connected'
    if (state.loadState === 'loading' || state.refreshState === 'loading') return { phase: 'loading', status, branches, checkedAt: null, message: WORKSPACE_COPY.checking, detail: null }
    if (failure !== null || remoteHealth !== 'connected') {
      return { phase: status === null ? 'unavailable' : 'stale', status, branches, checkedAt: null,
        message: status === null ? WORKSPACE_COPY.unavailable : WORKSPACE_COPY.stale, detail: failure?.message ?? null }
    }
    if (state.loadState !== 'ready' || status === null) return unavailable(WORKSPACE_COPY.unavailable)
    return { phase: 'ready', status, branches, checkedAt: null,
      message: branches === null ? WORKSPACE_COPY.branchUnavailable : null, detail: state.branchLoadError?.message ?? null }
  }

  const rows = computed(() => recent.displayRepositories.map((entry) => {
    const snapshot = snapshotFor(entry.path)
    return { ...entry, ...snapshot, summary: dashboardRepositorySummary(snapshot), source: openState(entry.path) === null ? 'snapshot' : 'open' }
  }))
  const statusIssues = computed(() => rows.value.filter((row) => row.phase === 'stale' || row.phase === 'unavailable'))

  function showStatusIssues(): void {
    statusIssueRequest.value += 1
  }

  function fail(path: string, message: string, detail: string | null): void {
    const previous = snapshots.value[path]
    snapshots.value[path] = previous?.status === undefined || previous.status === null
      ? unavailable(message, detail)
      : { ...previous, phase: 'stale', message: WORKSPACE_COPY.stale, detail }
  }

  async function readSnapshot(path: string, generation: number): Promise<void> {
    const current = () => active.value && epoch === generation && openState(path) === null
      && recent.repositories.some((entry) => entry.path === path)
    if (!current()) return
    const previous = snapshots.value[path]
    snapshots.value[path] = { phase: 'loading', status: previous?.status ?? null, branches: previous?.branches ?? null,
      checkedAt: previous?.checkedAt ?? null, message: WORKSPACE_COPY.checking, detail: null }
    try {
      const status = await fetchRepositoryStatus(path)
      if (!current()) return
      if (status.status === 'error') {
        fail(path, WORKSPACE_COPY.unavailable, status.error.message)
        return
      }
      if (!isDashboardRepositoryStatus(status.data)) {
        fail(path, WORKSPACE_COPY.unavailable, WORKSPACE_COPY.invalidStatusResponse)
        return
      }
      const snapshot: DashboardRepositorySnapshot = { phase: 'ready', status: status.data, branches: null,
        checkedAt: Date.now(), message: WORKSPACE_COPY.branchUnavailable, detail: null }
      snapshots.value[path] = snapshot
      try {
        const branches = await fetchBranches(path)
        if (!current()) return
        if (branches.status === 'error') {
          snapshots.value[path] = { ...snapshot, detail: branches.error.message }
        } else if (!isDashboardBranches(branches.data)) {
          snapshots.value[path] = { ...snapshot, detail: WORKSPACE_COPY.invalidBranchesResponse }
        } else {
          snapshots.value[path] = { ...snapshot, branches: branches.data, message: null }
        }
      } catch (reason: unknown) {
        if (current()) snapshots.value[path] = { ...snapshot,
          detail: errorMessage(reason, typeof reason === 'string' ? reason : WORKSPACE_COPY.invalidBranchesResponse) }
      }
    } catch (reason: unknown) {
      if (current()) fail(path, WORKSPACE_COPY.unavailable,
        errorMessage(reason, typeof reason === 'string' ? reason : WORKSPACE_COPY.invalidStatusResponse))
    }
  }

  async function refreshBatch(generation: number): Promise<void> {
    const paths = [...new Set(recent.repositories.map((entry) => entry.path))]
      .filter((path) => openState(path) === null && !isRemoteRepository(path))
    if (paths.length === 0) return
    let grants: Set<string> | null = null
    let grantError: string | null = null
    let unreadableGrants = false
    try {
      const result = await commands.listRepositoryGrants()
      if (result.status === 'error') grantError = result.error.message
      else {
        grants = activeGrantPaths(result.data)
        if (grants === null) grantError = WORKSPACE_COPY.invalidGrantResponse
        else unreadableGrants = result.data.unreadableCount > 0
      }
    } catch (reason: unknown) {
      grantError = errorMessage(reason, WORKSPACE_COPY.accessUnavailable)
    }
    if (!active.value || epoch !== generation) return
    const queue: string[] = []
    for (const path of paths) {
      if (grants?.has(path)) queue.push(path)
      else fail(path, grants === null || unreadableGrants ? WORKSPACE_COPY.accessUnavailable : WORKSPACE_COPY.openToCheck, grantError)
    }
    async function worker(): Promise<void> {
      while (active.value && epoch === generation) {
        const path = queue.shift()
        if (path === undefined) return
        await readSnapshot(path, generation)
      }
    }
    await Promise.all(Array.from({ length: Math.min(DASHBOARD_SUMMARY_CONCURRENCY, queue.length) }, worker))
  }

  async function runRefreshes(): Promise<void> {
    refreshing.value = true
    try {
      while (active.value && refreshRequested) {
        refreshRequested = false
        await refreshBatch(++epoch)
      }
    } finally {
      refreshing.value = false
      pending = null
    }
  }

  function refresh(): Promise<void> {
    if (!active.value) return Promise.resolve()
    if (pending !== null) return pending
    refreshRequested = true
    pending = runRefreshes()
    return pending
  }

  function activate(): void {
    active.value = true
    refreshRequested = true
    if (pending === null) void refresh()
  }

  function deactivate(): void {
    active.value = false
    refreshRequested = false
    epoch += 1
    for (const [path, snapshot] of Object.entries(snapshots.value)) {
      if (snapshot.phase !== 'loading') continue
      snapshots.value[path] = snapshot.status === null ? unavailable(WORKSPACE_COPY.notChecked)
        : { ...snapshot, phase: 'stale', message: WORKSPACE_COPY.snapshot }
    }
  }

  watch(() => JSON.stringify(recent.repositories.map((entry) => entry.path)), () => {
    if (!active.value) return
    epoch += 1
    refreshRequested = true
    if (pending === null) void refresh()
  })

  return { snapshots, rows, statusIssues, statusIssueRequest, showStatusIssues, refreshing, active, activate, deactivate, refresh }
})

if (import.meta.hot) import.meta.hot.accept(acceptHMRUpdate(useDashboardRepositoriesStore, import.meta.hot))
