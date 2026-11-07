import { acceptHMRUpdate, defineStore } from 'pinia'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { computed, onScopeDispose, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'

import { dashboardRepositorySummary, isDashboardBranches, isDashboardRepositoryStatus } from '@/composables/dashboardRepositorySummary'
import type { DashboardRepositorySnapshot } from '@/composables/dashboardRepositorySummary'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { isOpaqueRemoteRepositoryUri, parseRemoteRecentRepositoryUri, remoteRecentRepositoryKey,
  remoteRecentRepositoryUri, remoteDisconnectMessageKey, REMOTE_DISCONNECT_COPY, REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { buildRemoteDeploymentTarget, REMOTE_CONSENT_COPY } from '@/constants/remoteDeploymentConsent'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import type { OpenRepositoryPathResult } from '@/composables/useRepositoryNavigation'
import { useOpenRepositoryStore } from '@/stores/openRepository'
import { retryAlways, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { fetchBranches, fetchRepositoryStatus } from '@/composables/useRepository'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { isRecord } from '@/composables/validation'
import { DASHBOARD_ATTENTION_COPY, DASHBOARD_SUMMARY_CONCURRENCY, WORKSPACE_COPY } from '@/constants/dashboard'
import { REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, REPOSITORY_GONE_ERROR_CODES, REPOSITORY_UNAVAILABLE_ERROR_CODES,
  REPOSITORY_REFRESH, REPOSITORY_UNAVAILABLE_REASON_COPY,
  TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { REPOSITORY_TAB_KIND } from '@/constants/workspace'
import { hasFailedBundleVerification, useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectDraft } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryTabState } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import type { RemoteDeploymentTarget, RepositoryGrantList } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import { isRetryableTransient } from '@/utils/transientErrors'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { isSuperseded } from '@/utils/superseded'
import type { IpcError, Result } from '@/types/generated/bindings'

const FOCUS_REFRESH_TOAST_KEY = 'dashboard-focus-refresh'
const disposeInstances = new Set<() => void>()
type ConsentFailureCode = 'consentMissing' | 'consentArtifactUnapproved'
type RemoteReopenBinding = { tabId: string; disconnectedEndpoint: string; repositoryState: RepositoryTabState }

function unavailable(message: string, detail: string | null = null): DashboardRepositorySnapshot {
  return { phase: 'unavailable', status: null, branches: null, checkedAt: null, message, detail }
}

function remoteClosed(): DashboardRepositorySnapshot {
  return { phase: 'remoteClosed', status: null, branches: null, checkedAt: null,
    message: null, detail: null }
}

async function retryDashboardRepositoryRead<T>(read: () => Promise<Result<T, IpcError>>,
  current: () => boolean): Promise<Result<T, IpcError> | null> {
  for (let attempt = 1; ; attempt += 1) {
    if (!current()) return null
    try {
      const result = await read()
      if (!current()) return null
      if (isSuperseded(result)) return null
      if (result.status !== 'error' || !isRetryableTransient(result.error)) return result
    } catch (reason: unknown) {
      if (!isRetryableTransient(reason)) throw reason
    }
    await new Promise(resolve => setTimeout(resolve, REPOSITORY_REFRESH.watchRetryInitialMs
      * REPOSITORY_REFRESH.watchRetryMultiplier ** Math.min(attempt - 1, TRANSIENT_READ_RETRY.attempts - 1)))
  }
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
  const backgroundTasks = useBackgroundTasksStore()
  const { openPath } = useRepositoryNavigation()
  const { openRepository } = useOpenRepositoryStore().createSession()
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
  const reopeningPaths = new Set<string>()
  const remoteConnectRequest = ref<{ path: string; label: string } | null>(null)
  const remoteConsentRequest = ref<{ target: RemoteDeploymentTarget; code: ConsentFailureCode } | null>(null)
  let remoteConsentResume: (() => Promise<void>) | null = null

  function requestRemoteConsent(draft: RemoteConnectDraft, code: ConsentFailureCode,
    resume: () => Promise<void>): void {
    remoteConsentResume = resume
    remoteConsentRequest.value = { target: buildRemoteDeploymentTarget(draft), code }
  }

  function declineRemoteConsent(): void {
    remoteConsentRequest.value = null
    remoteConsentResume = null
  }

  async function approveRemoteConsent(): Promise<void> {
    const resume = remoteConsentResume
    remoteConsentRequest.value = null
    remoteConsentResume = null
    if (resume !== null) await resume()
  }

  function reviewRemoteConsent(path: string, draft: RemoteConnectDraft, code: ConsentFailureCode,
    recoveringEndpoint?: string): () => void {
    return () => requestRemoteConsent(draft, code, async () => {
      await openRecentRepository(path, { remoteDraft: draft, recoveringEndpoint })
    })
  }

  function openState(path: string) {
    const endpoint = isRemoteRepository(path) ? connections.endpointForRecent(path) : path
    const tab = endpoint === null ? null : workspace.repositoryTabFor(endpoint)
    if (tab === null) return null
    const state = repository.resolveTab(tab.id)?.state
    return state !== undefined && state.repoPath === endpoint ? state : null
  }

  function closedRemoteSnapshot(path: string, state: ReturnType<typeof openState>): DashboardRepositorySnapshot | null {
    const health = connections.recordFor(connections.endpointForRecent(path))?.health
    const live = health?.status === 'connected'
    const availability = recent.repositories.find((entry) => entry.path === path)?.availability
    if (connections.lostRecordForRecent(path) !== null || !live && availability === 'remoteHostUnreachable') {
      return unavailable(REPOSITORY_UNAVAILABLE_REASON_COPY.remoteHostUnreachable)
    }
    if (!live && availability === 'remoteSessionExpired') {
      return unavailable(REPOSITORY_UNAVAILABLE_REASON_COPY.remoteSessionExpired)
    }
    const ready = state !== null && state.loadState === 'ready' && state.error === null
      && state.stagingError === null && state.refreshError === null
    return live && ready ? null : remoteClosed()
  }

  function snapshotFor(path: string): DashboardRepositorySnapshot {
    const state = openState(path)
    const remote = isRemoteRepository(path)
    if (remote) {
      const closed = closedRemoteSnapshot(path, state)
      if (closed !== null) return closed
    }
    const activeIssue = state?.error ?? state?.stagingError ?? state?.refreshError ?? null
    if (!remote && activeIssue !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(activeIssue.code)) {
      return unavailable(WORKSPACE_COPY.unavailable, activeIssue.message)
    }
    const saved = recent.repositories.find((entry) => entry.path === path)
    if (!remote && saved?.availability !== undefined && saved.availability !== 'available') {
      return unavailable(REPOSITORY_UNAVAILABLE_REASON_COPY[saved.availability])
    }
    if (activeIssue !== null && state !== null && isDashboardRepositoryStatus(state.status)) {
      return { phase: 'stale', status: state.status,
        branches: state.branchLoadError === null && isDashboardBranches(state.branches) ? state.branches : null,
        checkedAt: null, message: WORKSPACE_COPY.stale, detail: activeIssue.message }
    }
    const snapshot = snapshots.value[path]
    if (!remote && snapshot !== undefined
      && !(snapshot.status === null && snapshot.message === WORKSPACE_COPY.notChecked
        && state !== null && isDashboardRepositoryStatus(state.status))) {
      if (snapshot.phase === 'loading' && !refreshing.value) return snapshot.status === null ? unavailable(WORKSPACE_COPY.notChecked)
        : { ...snapshot, phase: 'stale', message: WORKSPACE_COPY.snapshot }
      return snapshot
    }
    if (state === null) return unavailable(WORKSPACE_COPY.notChecked)
    const status = isDashboardRepositoryStatus(state.status) ? state.status : null
    const branches = state.branchLoadError === null && isDashboardBranches(state.branches) ? state.branches : null
    const issue = state.error ?? state.stagingError ?? state.refreshError
    const remoteHealth = remote
      ? connections.recordFor(connections.endpointForRecent(path))?.health.status : 'connected'
    if (state.loadState === 'loading' || state.refreshState === 'loading' && status === null) {
      if (remote) return remoteClosed()
      return { phase: 'loading', status, branches, checkedAt: null, message: WORKSPACE_COPY.checking, detail: null }
    }
    if (issue !== null || remoteHealth !== 'connected') {
      if (remote && status === null) return remoteClosed()
      return { phase: status === null ? 'unavailable' : 'stale', status, branches, checkedAt: null,
        message: status === null ? WORKSPACE_COPY.unavailable : WORKSPACE_COPY.stale, detail: issue?.message ?? null }
    }
    if (state.loadState !== 'ready' || status === null) return remote
      ? remoteClosed() : unavailable(WORKSPACE_COPY.unavailable)
    return { phase: 'ready', status, branches, checkedAt: null,
      message: branches === null ? WORKSPACE_COPY.branchUnavailable : null, detail: state.branchLoadError?.message ?? null }
  }

  const rows = computed(() => recent.displayRepositories.map((entry) => {
    const snapshot = snapshotFor(entry.path)
    const source = snapshots.value[entry.path] !== undefined || openState(entry.path) === null ? 'snapshot' : 'open'
    const endpoint = isRemoteRepository(entry.path) ? connections.endpointForRecent(entry.path) : entry.path
    return { ...entry, ...snapshot, summary: dashboardRepositorySummary(snapshot), source, endpoint,
      regrant: !isRemoteRepository(entry.path) && snapshot.phase === 'unavailable',
      disabled: isRemoteRepository(entry.path) ? connections.connecting : repository.loadState === 'loading' }
  }))
  const statusIssues = computed(() => rows.value.filter((row) => row.phase === 'unavailable'))
  function showStatusIssues(): void {
    statusIssueRequest.value += 1
  }

  function reportRemoteReopenFailure(path: string, message: string, task: BackgroundTaskId,
    attemptedDraft: RemoteConnectDraft, reviewApproval: (() => void) | null = null,
    code = REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, recoveringEndpoint?: string): void {
    if (isNonFailureOperation({ code }) || isTransientBusy({ code })) {
      backgroundTasks.abandon(task)
      return
    }
    const retry = async (): Promise<void> => {
      if (recoveringEndpoint !== undefined) await connections.reconnectAndOpen(recoveringEndpoint)
      else if (parseRemoteRecentRepositoryUri(path) === null) await openRecentRepository(path, { remoteDraft: attemptedDraft })
      else await openRecentRepository(path)
    }
    const action = reviewApproval === null ? retry : async () => { reviewApproval() }
    backgroundTasks.fail(task, message, retryAlways(() => {
      void action()
    }), false, code, false, recoveringEndpoint === undefined ? `remote-reopen:${path}` : remoteDisconnectMessageKey(recoveringEndpoint))
    if (recoveringEndpoint !== undefined && reviewApproval !== null) {
      messages.dismissIdentity({ kind: 'remote-disconnect', subject: recoveringEndpoint },
        { kind: 'remote-disconnect', repository: recoveringEndpoint })
    }
    messages.add({ key: recoveringEndpoint === undefined ? `remote-reopen:${path}` : remoteDisconnectMessageKey(recoveringEndpoint),
      identity: recoveringEndpoint === undefined
        ? { kind: 'remote-connect', subject: path } : { kind: 'remote-disconnect', subject: recoveringEndpoint },
      failure: recoveringEndpoint === undefined
        ? { kind: 'remote-connect', code, repository: path }
        : { kind: 'remote-disconnect', code, repository: recoveringEndpoint },
      severity: 'error',
      source: recoveringEndpoint === undefined ? REMOTE_CONNECT_COPY.connectFailed : attemptedDraft.host,
      text: message,
      action: { label: reviewApproval !== null ? REMOTE_CONNECT_COPY.reviewApproval
        : recoveringEndpoint === undefined ? REMOTE_CONNECT_COPY.retry : REMOTE_DISCONNECT_COPY.connectAgain,
        identity: recoveringEndpoint === undefined ? `remote-reopen:${path}` : remoteDisconnectMessageKey(recoveringEndpoint),
        run: action },
    }, { toast: recoveringEndpoint !== undefined && reviewApproval === null,
      replace: recoveringEndpoint === undefined || reviewApproval === null })
  }

  async function retryRemoteRecent(path: string, disconnectedEndpoint: string): Promise<boolean> {
    const disconnected = connections.recordFor(disconnectedEndpoint)
    if (disconnected?.health.status !== 'disconnected') return false
    const originalTab = workspace.repositoryTabFor(disconnectedEndpoint)
    const reopenedEndpoint = await openRecentRepository(path, { remoteDraft: {
      host: disconnected.host, user: disconnected.user ?? '', port: disconnected.port,
      path: disconnected.path, label: disconnected.label,
    }, recoveringEndpoint: disconnectedEndpoint })
    if (reopenedEndpoint === null) return false
    const reopened = connections.recordFor(reopenedEndpoint)
    const tab = workspace.repositoryTabFor(reopenedEndpoint)
    const state = tab === null ? null : repository.resolveTab(tab.id)?.state
    return reopened?.health.status === 'connected'
      && (reopened.sessionId !== disconnected.sessionId || reopened.incarnation !== disconnected.incarnation)
      && (originalTab === null || tab?.id === originalTab.id)
      && state?.repoPath === reopenedEndpoint && state.loadState === 'ready' && state.error === null
  }

  function upgradeRemoteRecent(path: string, endpoint: string): string | null {
    const record = connections.recordFor(endpoint)
    if (record === null) return null
    const replacement = remoteRecentRepositoryUri({ host: record.host, user: record.user ?? '',
      port: record.port, path: record.path, label: record.label })
    if (remoteRecentRepositoryKey(replacement) === null) { recent.reportInvalidEntry(replacement); return null }
    if (path === replacement) return path
    if (!recent.repositories.some(entry => entry.path === path)) {
      return recent.repositories.some(entry => entry.path === replacement) ? replacement : null
    }
    if (!recent.replaceLegacyRemoteRepository(path, endpoint)) return null
    return replacement
  }

  function rebindRemoteReopen(path: string, endpoint: string,
    recoveringEndpoint?: string): RemoteReopenBinding | null {
    const connected = connections.recordFor(endpoint)
    if (connected === null || connected.health.status !== 'connected'
      || workspace.repositoryTabFor(endpoint) !== null) return null
    const candidates = workspace.tabs.filter(tab => {
      if (tab.kind !== REPOSITORY_TAB_KIND || tab.recentPath !== path
        || recoveringEndpoint !== undefined && tab.repoPath !== recoveringEndpoint) return false
      const disconnected = connections.recordFor(tab.repoPath)
      return disconnected?.health.status === 'disconnected' && disconnected.host === connected.host
        && disconnected.user === connected.user && disconnected.port === connected.port
        && disconnected.path === connected.path
        && (disconnected.sessionId !== connected.sessionId || disconnected.incarnation !== connected.incarnation)
    })
    const candidate = candidates.length === 1 ? candidates[0] : undefined
    if (candidate === undefined || candidate.kind !== REPOSITORY_TAB_KIND) return null
    const disconnectedEndpoint = candidate.repoPath
    const repositoryState = repository.captureRemoteReopenState(candidate.id, disconnectedEndpoint)
    if (repositoryState === null) return null
    if (!workspace.rebindRemoteEndpoint(disconnectedEndpoint, endpoint).includes(candidate.id)) return null
    const replacement = remoteRecentRepositoryUri({ host: connected.host, user: connected.user ?? '',
      port: connected.port, path: connected.path, label: connected.label })
    if (recent.repositories.some(entry => entry.path === replacement)) {
      workspace.setRepositoryTabRecentPath(candidate.id, replacement)
    }
    return { tabId: candidate.id, disconnectedEndpoint, repositoryState }
  }

  function restoreRemoteReopen(endpoint: string, binding: RemoteReopenBinding | null): void {
    if (binding !== null && workspace.tabFor(binding.tabId)?.repoPath === endpoint) {
      if (workspace.rebindRemoteEndpoint(endpoint, binding.disconnectedEndpoint).includes(binding.tabId)) {
        repository.restoreRemoteReopenState(binding.tabId, binding.repositoryState)
      }
    }
  }

  async function confirmRemoteReopen(endpoint: string, opened: OpenRepositoryPathResult): Promise<OpenRepositoryPathResult> {
    if (opened.status === 'unavailable') return opened
    if (opened.status === 'opened') return connections.recordFor(endpoint)?.health.status === 'connected'
      ? opened : { status: 'unavailable', error: null }
    const tab = workspace.repositoryTabFor(endpoint)
    const pendingLoad = tab === null ? null : repository.pendingRepositoryLoad(tab.id)
    if (pendingLoad === null) return opened
    const loaded = await pendingLoad
    const state = tab === null ? null : repository.resolveTab(tab.id)?.state
    const record = connections.recordFor(endpoint)
    if (loaded.status === 'unavailable') return loaded
    return state?.repoPath === endpoint && state.loadState === 'ready' && state.error === null
      && record?.health.status === 'connected' ? { status: 'opened' }
      : { status: 'unavailable', error: state?.error ?? null }
  }

  function settleRemoteReopen(path: string, endpoint: string, task: BackgroundTaskId,
    binding: RemoteReopenBinding | null = null): void {
    const record = connections.recordFor(endpoint)
    const replacement = record === null ? path : remoteRecentRepositoryUri({
      host: record.host, user: record.user ?? '', port: record.port, path: record.path, label: record.label,
    })
    const recentPath = recent.repositories.some(entry => entry.path === replacement) ? replacement : path
    const tab = workspace.repositoryTabFor(endpoint)
    if (tab?.kind === REPOSITORY_TAB_KIND) workspace.setRepositoryTabRecentPath(tab.id, recentPath)
    backgroundTasks.settle(task)
    messages.dismissKey(`remote-reopen:${path}`)
    for (const failure of backgroundTasks.failures) {
      if (failure.identityKey === path && failure.kind === 'component-progress') backgroundTasks.dismiss(failure.id)
    }
    if (binding !== null && tab?.kind === REPOSITORY_TAB_KIND && tab.id === binding.tabId
      && connections.recordFor(binding.disconnectedEndpoint)?.health.status === 'disconnected') {
      messages.dismissKey(remoteDisconnectMessageKey(binding.disconnectedEndpoint))
    }
  }

  async function openRecentRepository(path: string,
    options: { regrantUnavailable?: boolean; remoteDraft?: RemoteConnectDraft;
      recoveringEndpoint?: string } = {}): Promise<string | null> {
    if (!isRemoteRepository(path)) {
      if (options.regrantUnavailable !== false && snapshotFor(path).phase === 'unavailable'
        && !(path === repository.repoPath && repository.loadState === 'ready')) {
        await openRepository(path)
      } else await openPath(path)
      return null
    }
    if (connections.connecting || reopeningPaths.has(path)) return null
    const storedDraft = parseRemoteRecentRepositoryUri(path)
    const draft = options.remoteDraft ?? storedDraft
    const existing = connections.endpointForRecent(path)
    const existingRecord = connections.recordFor(existing)
    if (existing !== null && existingRecord !== null && existingRecord.health.status !== 'disconnected'
      && options.remoteDraft === undefined
      && (draft === null || openState(path)?.loadState === 'ready')) {
      const attemptedDraft = { host: existingRecord.host, user: existingRecord.user ?? '',
        port: existingRecord.port, path: existingRecord.path, label: existingRecord.label }
      const claim = connections.claimReopenFailure(existing, attemptedDraft)
      if (claim === null) return null
      reopeningPaths.add(path)
      const task = backgroundTasks.begin({ phase: 'running', kind: 'component-progress', repoPath: path,
        subject: REMOTE_CONNECT_COPY.connecting, identityKey: path })
      let reopenedEndpoint: string | null = null
      try {
        if (openState(path)?.loadState === 'loading') {
          const opened = await openPath(existing, null, { publishFailure: false, recentPath: path })
          if (claim.message !== null || opened.status === 'unavailable') reportRemoteReopenFailure(path,
            claim.message ?? (opened.status === 'unavailable' ? opened.error?.message : null)
              ?? WORKSPACE_COPY.remoteReopenFailed, task, attemptedDraft, null,
            claim.code ?? (opened.status === 'unavailable' ? opened.error?.code : undefined))
          else if (opened.status === 'pending') backgroundTasks.abandon(task)
          else {
            if (upgradeRemoteRecent(path, existing) === null) reportRemoteReopenFailure(path,
              WORKSPACE_COPY.remoteReopenFailed, task, attemptedDraft)
            else {
              settleRemoteReopen(path, existing, task)
              reopenedEndpoint = existing
            }
          }
          return reopenedEndpoint
        }
        const opened = await openPath(existing, null, { publishFailure: false, recentPath: path })
        if (claim.message !== null || opened.status === 'unavailable') reportRemoteReopenFailure(path,
          claim.message ?? (opened.status === 'unavailable' ? opened.error?.message : null)
            ?? WORKSPACE_COPY.remoteReopenFailed, task, attemptedDraft, null,
          claim.code ?? (opened.status === 'unavailable' ? opened.error?.code : undefined))
        else if (opened.status === 'pending') backgroundTasks.abandon(task)
        else if (upgradeRemoteRecent(path, existing) === null) reportRemoteReopenFailure(path,
          WORKSPACE_COPY.remoteReopenFailed, task, attemptedDraft)
        else {
          settleRemoteReopen(path, existing, task)
          reopenedEndpoint = existing
        }
      } catch (reason: unknown) {
        reportRemoteReopenFailure(path, errorMessage(reason, WORKSPACE_COPY.remoteReopenFailed), task,
          attemptedDraft, null, claim.code ?? ipcErrorCode(reason))
      } finally {
        connections.releaseReopenFailure(claim)
        reopeningPaths.delete(path)
      }
      return reopenedEndpoint
    }
    if (draft === null) {
      if (!isOpaqueRemoteRepositoryUri(path)) { recent.reportInvalidEntry(path); return null }
      const entry = recent.displayRepositories.find((candidate) => candidate.path === path)
      remoteConnectRequest.value = { path, label: workspace.repositoryTabFor(path)?.label ?? entry?.remote?.label ?? '' }
      return null
    }
    const claim = connections.claimReopenFailure(existing ?? path, draft)
    if (claim === null) return null
    reopeningPaths.add(path)
    const task = backgroundTasks.begin({ phase: 'running', kind: 'component-progress', repoPath: path,
      subject: REMOTE_CONNECT_COPY.connecting, identityKey: path })
    let reboundEndpoint: RemoteReopenBinding | null = null
    let openedEndpoint: string | null = null
    try {
      const catalog = await connections.connect(draft)
      if (catalog !== null && hasFailedBundleVerification(catalog)) {
        reportRemoteReopenFailure(path, claim.message ?? REMOTE_CONSENT_COPY.containedFailedVerification, task, draft,
          null, claim.code ?? undefined, options.recoveringEndpoint)
        return null
      }
      const endpoint = catalog?.repositories[0]?.endpoint
      if (endpoint === undefined) {
        const code = connections.connectFailure?.code
        const review = code === 'consentMissing' || code === 'consentArtifactUnapproved'
          ? reviewRemoteConsent(path, draft, code, options.recoveringEndpoint) : null
        reportRemoteReopenFailure(path, claim.message ?? connections.failureMessage ?? WORKSPACE_COPY.remoteReopenFailed,
          task, draft, review, claim.code ?? code, options.recoveringEndpoint)
        return null
      }
      openedEndpoint = endpoint
      const connectedRecord = connections.recordFor(endpoint)
      if (claim.message !== null || connectedRecord?.health.status === 'disconnected') {
        reportRemoteReopenFailure(path,
          claim.message ?? (connectedRecord?.health.status === 'disconnected'
            ? REMOTE_DISCONNECT_COPY[connectedRecord.health.reason](connectedRecord.host)
            : WORKSPACE_COPY.remoteReopenFailed), task, draft, null, claim.code ?? undefined,
          options.recoveringEndpoint)
        return null
      }
      reboundEndpoint = rebindRemoteReopen(path, endpoint, options.recoveringEndpoint)
      const opened = await confirmRemoteReopen(endpoint,
        await openPath(endpoint, null, { publishFailure: false, recentPath: path }))
      if (claim.message !== null || opened.status === 'unavailable') {
        restoreRemoteReopen(endpoint, reboundEndpoint)
        reportRemoteReopenFailure(path,
          claim.message ?? (opened.status === 'unavailable' ? opened.error?.message : null)
            ?? WORKSPACE_COPY.remoteReopenFailed, task, draft, null,
          claim.code ?? (opened.status === 'unavailable' ? opened.error?.code : undefined),
          reboundEndpoint?.disconnectedEndpoint ?? options.recoveringEndpoint)
        return null
      }
      if (opened.status === 'pending') {
        restoreRemoteReopen(endpoint, reboundEndpoint)
        backgroundTasks.abandon(task)
        return null
      }
      if (upgradeRemoteRecent(path, endpoint) === null) {
        restoreRemoteReopen(endpoint, reboundEndpoint)
        reportRemoteReopenFailure(path, WORKSPACE_COPY.remoteReopenFailed, task, draft, null,
          undefined, reboundEndpoint?.disconnectedEndpoint ?? options.recoveringEndpoint)
        return null
      }
      settleRemoteReopen(path, endpoint, task, reboundEndpoint)
      return endpoint
    } catch (reason: unknown) {
      if (openedEndpoint !== null) restoreRemoteReopen(openedEndpoint, reboundEndpoint)
      reportRemoteReopenFailure(path, errorMessage(reason, WORKSPACE_COPY.remoteReopenFailed), task, draft,
        null, claim.code ?? ipcErrorCode(reason), reboundEndpoint?.disconnectedEndpoint ?? options.recoveringEndpoint)
      return null
    } finally {
      connections.releaseReopenFailure(claim)
      reopeningPaths.delete(path)
    }
  }

  function publishDashboardFailure(path: string, message: string, detail: string | null, code?: string): void {
    const previous = snapshots.value[path]
    snapshots.value[path] = previous?.status === undefined || previous.status === null
      ? unavailable(message, detail)
      : { ...previous, phase: 'stale', message: WORKSPACE_COPY.stale, detail }
    if (messages.items.some(item => (item.failure?.repository === path || item.key === `repository-status:${path}`)
      && (item.text === message || detail !== null && item.text === detail)
      && item.failure?.code === code)) return
    messages.add({ key: `repository-status:${path}`, severity: 'error',
      source: WORKSPACE_COPY.identityChangedSource, text: message, detail: detail ?? path,
      failure: code === undefined ? undefined : { kind: 'repository-status', code, repository: path },
      action: { label: BACKGROUND_TASK_COPY.retry, identity: `repository-status:${path}`,
        disabled: () => disposed || !active.value
        || !recent.repositories.some(entry => entry.path === path), run: () => refresh() } })
  }

  function markRecentPathMissing(path: string): void {
    messages.dismissKey(`repository-status:${path}`)
    messages.dismissKey(`repository-branches:${path}`)
    snapshots.value[path] = unavailable(WORKSPACE_COPY.missingPath)
  }

  async function vanishedAfterProbe(path: string, current: () => boolean): Promise<boolean> {
    if (!current()) return true
    try {
      const probe = await retryDashboardRepositoryRead(() => commands.probeRepositoryPath(path), current)
      if (!current()) return true
      if (probe?.status !== 'ok' || probe.data !== false) return false
      markRecentPathMissing(path)
      return true
    } catch {
      return !current()
    }
  }

  async function readSnapshot(path: string, generation: number): Promise<void> {
    const current = () => !disposed && active.value && epoch === generation
      && recent.repositories.some((entry) => entry.path === path)
    if (!current()) return
    const previous = snapshots.value[path]
    snapshots.value[path] = { phase: 'loading', status: previous?.status ?? null, branches: previous?.branches ?? null,
      checkedAt: previous?.checkedAt ?? null, message: WORKSPACE_COPY.checking, detail: null }
    try {
      const status = await retryDashboardRepositoryRead(() => fetchRepositoryStatus(path, null, readOwner), current)
      if (!current()) return
      if (status === null) {
        publishDashboardFailure(path, WORKSPACE_COPY.notChecked, null)
        return
      }
      if (status.status === 'error') {
        if (REPOSITORY_GONE_ERROR_CODES.has(status.error.code)) markRecentPathMissing(path)
        else if (await vanishedAfterProbe(path, current)) return
        else if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(status.error.code)) {
          publishDashboardFailure(path, WORKSPACE_COPY.unavailable, status.error.message)
          snapshots.value[path] = unavailable(WORKSPACE_COPY.unavailable, status.error.message)
        } else publishDashboardFailure(path, WORKSPACE_COPY.unavailable, status.error.message)
        return
      }
      if (!isDashboardRepositoryStatus(status.data)) {
        publishDashboardFailure(path, WORKSPACE_COPY.unavailable, WORKSPACE_COPY.invalidStatusResponse)
        return
      }
      const snapshot: DashboardRepositorySnapshot = { phase: 'loading', status: status.data, branches: null,
        checkedAt: Date.now(), message: WORKSPACE_COPY.branchUnavailable, detail: null }
      snapshots.value[path] = snapshot
      messages.dismissKey(`repository-status:${path}`)
      try {
        const branches = await retryDashboardRepositoryRead(() => fetchBranches(path), current)
        if (!current()) return
        if (branches === null) {
          snapshots.value[path] = { ...snapshot, phase: 'ready' }
          return
        }
        if (branches.status === 'error') {
          if (REPOSITORY_GONE_ERROR_CODES.has(branches.error.code)) {
            markRecentPathMissing(path)
            return
          }
          if (await vanishedAfterProbe(path, current)) return
          snapshots.value[path] = { ...snapshot, phase: 'ready', detail: branches.error.message }
          messages.add({ key: `repository-branches:${path}`, severity: 'error',
            source: WORKSPACE_COPY.identityChangedSource, text: branches.error.message,
            action: { label: BACKGROUND_TASK_COPY.retry, identity: `repository-branches:${path}`,
              disabled: () => !current(), run: () => refresh() } })
        } else if (!isDashboardBranches(branches.data)) {
          snapshots.value[path] = { ...snapshot, phase: 'ready', detail: WORKSPACE_COPY.invalidBranchesResponse }
          messages.add({ key: `repository-branches:${path}`, severity: 'error',
            source: WORKSPACE_COPY.identityChangedSource, text: WORKSPACE_COPY.invalidBranchesResponse,
            action: { label: BACKGROUND_TASK_COPY.retry, identity: `repository-branches:${path}`,
              disabled: () => !current(), run: () => refresh() } })
        } else {
          snapshots.value[path] = { ...snapshot, phase: 'ready', branches: branches.data, message: null }
          messages.dismissKey(`repository-branches:${path}`)
        }
      } catch (reason: unknown) {
        if (current()) {
          if (REPOSITORY_GONE_ERROR_CODES.has(ipcErrorCode(reason) ?? '')) {
            markRecentPathMissing(path)
            return
          }
          if (await vanishedAfterProbe(path, current)) return
          const detail = errorMessage(reason, typeof reason === 'string' ? reason : WORKSPACE_COPY.invalidBranchesResponse)
          snapshots.value[path] = { ...snapshot, phase: 'ready', detail }
          messages.add({ key: `repository-branches:${path}`, severity: 'error',
            source: WORKSPACE_COPY.identityChangedSource, text: detail,
            action: { label: BACKGROUND_TASK_COPY.retry, identity: `repository-branches:${path}`,
              disabled: () => !current(), run: () => refresh() } })
        }
      }
    } catch (reason: unknown) {
      if (current()) {
        if (REPOSITORY_GONE_ERROR_CODES.has(ipcErrorCode(reason) ?? '')) markRecentPathMissing(path)
        else if (await vanishedAfterProbe(path, current)) return
        else publishDashboardFailure(path, WORKSPACE_COPY.unavailable,
          errorMessage(reason, typeof reason === 'string' ? reason : WORKSPACE_COPY.invalidStatusResponse))
      }
    }
  }

  async function refreshBatch(generation: number): Promise<void> {
    const current = () => !disposed && active.value && epoch === generation
    const paths = [...new Set(recent.repositories.map((entry) => entry.path))]
      .filter((path) => !isRemoteRepository(path))
    if (paths.length === 0) return
    for (const path of paths) {
      snapshots.value[path] = { ...snapshotFor(path), phase: 'loading', message: WORKSPACE_COPY.checking, detail: null }
    }
    let grants: Set<string> | null = null
    let grantError: string | null = null
    let grantCode: string | undefined
    let unreadableGrants = false
    try {
      const result = await retryDashboardRepositoryRead(() => commands.listRepositoryGrants(), current)
      if (result === null) return
      if (result.status === 'error') {
        grantError = result.error.message
        grantCode = result.error.code
      } else {
        grants = activeGrantPaths(result.data)
        if (grants === null) grantError = WORKSPACE_COPY.invalidGrantResponse
        else unreadableGrants = result.data.unreadableCount > 0
      }
    } catch (reason: unknown) {
      grantError = errorMessage(reason, WORKSPACE_COPY.accessUnavailable)
      grantCode = ipcErrorCode(reason)
    }
    if (disposed || !active.value || epoch !== generation) return
    const queue: string[] = []
    for (const path of paths) {
      let exists: boolean | null = null
      let probeError: string | null = null
      let probeCode: string | undefined
      try {
        const probe = await retryDashboardRepositoryRead(() => commands.probeRepositoryPath(path),
          () => current() && recent.repositories.some((entry) => entry.path === path))
        if (probe === null) continue
        if (probe.status === 'ok') exists = probe.data
        else {
          probeError = probe.error.message
          probeCode = probe.error.code
        }
      } catch (reason: unknown) {
        probeError = errorMessage(reason, WORKSPACE_COPY.accessUnavailable)
        probeCode = ipcErrorCode(reason)
      }
      if (disposed || !active.value || epoch !== generation
        || !recent.repositories.some((entry) => entry.path === path)) continue
      if (exists === false) {
        markRecentPathMissing(path)
        continue
      }
      if (exists === null) {
        publishDashboardFailure(path, WORKSPACE_COPY.accessUnavailable, probeError, probeCode)
        continue
      }
      const saved = recent.repositories.find((entry) => entry.path === path)
      if (saved?.availability === 'identityChanged') {
        snapshots.value[path] = unavailable(REPOSITORY_UNAVAILABLE_REASON_COPY.identityChanged)
        continue
      }
      if (grants?.has(path)) queue.push(path)
      else if (openState(path) !== null) delete snapshots.value[path]
      else if (grants === null || unreadableGrants) publishDashboardFailure(path, WORKSPACE_COPY.accessUnavailable,
        grantError, grantCode)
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

  return { snapshots, rows, statusIssues, statusIssueRequest, remoteConnectRequest, remoteConsentRequest,
    requestRemoteConsent, declineRemoteConsent, approveRemoteConsent, showStatusIssues, refreshing,
    active, activate, deactivate, refresh, reportAttentionOpenFailure, reportRemoteReopenFailure,
    openRecentRepository, retryRemoteRecent, rebindRemoteReopen, restoreRemoteReopen, confirmRemoteReopen,
    settleRemoteReopen, upgradeRemoteRecent }
})

if (import.meta.hot) {
  import.meta.hot.accept(acceptHMRUpdate(useDashboardRepositoriesStore, import.meta.hot))
  import.meta.hot.dispose(() => {
    for (const dispose of disposeInstances) dispose()
  })
}
