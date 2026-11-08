import { acceptHMRUpdate, defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { isOpaqueRemoteRepositoryUri, parseRemoteRecentRepositoryUri, remoteRecentRepositoryKey,
  remoteRecentRepositoryUri, remoteDisconnectMessageKey, REMOTE_DISCONNECT_COPY, REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { buildRemoteDeploymentTarget, REMOTE_CONSENT_COPY } from '@/constants/remoteDeploymentConsent'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import type { OpenRepositoryPathResult } from '@/composables/useRepositoryNavigation'
import { useOpenRepositoryStore } from '@/stores/openRepository'
import { retryAlways, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REPOSITORY_TAB_KIND } from '@/constants/workspace'
import { hasFailedBundleVerification, useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectDraft } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryTabState } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { useMessagesStore } from '@/stores/messages'
import type { RemoteDeploymentTarget } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'

type ConsentFailureCode = 'consentMissing' | 'consentArtifactUnapproved'
type RemoteReopenBinding = { tabId: string; disconnectedEndpoint: string; repositoryState: RepositoryTabState }

export const useDashboardRepositoriesStore = defineStore('dashboardRepositories', () => {
  const repository = useRepositoryStore()
  const workspace = useWorkspaceStore()
  const recent = useRecentRepositories()
  const connections = useRemoteConnectionsStore()
  const messages = useMessagesStore()
  const backgroundTasks = useBackgroundTasksStore()
  const { openPath } = useRepositoryNavigation()
  const { openRepository } = useOpenRepositoryStore().createSession()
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

  function needsRegrant(path: string): boolean {
    const state = openState(path)
    if (state === null) return true
    const issue = state.error ?? state.stagingError ?? state.refreshError
    if (issue !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(issue.code)) return true
    const availability = recent.repositories.find((entry) => entry.path === path)?.availability
    if (availability !== undefined && availability !== 'available') return true
    return state.loadState !== 'loading' && state.status === null
  }

  const rows = computed(() => recent.displayRepositories.map((entry) => ({ ...entry,
    endpoint: isRemoteRepository(entry.path) ? connections.endpointForRecent(entry.path) : entry.path })))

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
      if (options.regrantUnavailable !== false && needsRegrant(path)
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


  return { rows, remoteConnectRequest, remoteConsentRequest,
    requestRemoteConsent, declineRemoteConsent, approveRemoteConsent, reportRemoteReopenFailure,
    openRecentRepository, retryRemoteRecent, rebindRemoteReopen, restoreRemoteReopen, confirmRemoteReopen,
    settleRemoteReopen, upgradeRemoteRecent }
})

if (import.meta.hot) {
  import.meta.hot.accept(acceptHMRUpdate(useDashboardRepositoriesStore, import.meta.hot))
}
