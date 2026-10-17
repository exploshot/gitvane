import { acceptHMRUpdate, defineStore } from 'pinia'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { computed, onScopeDispose, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'

import { dashboardRepositorySummary, isDashboardBranches, isDashboardRepositoryStatus } from '@/composables/dashboardRepositorySummary'
import type { DashboardRepositorySnapshot } from '@/composables/dashboardRepositorySummary'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { fetchBranches, fetchRepositoryStatus } from '@/composables/useRepository'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { isRecord } from '@/composables/validation'
import { DASHBOARD_ATTENTION_COPY, DASHBOARD_SUMMARY_CONCURRENCY, WORKSPACE_COPY } from '@/constants/dashboard'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES, REPOSITORY_UNAVAILABLE_REASON_COPY, TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import type { RepositoryGrantList } from '@/types/generated/bindings'
import { errorMessage, isTransientBusy } from '@/utils/ipcError'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { isSuperseded } from '@/utils/superseded'
import type { IpcError, Result } from '@/types/generated/bindings'

const FOCUS_REFRESH_TOAST_KEY = 'dashboard-focus-refresh'
const disposeInstances = new Set<() => void>()

function unavailable(message: string, detail: string | null = null): DashboardRepositorySnapshot {
  return { phase: 'unavailable', status: null, branches: null, checkedAt: null, message, detail }
}

async function retryRead<T>(read: () => Promise<Result<T, IpcError>>): Promise<Result<T, IpcError> | null> {
  for (let attempt = 0; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
    try {
      const result = await read()
      if (isSuperseded(result)) return null
      if (result.status !== 'error' || !isTransientBusy(result.error)
        || attempt + 1 === TRANSIENT_READ_RETRY.attempts) return result
    } catch (reason: unknown) {
      if (!isTransientBusy(reason) || attempt + 1 === TRANSIENT_READ_RETRY.attempts) throw reason
    }
    await new Promise(resolve => setTimeout(resolve, TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** attempt))
  }
  return null
}

function activeGrantPaths(value: RepositoryGrantList): Set<string> | null {
  if (!isRecord(value) || !Number.isSafeInteger(value.unreadableCount) || value.unreadableCount < 0
    || !Array.isArray(value.grants) || !value.grants.every((grant: unknown) => isRecord(grant)
    && typeof grant.canonicalPath === 'string' && typeof grant.active === 'boolean')) return null
  return new Set(value.grants.filter((grant) => grant.active).map((grant) => grant.canonicalPath))
}

export const useDashboardRepositoriesStore = defineStore('dashboardRepositories', () => {
  const readOwner = {}
  const repository = useRepositoryStore()
  const workspace = useWorkspaceStore()
  const recent = useRecentRepositories()
  const connections = useRemoteConnectionsStore()
  const toasts = useToastStore()
  const messages = useMessagesStore()
  function reportAttentionOpenFailure(path: string, message: string): void {
    messages.add({ key: `dashboard-attention:${path}`, severity: 'error',
      source: WORKSPACE_COPY.attention, text: message })
  }
  const snapshots = ref<Record<string, DashboardRepositorySnapshot>>({})
  const refreshing = ref(false)
  useBackgroundStatusTask({ kind: 'component-progress', active: () => refreshing.value,
    subject: () => DASHBOARD_ATTENTION_COPY.checking })
  const active = ref(false)
  const statusIssueRequest = ref(0)
  let epoch = 0
  let pending: Promise<void> | null = null
  let refreshRequested = false
  let disposed = false
  let stopNativeFocus: (() => void) | null = null

  function openState(path: string) {
    const tab = workspace.repositoryTabFor(path)
    if (tab === null) return null
    const state = repository.resolveTab(tab.id)?.state
    return state !== undefined && state.repoPath === path ? state : null
  }

  function snapshotFor(path: string): DashboardRepositorySnapshot {
    const state = openState(path)
    const activeIssue = state?.error ?? state?.stagingError ?? state?.refreshError ?? null
    if (activeIssue !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(activeIssue.code)) {
      return unavailable(WORKSPACE_COPY.unavailable, activeIssue.message)
    }
    const saved = recent.repositories.find((entry) => entry.path === path)
    if (saved?.availability !== undefined && saved.availability !== 'available') {
      return unavailable(REPOSITORY_UNAVAILABLE_REASON_COPY[saved.availability])
    }
    if (activeIssue !== null && state !== null && isDashboardRepositoryStatus(state.status)) {
      return { phase: 'stale', status: state.status,
        branches: state.branchLoadError === null && isDashboardBranches(state.branches) ? state.branches : null,
        checkedAt: null, message: WORKSPACE_COPY.stale, detail: activeIssue.message }
    }
    const snapshot = snapshots.value[path]
    if (!isRemoteRepository(path) && snapshot !== undefined
      && !(snapshot.status === null && snapshot.message === WORKSPACE_COPY.notChecked
        && state !== null && isDashboardRepositoryStatus(state.status))) {
      if (snapshot.phase === 'loading' && !refreshing.value) return snapshot.status === null ? unavailable(WORKSPACE_COPY.notChecked)
        : { ...snapshot, phase: 'stale', message: WORKSPACE_COPY.snapshot }
      return snapshot
    }
    if (state === null) return unavailable(isRemoteRepository(path) ? WORKSPACE_COPY.remoteClosed : WORKSPACE_COPY.notChecked)
    const status = isDashboardRepositoryStatus(state.status) ? state.status : null
    const branches = state.branchLoadError === null && isDashboardBranches(state.branches) ? state.branches : null
    const issue = state.error ?? state.stagingError ?? state.refreshError
    const remoteHealth = isRemoteRepository(path) ? connections.recordFor(path)?.health.status : 'connected'
    if (state.loadState === 'loading' || state.refreshState === 'loading' && status === null) return { phase: 'loading', status, branches, checkedAt: null, message: WORKSPACE_COPY.checking, detail: null }
    if (issue !== null || remoteHealth !== 'connected') {
      return { phase: status === null ? 'unavailable' : 'stale', status, branches, checkedAt: null,
        message: status === null ? WORKSPACE_COPY.unavailable : WORKSPACE_COPY.stale, detail: issue?.message ?? null }
    }
    if (state.loadState !== 'ready' || status === null) return unavailable(WORKSPACE_COPY.unavailable)
    return { phase: 'ready', status, branches, checkedAt: null,
      message: branches === null ? WORKSPACE_COPY.branchUnavailable : null, detail: state.branchLoadError?.message ?? null }
  }

  const rows = computed(() => recent.displayRepositories.map((entry) => {
    const snapshot = snapshotFor(entry.path)
    const source = snapshots.value[entry.path] !== undefined || openState(entry.path) === null ? 'snapshot' : 'open'
    return { ...entry, ...snapshot, summary: dashboardRepositorySummary(snapshot), source }
  }))
  const statusIssues = computed(() => rows.value.filter((row) => row.phase === 'unavailable'))
  function showStatusIssues(): void {
    statusIssueRequest.value += 1
  }

  function publishDashboardFailure(path: string, message: string, detail: string | null): void {
    const previous = snapshots.value[path]
    snapshots.value[path] = previous?.status === undefined || previous.status === null
      ? unavailable(message, detail)
      : { ...previous, phase: 'stale', message: WORKSPACE_COPY.stale, detail }
    if (messages.items.some(item => (item.failure?.repository === path || item.key.includes(path))
      && (item.text === message || detail !== null && item.text === detail))) return
    messages.add({ key: `repository-status:${path}`, severity: 'error',
      source: WORKSPACE_COPY.identityChangedSource, text: message, detail: detail ?? path,
      action: { label: BACKGROUND_TASK_COPY.retry, disabled: () => disposed || !active.value
        || !recent.repositories.some(entry => entry.path === path), run: () => refresh() } })
  }

  async function readSnapshot(path: string, generation: number): Promise<void> {
    const current = () => !disposed && active.value && epoch === generation
      && recent.repositories.some((entry) => entry.path === path)
    if (!current()) return
    const previous = snapshots.value[path]
    snapshots.value[path] = { phase: 'loading', status: previous?.status ?? null, branches: previous?.branches ?? null,
      checkedAt: previous?.checkedAt ?? null, message: WORKSPACE_COPY.checking, detail: null }
    try {
      const status = await retryRead(() => fetchRepositoryStatus(path, null, readOwner))
      if (!current()) return
      if (status === null) {
        publishDashboardFailure(path, WORKSPACE_COPY.notChecked, null)
        return
      }
      if (status.status === 'error') {
        if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(status.error.code)) {
          publishDashboardFailure(path, WORKSPACE_COPY.unavailable, status.error.message)
          snapshots.value[path] = unavailable(WORKSPACE_COPY.unavailable, status.error.message)
        } else publishDashboardFailure(path, WORKSPACE_COPY.unavailable, status.error.message)
        return
      }
      if (!isDashboardRepositoryStatus(status.data)) {
        publishDashboardFailure(path, WORKSPACE_COPY.unavailable, WORKSPACE_COPY.invalidStatusResponse)
        return
      }
      const snapshot: DashboardRepositorySnapshot = { phase: 'ready', status: status.data, branches: null,
        checkedAt: Date.now(), message: WORKSPACE_COPY.branchUnavailable, detail: null }
      snapshots.value[path] = snapshot
      messages.dismissKey(`repository-status:${path}`)
      try {
        const branches = await retryRead(() => fetchBranches(path))
        if (!current()) return
        if (branches === null) return
        if (branches.status === 'error') {
          snapshots.value[path] = { ...snapshot, detail: branches.error.message }
          messages.add({ key: `repository-branches:${path}`, severity: 'error',
            source: WORKSPACE_COPY.identityChangedSource, text: branches.error.message,
            action: { label: BACKGROUND_TASK_COPY.retry, disabled: () => !current(), run: () => refresh() } })
        } else if (!isDashboardBranches(branches.data)) {
          snapshots.value[path] = { ...snapshot, detail: WORKSPACE_COPY.invalidBranchesResponse }
          messages.add({ key: `repository-branches:${path}`, severity: 'error',
            source: WORKSPACE_COPY.identityChangedSource, text: WORKSPACE_COPY.invalidBranchesResponse,
            action: { label: BACKGROUND_TASK_COPY.retry, disabled: () => !current(), run: () => refresh() } })
        } else {
          snapshots.value[path] = { ...snapshot, branches: branches.data, message: null }
          messages.dismissKey(`repository-branches:${path}`)
        }
      } catch (reason: unknown) {
        if (current()) {
          const detail = errorMessage(reason, typeof reason === 'string' ? reason : WORKSPACE_COPY.invalidBranchesResponse)
          snapshots.value[path] = { ...snapshot, detail }
          messages.add({ key: `repository-branches:${path}`, severity: 'error',
            source: WORKSPACE_COPY.identityChangedSource, text: detail,
            action: { label: BACKGROUND_TASK_COPY.retry, disabled: () => !current(), run: () => refresh() } })
        }
      }
    } catch (reason: unknown) {
      if (current()) publishDashboardFailure(path, WORKSPACE_COPY.unavailable,
        errorMessage(reason, typeof reason === 'string' ? reason : WORKSPACE_COPY.invalidStatusResponse))
    }
  }

  async function refreshBatch(generation: number): Promise<void> {
    const paths = [...new Set(recent.repositories.map((entry) => entry.path))]
      .filter((path) => !isRemoteRepository(path))
    if (paths.length === 0) return
    for (const path of paths) {
      snapshots.value[path] = { ...snapshotFor(path), phase: 'loading', message: WORKSPACE_COPY.checking, detail: null }
    }
    let grants: Set<string> | null = null
    let grantError: string | null = null
    let unreadableGrants = false
    try {
      const result = await retryRead(() => commands.listRepositoryGrants())
      if (result === null) grantError = WORKSPACE_COPY.invalidGrantResponse
      else if (result.status === 'error') grantError = result.error.message
      else {
        grants = activeGrantPaths(result.data)
        if (grants === null) grantError = WORKSPACE_COPY.invalidGrantResponse
        else unreadableGrants = result.data.unreadableCount > 0
      }
    } catch (reason: unknown) {
      grantError = errorMessage(reason, WORKSPACE_COPY.accessUnavailable)
    }
    if (disposed || !active.value || epoch !== generation) return
    const queue: string[] = []
    for (const path of paths) {
      let exists: boolean | null = null
      let probeError: string | null = null
      try {
        const probe = await retryRead(() => commands.probeRepositoryPath(path))
        if (probe === null) continue
        if (probe.status === 'ok') exists = probe.data
        else probeError = probe.error.message
      } catch (reason: unknown) {
        probeError = errorMessage(reason, WORKSPACE_COPY.accessUnavailable)
      }
      if (disposed || !active.value || epoch !== generation
        || !recent.repositories.some((entry) => entry.path === path)) continue
      if (exists === false) {
        publishDashboardFailure(path, WORKSPACE_COPY.missingPath, null)
        snapshots.value[path] = unavailable(WORKSPACE_COPY.missingPath)
        continue
      }
      if (exists === null) {
        publishDashboardFailure(path, WORKSPACE_COPY.accessUnavailable, probeError)
        continue
      }
      const saved = recent.repositories.find((entry) => entry.path === path)
      if (saved?.availability === 'identityChanged') {
        snapshots.value[path] = unavailable(REPOSITORY_UNAVAILABLE_REASON_COPY.identityChanged)
        continue
      }
      if (grants?.has(path)) queue.push(path)
      else if (openState(path) !== null) delete snapshots.value[path]
      else if (grants === null || unreadableGrants) publishDashboardFailure(path, WORKSPACE_COPY.accessUnavailable, grantError)
      else snapshots.value[path] = unavailable(WORKSPACE_COPY.openToCheck)
    }
    async function worker(): Promise<void> {
      while (!disposed && active.value && epoch === generation) {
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
      while (!disposed && active.value && refreshRequested) {
        refreshRequested = false
        await refreshBatch(++epoch)
      }
    } finally {
      if (!disposed) refreshing.value = false
      pending = null
    }
  }

  function refresh(): Promise<void> {
    if (disposed || !active.value) return Promise.resolve()
    refreshRequested = true
    if (pending !== null) return pending
    pending = runRefreshes()
    return pending
  }

  function activate(): void {
    if (disposed) return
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

  function wake(): void {
    if (!disposed && active.value && document.visibilityState === 'visible') void refresh()
  }

  window.addEventListener('focus', wake)
  document.addEventListener('visibilitychange', wake)
  if (isTauri()) {
    void getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused) wake()
    }).then(stop => {
      if (disposed) stop()
      else {
        stopNativeFocus = stop
        messages.dismissKey(FOCUS_REFRESH_TOAST_KEY)
        toasts.remove(FOCUS_REFRESH_TOAST_KEY)
      }
    }).catch((reason: unknown) => {
      if (disposed) return
      toasts.show({ key: FOCUS_REFRESH_TOAST_KEY, kind: 'warning', message: WORKSPACE_COPY.focusRefreshUnavailable,
        details: errorMessage(reason, WORKSPACE_COPY.focusRefreshUnavailable) })
    })
  }

  const stopOpenStates = watch(() => recent.repositories.filter((entry) => !isRemoteRepository(entry.path)).map((entry) => {
    const state = openState(entry.path)
    return { path: entry.path, status: state?.status, branches: state?.branches,
      error: state?.error, refreshError: state?.refreshError, stagingError: state?.stagingError }
  }), (next, previous) => {
    const changed = next.length !== previous.length || next.some((state, index) => {
      const before = previous[index]
      return before === undefined || state.path !== before.path || state.status !== before.status
        || state.branches !== before.branches || state.error !== before.error
        || state.refreshError !== before.refreshError || state.stagingError !== before.stagingError
    })
    if (changed && active.value) void refresh()
  })

  const stopRecentPaths = watch(() => JSON.stringify(recent.repositories.map((entry) => entry.path)), () => {
    const recentPaths = new Set(recent.repositories.map((entry) => entry.path))
    for (const path of Object.keys(snapshots.value)) {
      if (!recentPaths.has(path)) delete snapshots.value[path]
    }
    if (!active.value) return
    epoch += 1
    refreshRequested = true
    if (pending === null) void refresh()
  })

  function dispose(): void {
    if (disposed) return
    disposed = true
    refreshRequested = false
    refreshing.value = false
    epoch += 1
    stopNativeFocus?.()
    window.removeEventListener('focus', wake)
    document.removeEventListener('visibilitychange', wake)
    stopOpenStates()
    stopRecentPaths()
    disposeInstances.delete(dispose)
  }

  disposeInstances.add(dispose)
  onScopeDispose(dispose)

  return { snapshots, rows, statusIssues, statusIssueRequest, showStatusIssues, refreshing,
    active, activate, deactivate, refresh, reportAttentionOpenFailure }
})

if (import.meta.hot) {
  import.meta.hot.accept(acceptHMRUpdate(useDashboardRepositoriesStore, import.meta.hot))
  import.meta.hot.dispose(() => {
    for (const dispose of disposeInstances) dispose()
  })
}
